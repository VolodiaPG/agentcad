// The image work that Python does with Pillow. Each function gives Pillow's pixels (Resample.c, BoxBlur.c, Filter.c,
// Paste.c and Draw.c of Pillow 13).
#include "view_image.hpp"
#include <algorithm>
#include <cstring>
#include <map>
#include <zlib.h>

static std::map<int64_t, Image>& images() { static std::map<int64_t, Image> all; return all; }
int64_t keep_image(Image image) { static int64_t next = 0; images()[++next] = std::move(image); return next; }
Image& image_of(const Json& q, const char* key) {
  auto found = images().find(q.at(key).integer());
  if (found == images().end()) throw std::runtime_error("the kernel has no such image");
  return found->second;
}
static Json named(Image image) { return Json::object().set("image", keep_image(std::move(image))); }

static void color_of(const Json& q, const char* key, uint8_t out[3]) {
  const Json& c = q.at(key);
  if (c.kind == Json::List) for (int i = 0; i < 3; i++) out[i] = uint8_t(c.items.at(i).integer());
  else out[0] = out[1] = out[2] = uint8_t(c.integer());
}

// Pillow's `(a * ink + (255 - a) * in) / 255`, rounded.
static inline uint8_t blend(int mask, int in, int ink) {
  int t = mask * ink + (255 - mask) * in + 128;
  return uint8_t((((t >> 8) + t) >> 8));
}

static Image filled(int w, int h, int channels, const uint8_t color[3]) {
  Image out(w, h, channels);
  for (size_t i = 0; i < out.data.size(); i++) out.data[i] = color[i % channels];
  return out;
}

// {w, h, color} -> {image}. A color that is one number makes a mask.
static Json op_new(const Json& q) {
  uint8_t color[3];
  color_of(q, "color", color);
  return named(filled(int(q.at("w").integer()), int(q.at("h").integer()), q.at("color").kind == Json::List ? 3 : 1, color));
}
static Json op_free(const Json& q) { images().erase(q.at("image").integer()); return Json::object(); }

static Json op_pixel(const Json& q) {
  Image& a = image_of(q);
  int x = int(q.at("x").integer()), y = int(q.at("y").integer());
  if (x < 0 || y < 0 || x >= a.w || y >= a.h) throw std::runtime_error("pixel outside the image");
  Json color = Json::list();
  for (int i = 0; i < a.channels; i++) color.add(int(a.row(y)[x * a.channels + i]));
  return Json::object().set("color", color);
}

// {dst, src | color, x, y, mask?, box?}: `dst.paste(src or color, (x, y), mask)`. Without src and box it covers dst.
static Json op_paste(const Json& q) {
  Image& dst = image_of(q, "dst");
  Image* src = q.find("src") ? &image_of(q, "src") : nullptr;
  Image* mask = q.find("mask") ? &image_of(q, "mask") : nullptr;
  uint8_t color[3] = {0, 0, 0};
  if (!src) color_of(q, "color", color);
  int x0 = q.find("x") ? int(q.at("x").integer()) : 0, y0 = q.find("y") ? int(q.at("y").integer()) : 0;
  int w = src ? src->w : mask ? mask->w : dst.w, h = src ? src->h : mask ? mask->h : dst.h;
  if (src && src->channels != dst.channels) throw std::runtime_error("paste of another kind of image");
  if (mask && (mask->channels != 1 || mask->w != w || mask->h != h)) throw std::runtime_error("bad paste mask");
  const int n = dst.channels;
  for (int y = std::max(0, -y0); y < h && y0 + y < dst.h; y++) {
    for (int x = std::max(0, -x0); x < w && x0 + x < dst.w; x++) {
      int a = mask ? mask->row(y)[x] : 255;
      if (!a) continue;
      uint8_t* out = dst.row(y0 + y) + size_t(x0 + x) * n;
      for (int c = 0; c < n; c++) out[c] = blend(a, out[c], src ? src->row(y)[x * n + c] : color[c]);
    }
  }
  return Json::object();
}

// ---- resize: Resample.c with the Lanczos filter -------------------------

static double lanczos(double x) {
  auto sinc = [](double v) { if (v == 0.0) return 1.0; v *= M_PI; return sin(v) / v; };
  return -3.0 <= x && x < 3.0 ? sinc(x) * sinc(x / 3) : 0.0;
}

