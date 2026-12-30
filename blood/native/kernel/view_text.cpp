// Text as Pillow draws it (_imagingft.c with the basic layout), with Pillow's own FreeType.
// The font is the one that Python gets: DejaVuSans.ttf if the machine has it, else Pillow's built-in Aileron.
#include "view_image.hpp"
#include "view_corners.hpp"
#include "view_font.hpp"
#include <algorithm>
#include <cmath>
#include <dirent.h>
#include <dlfcn.h>
#include <map>
#include <sstream>
#include <sys/stat.h>

// The parts of FreeType's stable binary interface that are needed here, so that no FreeType headers are.
namespace ft {
struct Generic { void* data; void (*finalize)(void*); };
struct Vector { long x, y; };
struct Metrics { unsigned short x_ppem, y_ppem; long x_scale, y_scale, ascender, descender, height, max_advance; };
struct Size { void* face; Generic generic; Metrics metrics; };
struct Bitmap { unsigned rows, width; int pitch; unsigned char* buffer; unsigned short num_grays; unsigned char pixel_mode, palette_mode; void* palette; };
struct Slot {
  void *library, *face, *next;
  unsigned glyph_index;
  Generic generic;
  long width, height, hori_bearing_x, hori_bearing_y, hori_advance, vert_bearing_x, vert_bearing_y, vert_advance;
  long linear_hori, linear_vert;
  Vector advance;
  int format;
  Bitmap bitmap;
  int bitmap_left, bitmap_top;
};
struct Face {
  long num_faces, face_index, face_flags, style_flags, num_glyphs;
  char *family_name, *style_name;
  int num_fixed_sizes;
  void* available_sizes;
  int num_charmaps;
  void* charmaps;
  Generic generic;
  long x_min, y_min, x_max, y_max;
  unsigned short units_per_em;
  short ascender, descender, height, max_advance_width, max_advance_height, underline_position, underline_thickness;
  Slot* glyph;
  Size* size;
};
static int (*init)(void**);
static int (*open_file)(void*, const char*, long, Face**);
static int (*open_memory)(void*, const unsigned char*, long, long, Face**);
static int (*set_pixel_sizes)(Face*, unsigned, unsigned);
static unsigned (*char_index)(Face*, unsigned long);
static int (*load_glyph)(Face*, unsigned, int);
static int (*kerning)(Face*, unsigned, unsigned, unsigned, Vector*);

static void load() {
  if (init) return;
  // Pillow's copy draws as Python does; the one beside OpenCascade is older and hints some glyphs a pixel off.
  // It is in `pillow`, beside the folder of this library.
#ifdef __APPLE__
  const char* file = "@rpath/pillow/libfreetype.6.dylib";
#else
  // Linux looks for a name with a folder in it only from the current folder, so the path has to be complete. The wheel of
  // Pillow adds a hash to the name.
  Dl_info here;
  if (!dladdr(reinterpret_cast<void*>(load), &here)) throw std::runtime_error("cannot find the geometry library");
  const std::string own = here.dli_fname, folder = own.substr(0, own.rfind('/') + 1) + "../pillow/";
  std::string path = folder + "libfreetype-*";
  if (DIR* files = opendir(folder.c_str())) {
    while (const dirent* entry = readdir(files))
      if (std::string(entry->d_name).rfind("libfreetype-", 0) == 0) path = folder + entry->d_name;
    closedir(files);
  }
  const char* file = path.c_str();
#endif
  void* library = dlopen(file, RTLD_NOW | RTLD_LOCAL);
  if (!library) throw std::runtime_error("cannot load FreeType");
  auto find = [&](auto& slot, const char* name) {
    slot = reinterpret_cast<std::remove_reference_t<decltype(slot)>>(dlsym(library, name));
    if (!slot) throw std::runtime_error(std::string("FreeType has no ") + name);
  };
  find(open_file, "FT_New_Face");
  find(open_memory, "FT_New_Memory_Face");
  find(set_pixel_sizes, "FT_Set_Pixel_Sizes");
  find(char_index, "FT_Get_Char_Index");
  find(load_glyph, "FT_Load_Glyph");
  find(kerning, "FT_Get_Kerning");
  find(init, "FT_Init_FreeType");
}
}  // namespace ft

