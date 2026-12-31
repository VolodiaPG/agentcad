// What an exploded view needs from the shapes: which part is in front of which along an axis, the parts at other places, and
// a visible point of each. Blood decides where the parts go.
#include "geom_util.hpp"
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <Poly_Triangulation.hxx>
#include <TopExp_Explorer.hxx>
#include <TopLoc_Location.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Compound.hxx>
#include <algorithm>
#include <array>
#include <cmath>
#include <limits>

using Corner = std::array<double, 3>;
using Triangle = std::array<Corner, 3>;

static std::vector<TopoDS_Shape> parts_of(const Json& q) {
  std::vector<TopoDS_Shape> out;
  for (const Json& handle : q.at("shapes").items) out.push_back(kept(Json::object().set("shape", handle)));
  return out;
}

static std::vector<Triangle> triangles_of(const TopoDS_Shape& shape, double deflection) {
  BRepMesh_IncrementalMesh mesher(shape, deflection, false, 0.5, true);
  std::vector<Triangle> out;
  for (TopExp_Explorer e(shape, TopAbs_FACE); e.More(); e.Next()) {
    TopLoc_Location location;
    const auto mesh = BRep_Tool::Triangulation(TopoDS::Face(e.Current()), location);
    if (mesh.IsNull()) continue;
    for (int i = 1; i <= mesh->NbTriangles(); i++) {
      int corners[3];
      mesh->Triangle(i).Get(corners[0], corners[1], corners[2]);
      Triangle t;
      for (int k = 0; k < 3; k++) {
        const gp_Pnt p = mesh->Node(corners[k]).Transformed(location.Transformation());
        t[k] = {p.X(), p.Y(), p.Z()};
      }
      out.push_back(t);
    }
  }
  return out;
}

// Calls `at(column, row, depth)` for each cell of a grid whose middle is in the triangle. `u`, `v` and `w` are the places of
// the coordinates in a corner: right, up and toward the eye.
template <class At>
static void cover(const Triangle& t, int u, int v, int w, const double low[2], const double cell[2], const int count[2], At at) {
  const double area = (t[1][u] - t[0][u]) * (t[2][v] - t[0][v]) - (t[2][u] - t[0][u]) * (t[1][v] - t[0][v]);
  if (area == 0) return;
  int from[2], to[2];
  for (int k = 0; k < 2; k++) {
    const int axis = k ? v : u;
    const auto [least, most] = std::minmax({t[0][axis], t[1][axis], t[2][axis]});
    from[k] = int(std::max(0.0, std::ceil((least - low[k]) / cell[k] - 0.5)));
    to[k] = int(std::min(count[k] - 1.0, std::floor((most - low[k]) / cell[k] - 0.5)));
  }
  for (int i = from[0]; i <= to[0]; i++) {
    const double x = low[0] + (i + 0.5) * cell[0];
    for (int j = from[1]; j <= to[1]; j++) {
      const double y = low[1] + (j + 0.5) * cell[1];
      const double b = ((x - t[0][u]) * (t[2][v] - t[0][v]) - (t[2][u] - t[0][u]) * (y - t[0][v])) / area;
      const double c = ((t[1][u] - t[0][u]) * (y - t[0][v]) - (x - t[0][u]) * (t[1][v] - t[0][v])) / area;
      if (b < 0 || c < 0 || b + c > 1) continue;
      at(i, j, t[0][w] + b * (t[1][w] - t[0][w]) + c * (t[2][w] - t[0][w]));
    }
  }
}

// {shapes, boxes: [[[low, high] for x, y and z]], tolerance}
// -> {pairs: [[axis, i, j, above, below, blocked, shared]]}, for each two parts that are in line with each other along the axis.
// A grid of rays along the axis goes through the space that both boxes share. `shared` rays meet both parts. On `above` of them,
// all of part i is above part j, on `below` all of it is below, and on `blocked` neither can leave without meeting the other.
static Json pairs(const Json& q) {
  constexpr int CELLS = 24;
  Quiet quiet;
  const auto shapes = parts_of(q);
  const double tolerance = q.at("tolerance").number();
  std::vector<std::array<std::array<double, 2>, 3>> boxes;
  for (const Json& box : q.at("boxes").items) {
    auto& own = boxes.emplace_back();
    for (int a = 0; a < 3; a++) for (int k = 0; k < 2; k++) own[a][k] = box.items.at(a).items.at(k).number();
  }
  std::vector<std::vector<Triangle>> meshes;
  for (const auto& shape : shapes) meshes.push_back(triangles_of(shape, tolerance));
  constexpr double NONE = std::numeric_limits<double>::infinity();
  using Reach = std::array<std::array<double, 2>, CELLS * CELLS>;
  Json out = Json::list();
  for (int w = 0; w < 3; w++) {
    const int u = (w + 1) % 3, v = (w + 2) % 3, count[2] = {CELLS, CELLS};
    for (size_t i = 0; i < shapes.size(); i++) for (size_t j = i + 1; j < shapes.size(); j++) {
      double low[2], cell[2];
      bool in_line = true;
      for (int k = 0; k < 2; k++) {
        const int axis = k ? v : u;
        low[k] = std::max(boxes[i][axis][0], boxes[j][axis][0]);
        const double size = std::min(boxes[i][axis][1], boxes[j][axis][1]) - low[k];
        in_line = in_line && size > tolerance;
        cell[k] = size / CELLS;
      }
      if (!in_line) continue;
      Reach reach[2];
      for (int k = 0; k < 2; k++) {
        reach[k].fill({NONE, -NONE});
        for (const Triangle& t : meshes[k ? j : i])
          cover(t, u, v, w, low, cell, count, [&](int column, int row, double depth) {
            auto& own = reach[k][column * CELLS + row];
            own[0] = std::min(own[0], depth), own[1] = std::max(own[1], depth);
          });
      }
      int above = 0, below = 0, blocked = 0, shared = 0;
      for (int c = 0; c < CELLS * CELLS; c++) {
        const auto &a = reach[0][c], &b = reach[1][c];
        if (a[0] > a[1] || b[0] > b[1]) continue;
        shared++;
        const bool over = a[0] >= b[1] - tolerance, under = a[1] <= b[0] + tolerance;
        above += over && !under, below += under && !over, blocked += !over && !under;
      }
      out.add(Json::list().add(w).add(int(i)).add(int(j)).add(above).add(below).add(blocked).add(shared));
    }
  }
  return Json::object().set("pairs", out);
}