struct Coefficients { int size; std::vector<int> bounds; std::vector<int32_t> values; };

static Coefficients coefficients(int in, int out) {
  const int precision = 22;
  double scale = double(in) / out, filterscale = scale < 1.0 ? 1.0 : scale, support = 3.0 * filterscale, ss = 1.0 / filterscale;
  Coefficients result;
  result.size = int(ceil(support)) * 2 + 1;
  result.values.assign(size_t(out) * result.size, 0);
  result.bounds.resize(out * 2);
  std::vector<double> k(result.size);
  for (int xx = 0; xx < out; xx++) {
    double center = (xx + 0.5) * scale, total = 0.0;
    int xmin = std::max(0, int(center - support + 0.5));
    int count = std::min(in, int(center + support + 0.5)) - xmin;
    for (int x = 0; x < count; x++) { k[x] = lanczos((x + xmin - center + 0.5) * ss); total += k[x]; }
    for (int x = 0; x < count; x++) {
      double v = total != 0.0 ? k[x] / total : k[x];
      result.values[size_t(xx) * result.size + x] = int32_t(v < 0 ? -0.5 + v * (1 << precision) : 0.5 + v * (1 << precision));
    }
    result.bounds[xx * 2] = xmin;
    result.bounds[xx * 2 + 1] = count;
  }
  return result;
}

static inline uint8_t clip(int v) { v >>= 22; return uint8_t(v < 0 ? 0 : v > 255 ? 255 : v); }

Image resized(const Image& in, int w, int h) {
  const int n = in.channels;
  Image current = in;
  if (w != in.w) {
    Coefficients k = coefficients(in.w, w);
    Image next(w, in.h, n);
    for (int y = 0; y < in.h; y++) for (int x = 0; x < w; x++) {
      const uint8_t* from = in.row(y) + size_t(k.bounds[x * 2]) * n;
      const int32_t* weight = &k.values[size_t(x) * k.size];
      for (int c = 0; c < n; c++) {
        int sum = 1 << 21;
        for (int i = 0; i < k.bounds[x * 2 + 1]; i++) sum += from[i * n + c] * weight[i];
        next.row(y)[x * n + c] = clip(sum);
      }
    }
    current = std::move(next);
  }
  if (h != in.h) {
    Coefficients k = coefficients(in.h, h);
    Image next(current.w, h, n);
    const size_t line = size_t(current.w) * n;
    std::vector<int> sum(line);
    for (int y = 0; y < h; y++) {
      std::fill(sum.begin(), sum.end(), 1 << 21);
      for (int i = 0; i < k.bounds[y * 2 + 1]; i++) {
        const uint8_t* from = current.row(k.bounds[y * 2] + i);
        const int32_t weight = k.values[size_t(y) * k.size + i];
        for (size_t x = 0; x < line; x++) sum[x] += from[x] * weight;
      }
      for (size_t x = 0; x < line; x++) next.row(y)[x] = clip(sum[x]);
    }
    current = std::move(next);
  }
  return current;
}
static Json op_resize(const Json& q) { return named(resized(image_of(q), int(q.at("w").integer()), int(q.at("h").integer()))); }

// ---- masks ---------------------------------------------------------------

// `image.convert("L")`
static Image gray(const Image& in) {
  if (in.channels == 1) return in;
  Image out(in.w, in.h, 1);
  for (size_t i = 0; i < out.data.size(); i++) {
    const uint8_t* p = &in.data[i * 3];
    out.data[i] = uint8_t((p[0] * 19595 + p[1] * 38470 + p[2] * 7471 + 0x8000) >> 16);
  }
  return out;
}

static Image over(Image image, int threshold) {
  for (auto& v : image.data) v = v > threshold ? 255 : 0;
  return image;
}

// {image, background, threshold} -> {image}: where the image differs from the background color.
static Json op_object_mask(const Json& q) {
  Image difference = image_of(q);
  uint8_t background[3];
  color_of(q, "background", background);
  for (size_t i = 0; i < difference.data.size(); i++) difference.data[i] = uint8_t(abs(int(difference.data[i]) - int(background[i % 3])));
  return named(over(gray(difference), int(q.at("threshold").integer())));
}

// {image, threshold} -> {image}: 255 where a mask is above the threshold.
static Json op_threshold(const Json& q) { return named(over(image_of(q), int(q.at("threshold").integer()))); }