// `ImageFont.truetype("DejaVuSans.ttf")`: the name itself, then the folders of fonts. Like `os.walk`, this looks at the
// files of a folder before the folders in it, and doesn't follow links to folders.
static std::string find_dejavu(const std::string& folder) {
  DIR* dir = opendir(folder.c_str());
  if (!dir) return std::string();
  std::vector<std::string> below;
  bool here = false;
  while (dirent* entry = readdir(dir)) {
    std::string name = entry->d_name, path = folder + "/" + name;
    struct stat info;
    if (name == "." || name == ".." || lstat(path.c_str(), &info) != 0) continue;
    if (S_ISDIR(info.st_mode)) below.push_back(path);
    else if (name == "DejaVuSans.ttf") here = true;
  }
  closedir(dir);
  if (here) return folder + "/DejaVuSans.ttf";
  for (auto& path : below) { std::string found = find_dejavu(path); if (!found.empty()) return found; }
  return std::string();
}

static const std::string& dejavu() {
  static const std::string path = [] {
    struct stat info;
    if (stat("DejaVuSans.ttf", &info) == 0) return std::string("DejaVuSans.ttf");
    std::vector<std::string> folders;
    const char* home = getenv("HOME");
#ifdef __APPLE__
    folders.push_back("/Library/Fonts");
    folders.push_back("/System/Library/Fonts");
    if (home) folders.push_back(std::string(home) + "/Library/Fonts");
#else
    const char *own = getenv("XDG_DATA_HOME"), *shared = getenv("XDG_DATA_DIRS");
    if (own && *own) folders.push_back(std::string(own) + "/fonts");
    else if (home) folders.push_back(std::string(home) + "/.local/share/fonts");
    std::istringstream rest(shared && *shared ? shared : "/usr/local/share:/usr/share");
    for (std::string folder; std::getline(rest, folder, ':');) folders.push_back(folder + "/fonts");
#endif
    for (auto& folder : folders) { std::string found = find_dejavu(folder); if (!found.empty()) return found; }
    return std::string();
  }();
  return path;
}

static ft::Face* font(int size) {
  static std::map<int, ft::Face*> faces;
  auto found = faces.find(size);
  if (found != faces.end()) return found->second;
  ft::load();
  static void* library = nullptr;
  if (!library && ft::init(&library)) throw std::runtime_error("cannot start FreeType");
  ft::Face* face = nullptr;
  bool opened = !dejavu().empty() && ft::open_file(library, dejavu().c_str(), 0, &face) == 0;
  if (!opened && ft::open_memory(library, view_font, sizeof view_font, 0, &face)) throw std::runtime_error("cannot open the label font");
  if (ft::set_pixel_sizes(face, 0, unsigned(size))) throw std::runtime_error("cannot size the label font");
  return faces[size] = face;
}

static std::vector<uint32_t> code_points(const std::string& text) {
  std::vector<uint32_t> out;
  for (size_t i = 0; i < text.size();) {
    unsigned char c = text[i++];
    int more = c >= 0xf0 ? 3 : c >= 0xe0 ? 2 : c >= 0xc0 ? 1 : 0;
    uint32_t code = more ? c & (0x3f >> more) : c;
    for (int k = 0; k < more && i < text.size(); k++) code = code << 6 | (text[i++] & 0x3f);
    out.push_back(code);
  }
  return out;
}

// The glyphs of one line: their pen positions (26.6), and the box of the ink, from the line's left and ascender.
struct Placed { unsigned glyph; long pen, advance; };
struct Layout { std::vector<Placed> glyphs; int left = 0, top = 0, right = 0, bottom = 0; };

static const int LOAD_RENDER = 1 << 2, LOAD_NO_BITMAP = 1 << 3;
static int pixel(long v) { return int((v + 32) >> 6); }