// {shapes, offsets: [[x, y, z]]} -> {shape, shapes}: the shapes at their new places, together and one by one
static Json moved(const Json& q) {
  const auto shapes = parts_of(q);
  TopoDS_Compound all;
  BRep_Builder builder;
  builder.MakeCompound(all);
  Json each = Json::list();
  for (size_t i = 0; i < shapes.size(); i++) {
    const auto& by = q.at("offsets").items.at(i).items;
    gp_Trsf shift;
    shift.SetTranslation(gp_Vec(by.at(0).number(), by.at(1).number(), by.at(2).number()));
    const TopoDS_Shape there = shapes[i].Moved(TopLoc_Location(shift));
    builder.Add(all, there);
    each.add(keep(there));
  }
  return Json::object().set("shape", keep(all)).set("shapes", each);
}

// {shapes, toward, right, deflection} -> {points: [[right, up] or null]}: a point of each shape that nothing covers, on the plane of
// `drawing_view`. It is as close to the middle of the visible area as possible, and not at its border if there is room.
static Json seen(const Json& q) {
  Quiet quiet;
  auto way = [&](const char* key) { const auto& v = q.at(key).items; return gp_Dir(v.at(0).number(), v.at(1).number(), v.at(2).number()); };
  const gp_Dir toward = way("toward"), right = way("right"), up = toward.Crossed(right);
  std::vector<std::vector<Triangle>> meshes;
  double low[2] = {1e300, 1e300}, high[2] = {-1e300, -1e300};
  for (const auto& shape : parts_of(q)) {
    auto mesh = triangles_of(shape, q.at("deflection").number());
    for (Triangle& t : mesh) for (Corner& c : t) {
      const gp_XYZ p(c[0], c[1], c[2]);
      c = {p.Dot(right.XYZ()), p.Dot(up.XYZ()), p.Dot(toward.XYZ())};
      for (int k = 0; k < 2; k++) low[k] = std::min(low[k], c[k]), high[k] = std::max(high[k], c[k]);
    }
    meshes.push_back(std::move(mesh));
  }
  const double size = std::max({high[0] - low[0], high[1] - low[1], 1e-9}) / 800, cell[2] = {size, size};
  const int count[2] = {std::max(1, int(std::ceil((high[0] - low[0]) / size))), std::max(1, int(std::ceil((high[1] - low[1]) / size)))};
  std::vector<double> depth(size_t(count[0]) * count[1], -1e300);
  std::vector<int> owner(depth.size(), -1);
  for (size_t i = 0; i < meshes.size(); i++)
    for (const Triangle& t : meshes[i])
      cover(t, 0, 1, 2, low, cell, count, [&](int column, int row, double at) {
        const size_t c = size_t(column) * count[1] + row;
        if (at > depth[c]) depth[c] = at, owner[c] = int(i);
      });
  Json points = Json::list();
  for (int i = 0; i < int(meshes.size()); i++) {
    double sum[2] = {0, 0}, number = 0;
    for (int x = 0; x < count[0]; x++) for (int y = 0; y < count[1]; y++)
      if (owner[size_t(x) * count[1] + y] == i) sum[0] += x, sum[1] += y, number++;
    if (!number) { points.add(Json()); continue; }
    double best = 1e300;
    int at[2] = {0, 0};
    for (int x = 0; x < count[0]; x++) for (int y = 0; y < count[1]; y++) {
      if (owner[size_t(x) * count[1] + y] != i) continue;
      bool inner = true;
      for (int dx = -3; dx <= 3; dx += 3) for (int dy = -3; dy <= 3; dy += 3)
        inner = inner && x + dx >= 0 && x + dx < count[0] && y + dy >= 0 && y + dy < count[1] && owner[size_t(x + dx) * count[1] + y + dy] == i;
      const double far = std::hypot(x - sum[0] / number, y - sum[1] / number) + (inner ? 0 : 1e6);
      if (far < best) best = far, at[0] = x, at[1] = y;
    }
    points.add(Json::list().add(low[0] + (at[0] + 0.5) * size).add(low[1] + (at[1] + 0.5) * size));
  }
  return Json::object().set("points", points);
}

static Register r1("explode_pairs", pairs), r2("explode_moved", moved), r3("explode_seen", seen);