static Image chop(const char kind, const Image& a, const Image& b) {
  if (a.w != b.w || a.h != b.h || a.channels != b.channels) throw std::runtime_error("masks of different sizes");
  Image out(a.w, a.h, a.channels);
  for (size_t i = 0; i < out.data.size(); i++) {
    int x = a.data[i], y = b.data[i];
    out.data[i] = uint8_t(kind == 'm' ? x * y / 255 : kind == 's' ? std::max(0, x - y) : std::max(x, y));
  }
  return out;
}
// {a, b, kind: "multiply" | "subtract" | "lighter"} -> {image}
static Json op_chop(const Json& q) { return named(chop(q.at("kind").string()[0], image_of(q, "a"), image_of(q, "b"))); }

static Json op_count(const Json& q) {
  const Image& a = image_of(q);
  return Json::object().set("count", int64_t(std::count(a.data.begin(), a.data.end(), 255)));
}

// MaxFilter and MinFilter, whose window goes on past an edge with the edge's pixel.
static Image ranked(const Image& in, int size, bool largest) {
  const int r = size / 2;
  Image across(in.w, in.h, 1), out(in.w, in.h, 1);
  for (int pass = 0; pass < 2; pass++) {
    const Image& from = pass ? across : in;
    Image& to = pass ? out : across;
    for (int y = 0; y < in.h; y++) for (int x = 0; x < in.w; x++) {
      int best = largest ? 0 : 255;
      for (int d = -r; d <= r; d++) {
        int v = pass ? from.row(std::min(in.h - 1, std::max(0, y + d)))[x] : from.row(y)[std::min(in.w - 1, std::max(0, x + d))];
        best = largest ? std::max(best, v) : std::min(best, v);
      }
      to.row(y)[x] = uint8_t(best);
    }
  }
  return out;
}

static void box_line(const uint8_t* in, uint8_t* out, int length, ptrdiff_t step, float radius) {
  const int r = int(radius);
  const uint32_t ww = uint32_t((1 << 24) / (radius * 2 + 1)), fw = ((1 << 24) - uint32_t(r * 2 + 1) * ww) / 2;
  auto at = [&](int i) -> uint32_t { return in[std::min(length - 1, std::max(0, i)) * step]; };
  uint32_t sum = 0;
  for (int i = -r; i <= r; i++) sum += at(i);
  for (int x = 0; x < length; x++) {
    out[x * step] = uint8_t((sum * ww + (at(x - r - 1) + at(x + r + 1)) * fw + (1 << 23)) >> 24);
    sum += at(x + r + 1) - at(x - r);
  }
}

// GaussianBlur(radius): three box blurs each way.
static Image blurred(const Image& in, float radius) {
  const int passes = 3;
  float sigma2 = radius * radius / passes, length = float(sqrt(12.0 * sigma2 + 1)), l = float(floor((length - 1) / 2));
  float a = float((2 * l + 1) * (l * (l + 1) - 3 * sigma2));
  a /= float(6 * (sigma2 - (l + 1) * (l + 1)));
  const float box = l + a;
  Image current = in, next(in.w, in.h, 1);
  for (int i = 0; i < passes; i++) {
    for (int y = 0; y < in.h; y++) box_line(current.row(y), next.row(y), in.w, 1, box);
    std::swap(current, next);
  }
  for (int i = 0; i < passes; i++) {
    for (int x = 0; x < in.w; x++) box_line(current.data.data() + x, next.data.data() + x, in.h, in.w, box);
    std::swap(current, next);
  }
  return current;
}

// ImageFilter.FIND_EDGES. Pillow leaves the outermost pixels as they are.
static Image edges(const Image& in) {
  Image out = in;
  for (int y = 1; y + 1 < in.h; y++) for (int x = 1; x + 1 < in.w; x++) {
    int sum = 0;
    for (int dy = -1; dy <= 1; dy++) for (int dx = -1; dx <= 1; dx++) sum -= in.row(y + dy)[x + dx];
    sum += 9 * in.row(y)[x];
    out.row(y)[x] = uint8_t(std::min(255, std::max(0, sum)));
  }
  return out;
}

// {image, mask} -> {image}: render.py `_edge_mask`.
static Json op_edge_mask(const Json& q) {
  Timing t("edge mask");
  const Image &image = image_of(q), &mask = image_of(q, "mask");
  Image boundary = chop('s', ranked(mask, 5, true), ranked(mask, 5, false));
  Image gradients = over(edges(blurred(gray(image), 0.6f)), 18);
  Image surface = chop('m', gradients, ranked(mask, 3, true));
  return named(chop('l', boundary, surface));
}