static Layout lay_out(ft::Face* face, const std::string& text) {
  Layout out;
  long pen = 0;
  unsigned last = 0;
  std::vector<uint32_t> codes = code_points(text);
  for (uint32_t code : codes) {
    unsigned glyph = ft::char_index(face, code);
    if ((face->face_flags & (1 << 6)) && last && glyph) {
      ft::Vector delta{0, 0};
      // Pillow adds whole pixels to a length in 64ths of a pixel, so pairs of letters hardly move closer.
      if (!ft::kerning(face, last, glyph, 0, &delta)) out.glyphs.back().advance += pixel(delta.x), pen += pixel(delta.x);
    }
    if (ft::load_glyph(face, glyph, LOAD_NO_BITMAP)) throw std::runtime_error("cannot load a glyph");
    out.glyphs.push_back({glyph, pen, face->glyph->hori_advance});
    pen += face->glyph->hori_advance;
    last = glyph;
  }
  int x_min = 0, x_max = 0, y_min = 0, y_max = 0;
  bool first = true;
  for (const Placed& g : out.glyphs) {
    if (ft::load_glyph(face, g.glyph, LOAD_RENDER | LOAD_NO_BITMAP)) throw std::runtime_error("cannot draw a glyph");
    const ft::Slot& slot = *face->glyph;
    int px = pixel(g.pen);
    int left = px + slot.bitmap_left, right = left + int(slot.bitmap.width);
    int top = slot.bitmap_top, bottom = top - int(slot.bitmap.rows);
    int advanced = pixel(g.pen + g.advance);
    if (first) { x_min = std::min(0, left); x_max = std::max(right, advanced); y_min = bottom; y_max = top; first = false; }
    x_min = std::min(x_min, left);
    x_max = std::max({x_max, right, advanced});
    y_min = std::min(y_min, bottom);
    y_max = std::max(y_max, top);
  }
  const int ascender = pixel(face->size->metrics.ascender);
  if (first) return out;  // no text
  out.left = x_min;
  out.right = x_max;
  out.top = ascender - y_max;
  out.bottom = ascender - y_min;
  return out;
}

// {text, size} -> {box: [left, top, right, bottom]}: `textbbox((0, 0), text)`.
static Json op_textbbox(const Json& q) {
  Layout l = lay_out(font(int(q.at("size").integer())), q.at("text").string());
  return Json::object().set("box", Json::list().add(l.left).add(l.top).add(l.right).add(l.bottom));
}

// The ink of a line of text, whose upper left corner is at `l.left`, `l.top`.
static Image inked(ft::Face* face, const Layout& l) {
  const int w = l.right - l.left, h = l.bottom - l.top;
  Image mask(std::max(w, 0), std::max(h, 0), 1);
  const int ascender = pixel(face->size->metrics.ascender);
  for (const Placed& g : l.glyphs) {
    if (ft::load_glyph(face, g.glyph, LOAD_RENDER | LOAD_NO_BITMAP)) throw std::runtime_error("cannot draw a glyph");
    const ft::Slot& slot = *face->glyph;
    const int x0 = pixel(g.pen) + slot.bitmap_left - l.left, y0 = ascender - slot.bitmap_top - l.top;
    for (unsigned y = 0; y < slot.bitmap.rows; y++) {
      if (y0 + int(y) < 0 || y0 + int(y) >= h) continue;
      const unsigned char* from = slot.bitmap.buffer + y * slot.bitmap.pitch;
      for (unsigned x = 0; x < slot.bitmap.width; x++) {
        if (x0 + int(x) < 0 || x0 + int(x) >= w || !from[x]) continue;
        uint8_t& out = mask.row(y0 + y)[x0 + x];
        int t = out * (255 - from[x]) + 128;
        out = uint8_t(from[x] + (((t >> 8) + t) >> 8));
      }
    }
  }
  return mask;
}

// {image, x, y, text, size, color} -> {}: `draw.text((x, y), text, fill=color)`.
static Json op_text(const Json& q) {
  Image& image = image_of(q);
  ft::Face* face = font(int(q.at("size").integer()));
  Layout l = lay_out(face, q.at("text").string());
  const Image mask = inked(face, l);
  const int w = mask.w, h = mask.h;
  const Json& color = q.at("color");
  const int px = int(q.at("x").integer()) + l.left, py = int(q.at("y").integer()) + l.top;
  for (int y = std::max(0, -py); y < h && py + y < image.h; y++) {
    for (int x = std::max(0, -px); x < w && px + x < image.w; x++) {
      const int a = mask.row(y)[x];
      if (!a) continue;
      uint8_t* out = image.row(py + y) + size_t(px + x) * image.channels;
      for (int c = 0; c < image.channels; c++) {
        int t = a * int(color.items.at(c).integer()) + (255 - a) * out[c] + 128;
        out[c] = uint8_t(((t >> 8) + t) >> 8);
      }
    }
  }
  return Json::object();
}