// ---- drawing: Draw.c ------------------------------------------------------

static void put(Image& a, int x, int y, const uint8_t color[3]) {
  if (x >= 0 && y >= 0 && x < a.w && y < a.h) memcpy(a.row(y) + x * a.channels, color, a.channels);
}
static void hline(Image& a, int x0, int y, int x1, const uint8_t color[3]) {
  for (int x = std::max(0, x0); x <= std::min(a.w - 1, x1); x++) put(a, x, y, color);
}

struct Edge { int x0, y0, xmin, ymin, xmax, ymax; float dx; };
static Edge edge(int x0, int y0, int x1, int y1) {
  return {x0, y0, std::min(x0, x1), std::min(y0, y1), std::max(x0, x1), std::max(y0, y1), y0 == y1 ? 0.0f : float(x1 - x0) / (y1 - y0)};
}

// polygon_generic, for the convex four-sided polygon of a wide line.
static void polygon(Image& a, const std::vector<Edge>& edges, const uint8_t color[3]) {
  int ymin = a.h - 1, ymax = 0;
  std::vector<Edge> table;
  for (const Edge& e : edges) {
    ymin = std::min(ymin, e.ymin);
    ymax = std::max(ymax, e.ymax);
    if (e.ymin == e.ymax) { hline(a, e.xmin, e.ymin, e.xmax, color); continue; }
    table.push_back(e);
  }
  ymin = std::max(ymin, 0);
  ymax = std::min(ymax, a.h);
  std::vector<float> xx;
  for (; ymin <= ymax; ymin++) {
    xx.clear();
    for (const Edge& e : table) {
      if (ymin < e.ymin || ymin > e.ymax) continue;
      float x = (ymin - e.y0) * e.dx + e.x0;
      xx.push_back(x);
      if (ymin == e.ymax && ymin < ymax) xx.push_back(x);  // consistent corners
    }
    std::sort(xx.begin(), xx.end());
    for (size_t i = 1; i < xx.size(); i += 2) {
      int start = int(floorf(xx[i - 1] + 0.5f)), end = int(ceilf(xx[i] - 0.5f));
      if (end >= start) hline(a, start, ymin, end, color);
    }
  }
}

static void line(Image& a, int x0, int y0, int x1, int y1, const uint8_t color[3]) {
  int dx = x1 - x0, dy = y1 - y0, xs = 1, ys = 1;
  if (dx < 0) { dx = -dx; xs = -1; }
  if (dy < 0) { dy = -dy; ys = -1; }
  if (dx == 0) for (int i = 0; i < dy; i++, y0 += ys) put(a, x0, y0, color);
  else if (dy == 0) for (int i = 0; i < dx; i++, x0 += xs) put(a, x0, y0, color);
  else if (dx > dy) {
    int n = dx; dy += dy; int e = dy - dx; dx += dx;
    for (int i = 0; i < n; i++) { put(a, x0, y0, color); if (e >= 0) { y0 += ys; e -= dx; } e += dy; x0 += xs; }
  } else {
    int n = dy; dx += dx; int e = dx - dy; dy += dy;
    for (int i = 0; i < n; i++) { put(a, x0, y0, color); if (e >= 0) { x0 += xs; e -= dy; } e += dx; y0 += ys; }
  }
}

static void wide_line(Image& a, int x0, int y0, int x1, int y1, int width, const uint8_t color[3]) {
  auto up = [](double f) { return int(f >= 0.0 ? floor(f + 0.5) : -floor(fabs(f) + 0.5)); };
  auto down = [](double f) { return int(f >= 0.0 ? ceil(f - 0.5) : -ceil(fabs(f) - 0.5)); };
  int dx = x1 - x0, dy = y1 - y0;
  if (width <= 1) { line(a, x0, y0, x1, y1, color); put(a, x1, y1, color); return; }
  if (dx == 0 && dy == 0) { put(a, x0, y0, color); return; }
  double big = hypot(dx, dy), small = (width - 1) / 2.0, most = up(small) / big, least = down(small) / big;
  int dxmin = down(least * dy), dxmax = down(most * dy), dymin = down(least * dx), dymax = down(most * dx);
  int v[4][2] = {{x0 - dxmin, y0 + dymax}, {x1 - dxmin, y1 + dymax}, {x1 + dxmax, y1 - dymin}, {x0 + dxmax, y0 - dymin}};
  std::vector<Edge> e;
  for (int i = 0; i < 4; i++) e.push_back(edge(v[i][0], v[i][1], v[(i + 1) % 4][0], v[(i + 1) % 4][1]));
  polygon(a, e, color);
}

// {image, from: [x, y], to: [x, y], color, width}: `ImageDraw.line` of two points.
static Json op_line(const Json& q) {
  uint8_t color[3];
  color_of(q, "color", color);
  wide_line(image_of(q), int(q.at("from").items.at(0).integer()), int(q.at("from").items.at(1).integer()),
            int(q.at("to").items.at(0).integer()), int(q.at("to").items.at(1).integer()), int(q.number("width", 1)), color);
  return Json::object();
}

static void box_of(const Json& q, int box[4]) {
  for (int i = 0; i < 4; i++) box[i] = int(q.at("box").items.at(i).integer());
}

// {image, box: [x0, y0, x1, y1], fill?, outline?}: `ImageDraw.rectangle`, corners included.
static Json op_rect(const Json& q) {
  Image& a = image_of(q);
  int b[4];
  box_of(q, b);
  uint8_t color[3];
  if (q.find("fill")) {
    color_of(q, "fill", color);
    for (int y = std::max(0, b[1]); y <= std::min(a.h - 1, b[3]); y++) hline(a, b[0], y, b[2], color);
  }
  if (q.find("outline")) {
    color_of(q, "outline", color);
    hline(a, b[0], b[1], b[2], color);
    hline(a, b[0], b[3], b[2], color);
    for (int y = b[1]; y <= b[3]; y++) { put(a, b[0], y, color); put(a, b[2], y, color); }
  }
  return Json::object();
}

// {image, segments: [x0, y0, x1, y1, ...], width, gray}: smooth lines with round ends. Each pixel takes the darkest line that
// touches it, so that places where lines meet look the same as the rest.
static Json op_strokes(const Json& q) {
  Image& a = image_of(q);
  const std::vector<Json>& numbers = q.at("segments").items;
  const double reach = q.at("width").number() / 2 + 0.5, dark = 1 - q.at("gray").number();
  for (size_t i = 0; i + 3 < numbers.size(); i += 4) {
    const double x0 = numbers[i].number(), y0 = numbers[i + 1].number(), dx = numbers[i + 2].number() - x0, dy = numbers[i + 3].number() - y0;
    const double square = dx * dx + dy * dy;
    const int top = std::max(0, int(floor(std::min(y0, y0 + dy) - reach))), bottom = std::min(a.h - 1, int(ceil(std::max(y0, y0 + dy) + reach)));
    const int left = std::max(0, int(floor(std::min(x0, x0 + dx) - reach))), right = std::min(a.w - 1, int(ceil(std::max(x0, x0 + dx) + reach)));
    for (int y = top; y <= bottom; y++) {
      int from = left, to = right;
      if (std::abs(dy) > 1) {  // A row crosses a steep line in a few pixels only.
        const double wide = reach * std::sqrt(square) / std::abs(dy) + 1, middle = x0 + dx * (y + 0.5 - y0) / dy;
        from = std::max(from, int(floor(middle - wide)));
        to = std::min(to, int(ceil(middle + wide)));
      }
      for (int x = from; x <= to; x++) {
        const double px = x + 0.5 - x0, py = y + 0.5 - y0, t = square > 0 ? std::clamp((px * dx + py * dy) / square, 0.0, 1.0) : 0;
        const double covered = std::clamp(reach - hypot(px - t * dx, py - t * dy), 0.0, 1.0);
        if (covered <= 0) continue;
        const uint8_t level = uint8_t(std::lround(255 * (1 - covered * dark)));
        uint8_t* out = a.row(y) + size_t(x) * a.channels;
        for (int c = 0; c < a.channels; c++) out[c] = std::min(out[c], level);
      }
    }
  }
  return Json::object();
}