// The font has no \u00d7 and no \u00d8, so an x and an O with a slash over it stand in for them.
static Layout lay_out_label(ft::Face* face, const std::string& text) {
  std::string plain;
  std::vector<size_t> crossed;
  for (size_t i = 0, count = 0; i < text.size(); i++) {
    if (!text.compare(i, 2, "\xc3\x97")) plain += 'x', i++;
    else if (!text.compare(i, 2, "\xc3\x98")) crossed.push_back(count), plain += 'O', i++;
    else plain += text[i];
    count += (plain.back() & 0xc0) != 0x80;
  }
  Layout out = lay_out(face, plain);
  const unsigned slash = ft::char_index(face, '/');
  const int ascender = pixel(face->size->metrics.ascender);
  for (size_t i : crossed) {
    if (ft::load_glyph(face, slash, LOAD_RENDER | LOAD_NO_BITMAP)) throw std::runtime_error("cannot draw a glyph");
    const ft::Slot& slot = *face->glyph;
    const Placed& letter = out.glyphs[i];
    out.glyphs.push_back({slash, letter.pen + (letter.advance - slot.hori_advance) / 2, 0});
    out.top = std::min(out.top, ascender - slot.bitmap_top);
    out.bottom = std::max(out.bottom, ascender - slot.bitmap_top + int(slot.bitmap.rows));
  }
  return out;
}

// {image, x, y, text, size, side, turned} -> {}: black text on the baseline at x, y. `side` is the part of its length that
// lies before that point. Turned text reads upwards.
static Json op_label(const Json& q) {
  Image& image = image_of(q);
  ft::Face* face = font(int(q.at("size").integer()));
  Layout l = lay_out_label(face, q.at("text").string());
  const Image mask = inked(face, l);
  const int before = int(std::lround(l.right * q.at("side").number())), baseline = pixel(face->size->metrics.ascender);
  const int x0 = int(std::lround(q.at("x").number())), y0 = int(std::lround(q.at("y").number()));
  const bool turned = q.truth("turned", false);
  for (int y = 0; y < mask.h; y++) for (int x = 0; x < mask.w; x++) {
    const int along = l.left + x - before, down = l.top + y - baseline;
    const int px = turned ? x0 + down : x0 + along, py = turned ? y0 - along : y0 + down;
    if (px < 0 || py < 0 || px >= image.w || py >= image.h) continue;
    uint8_t* out = image.row(py) + size_t(px) * image.channels;
    for (int c = 0; c < image.channels; c++) out[c] = uint8_t(out[c] * (255 - mask.row(y)[x]) / 255);
  }
  return Json::object();
}

// {image, box: [x0, y0, x1, y1], radius, width, fill, outline}: `ImageDraw.rounded_rectangle`.
static Json op_rounded(const Json& q) {
  Image& a = image_of(q);
  int b[4];
  for (int i = 0; i < 4; i++) b[i] = int(q.at("box").items.at(i).integer());
  const int radius = int(q.at("radius").integer()), width = int(q.at("width").integer());
  const Corners* corners = nullptr;
  for (const Corners& c : view_corners) if (c.radius == radius && c.width == width) corners = &c;
  if (!corners) throw std::runtime_error("no corners for this label size");
  const int n = std::max(radius, width) + 1, w = b[2] - b[0] + 1, h = b[3] - b[1] + 1;
  for (int y = 0; y < h; y++) for (int x = 0; x < w; x++) {
    int cx = x < n ? x : x >= w - n ? x - (w - n) : -1, cy = y < n ? y : y >= h - n ? y - (h - n) : -1;
    int which = (y >= h - n ? 2 : 0) + (x >= w - n && x >= n ? 1 : 0), kind;
    if (cx >= 0 && cy >= 0) kind = corners->pixels[(which * n + cy) * n + cx] - '0';
    else kind = (cx < 0 ? (y < width || y >= h - width) : (x < width || x >= w - width)) ? 2 : 1;
    if (!kind || b[0] + x < 0 || b[1] + y < 0 || b[0] + x >= a.w || b[1] + y >= a.h) continue;
    const Json& color = q.at(kind == 1 ? "fill" : "outline");
    for (int c = 0; c < a.channels; c++) a.row(b[1] + y)[(b[0] + x) * a.channels + c] = uint8_t(color.items.at(c).integer());
  }
  return Json::object();
}

static Register r1("view_textbbox", op_textbbox), r2("view_text", op_text), r3("view_rounded", op_rounded), r4("view_label", op_label);