// {image, x, y, color}: `ImageDraw.ellipse` of the box (x-3, y-3, x+3, y+3), the only one that agentcad draws.
static Json op_dot(const Json& q) {
  static const int half[7] = {1, 2, 3, 3, 3, 2, 1};
  uint8_t color[3];
  color_of(q, "color", color);
  int x = int(q.at("x").integer()), y = int(q.at("y").integer());
  for (int i = 0; i < 7; i++) hline(image_of(q), x - half[i], y - 3 + i, x + half[i], color);
  return Json::object();
}

// ---- PNG ------------------------------------------------------------------

void write_png(const Image& a, const std::string& path) {
  Timing t("png");
  const size_t line = size_t(a.w) * a.channels;
  std::vector<uint8_t> raw((line + 1) * a.h), sub(line), up(line);
  for (int y = 0; y < a.h; y++) {
    const uint8_t *row = a.row(y), *above = y ? a.row(y - 1) : nullptr;
    long best_sub = 0, best_up = 0, best_none = 0;
    for (size_t x = 0; x < line; x++) {
      sub[x] = uint8_t(row[x] - (x >= size_t(a.channels) ? row[x - a.channels] : 0));
      up[x] = uint8_t(row[x] - (above ? above[x] : 0));
      best_none += abs(int(int8_t(row[x])));
      best_sub += abs(int(int8_t(sub[x])));
      best_up += abs(int(int8_t(up[x])));
    }
    uint8_t* out = &raw[(line + 1) * y];
    if (best_up <= best_sub && best_up <= best_none) { out[0] = 2; memcpy(out + 1, up.data(), line); }
    else if (best_sub <= best_none) { out[0] = 1; memcpy(out + 1, sub.data(), line); }
    else { out[0] = 0; memcpy(out + 1, row, line); }
  }
  // Run-length matching alone: a few times faster than the default on renders, for files about a quarter larger.
  z_stream z{};
  if (deflateInit2(&z, 6, Z_DEFLATED, 15, 8, Z_RLE) != Z_OK) throw std::runtime_error("cannot compress the PNG");
  std::vector<uint8_t> packed(deflateBound(&z, raw.size()));
  z.next_in = raw.data();
  z.avail_in = uInt(raw.size());
  z.next_out = packed.data();
  z.avail_out = uInt(packed.size());
  const int done = deflate(&z, Z_FINISH);
  const size_t size = z.total_out;
  deflateEnd(&z);
  if (done != Z_STREAM_END) throw std::runtime_error("cannot compress the PNG");
  FILE* file = fopen(path.c_str(), "wb");
  if (!file) throw std::runtime_error("cannot write " + path + ": " + strerror(errno));
  auto big = [](uint8_t* p, uint32_t v) { p[0] = v >> 24; p[1] = v >> 16; p[2] = v >> 8; p[3] = v; };
  auto chunk = [&](const char* kind, const uint8_t* data, size_t n) {
    uint8_t head[8], tail[4];
    big(head, uint32_t(n));
    memcpy(head + 4, kind, 4);
    uint32_t crc = uint32_t(crc32(0, head + 4, 4));
    if (n) crc = uint32_t(crc32(crc, data, uInt(n)));
    big(tail, crc);
    fwrite(head, 1, 8, file);
    if (n) fwrite(data, 1, n, file);
    fwrite(tail, 1, 4, file);
  };
  fwrite("\x89PNG\r\n\x1a\n", 1, 8, file);
  uint8_t header[13] = {0, 0, 0, 0, 0, 0, 0, 0, 8, uint8_t(a.channels == 3 ? 2 : 0), 0, 0, 0};
  big(header, a.w);
  big(header + 4, a.h);
  chunk("IHDR", header, 13);
  chunk("IDAT", packed.data(), size);
  chunk("IEND", nullptr, 0);
  bool failed = ferror(file);
  if (fclose(file) != 0 || failed) throw std::runtime_error("cannot write " + path);
}
static Json op_save(const Json& q) { write_png(image_of(q), q.at("path").string()); return Json::object(); }

static Register r1("view_new", op_new), r2("view_free", op_free), r3("view_pixel_color", op_pixel), r4("view_paste", op_paste),
    r5("view_resize", op_resize), r6("view_object_mask", op_object_mask), r7("view_threshold", op_threshold), r8("view_chop", op_chop),
    r9("view_count", op_count), r10("view_edge_mask", op_edge_mask), r11("view_line", op_line), r12("view_rect", op_rect),
    r13("view_dot", op_dot), r14("view_save", op_save), r15("view_strokes", op_strokes);
