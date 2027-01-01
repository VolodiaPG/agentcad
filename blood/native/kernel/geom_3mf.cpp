// Files for a slicer: a 3MF with one object for each part, and the settings that a part asks for.
#include "geom_util.hpp"
#include <BRepBuilderAPI_Copy.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <Poly_PolygonOnTriangulation.hxx>
#include <Poly_Triangulation.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Compound.hxx>
#include <array>
#include <cerrno>
#include <cstring>
#include <numeric>
#include <stdexcept>
#include <unordered_map>
#include <vector>
#include <zlib.h>

// {shapes: [shape]} -> {shape}: the shapes in one container, each where it is.
static Json geom_gather(const Json& q) {
  TopoDS_Compound all;
  BRep_Builder builder;
  builder.MakeCompound(all);
  for (auto& one : q.at("shapes").items) builder.Add(all, kept(Json::object().set("shape", one)));
  return Json::object().set("shape", keep(all));
}
static Register r1("geom_gather", geom_gather);

namespace {
struct Mesh {
  std::vector<gp_Pnt> points;
  std::vector<std::array<int, 3>> triangles;
  // Whether each side of a triangle has exactly one neighbor.
  bool closed = true;
};

// Points that are the same one.
struct Groups {
  std::vector<int> up;
  int add() { up.push_back(int(up.size())); return up.back(); }
  int top(int i) { while (up[i] != i) i = up[i] = up[up[i]]; return i; }
  void join(int a, int b) { up[top(a)] = top(b); }
};
}  // namespace

// OpenCascade gives each face a mesh of its own. Faces that meet at an edge divide it equally, so the edge says which
// of their points are one. A slicer needs them to be one to know what is inside.
static Mesh mesh_of(const TopoDS_Shape& original, double deflection, double angle) {
  // The copy has no mesh yet. An old one that is fine enough would be kept, whatever its angles are.
  TopoDS_Shape shape = BRepBuilderAPI_Copy(original, true, false).Shape();
  BRepMesh_IncrementalMesh mesher(shape, deflection, false, angle, true);
  Groups groups;
  std::vector<gp_Pnt> points;
  std::vector<std::array<int, 3>> triangles;
  ShapeSet vertices, edges;
  std::vector<int> vertex_points;
  std::vector<std::vector<int>> edge_points;
  auto point_of = [&](const TopoDS_Vertex& vertex) {
    int i = vertices.Add(vertex);
    if (i > int(vertex_points.size())) {
      vertex_points.push_back(groups.add());
      points.push_back(BRep_Tool::Pnt(vertex));
    }
    return vertex_points[i - 1];
  };
  for (TopExp_Explorer f(shape, TopAbs_FACE); f.More(); f.Next()) {
    TopoDS_Face face = TopoDS::Face(f.Current());
    TopLoc_Location location;
    Handle(Poly_Triangulation) mesh = BRep_Tool::Triangulation(face, location);
    if (mesh.IsNull()) throw std::runtime_error("a face has no mesh");
    int first = int(points.size());
    for (int i = 1; i <= mesh->NbNodes(); i++) {
      points.push_back(mesh->Node(i).Transformed(location.Transformation()));
      groups.add();
    }
    for (int i = 1; i <= mesh->NbTriangles(); i++) {
      int a, b, c;
      mesh->Triangle(i).Get(a, b, c);
      if (face.Orientation() == TopAbs_REVERSED) std::swap(b, c);
      triangles.push_back({first + a - 1, first + b - 1, first + c - 1});
    }
    // An edge where a face meets itself comes twice, once in each direction, with other points of the mesh.
    for (TopExp_Explorer e(face.Oriented(TopAbs_FORWARD), TopAbs_EDGE); e.More(); e.Next()) {
      TopoDS_Edge edge = TopoDS::Edge(e.Current());
      Handle(Poly_PolygonOnTriangulation) line = BRep_Tool::PolygonOnTriangulation(edge, mesh, location);
      if (line.IsNull()) continue;
      int count = line->NbNodes();
      TopoDS_Vertex from = TopExp::FirstVertex(edge), to = TopExp::LastVertex(edge);
      if (BRep_Tool::Degenerated(edge)) {  // The tip of a cone or the pole of a sphere: one point.
        if (!from.IsNull()) for (int i = 1; i <= count; i++) groups.join(first + line->Node(i) - 1, point_of(from));
        continue;
      }
      int k = edges.Add(edge);
      if (k > int(edge_points.size())) {
        edge_points.emplace_back();
        for (int i = 1; i <= count; i++) edge_points.back().push_back(first + line->Node(i) - 1);
        if (!from.IsNull()) groups.join(edge_points.back().front(), point_of(from));
        if (!to.IsNull()) groups.join(edge_points.back().back(), point_of(to));
      } else if (int(edge_points[k - 1].size()) == count) {
        for (int i = 1; i <= count; i++) groups.join(first + line->Node(i) - 1, edge_points[k - 1][i - 1]);
      }
    }
  }
  Mesh out;
  std::vector<int> number(points.size(), -1);
  // How often a side is used, in its direction minus against it, and in all.
  std::unordered_map<uint64_t, std::pair<int, int>> sides;
  for (auto& t : triangles) {
    std::array<int, 3> corners;
    for (int i = 0; i < 3; i++) corners[i] = groups.top(t[i]);
    if (corners[0] == corners[1] || corners[1] == corners[2] || corners[2] == corners[0]) continue;
    for (int& corner : corners) {
      if (number[corner] < 0) {
        number[corner] = int(out.points.size());
        out.points.push_back(points[corner]);
      }
      corner = number[corner];
    }
    out.triangles.push_back(corners);
    for (int i = 0; i < 3; i++) {
      uint64_t a = corners[i], b = corners[(i + 1) % 3];
      auto& side = sides[std::min(a, b) << 32 | std::max(a, b)];
      side.first += a < b ? 1 : -1;
      side.second++;
    }
  }
  for (auto& side : sides) if (side.second.first != 0 || side.second.second != 2) { out.closed = false; break; }
  return out;
}

static std::string escaped(const std::string& s) {
  std::string out;
  for (unsigned char c : s) switch (c) {
    case '&': out += "&amp;"; break;
    case '<': out += "&lt;"; break;
    case '>': out += "&gt;"; break;
    case '"': out += "&quot;"; break;
    default: out += c < 32 ? ' ' : char(c);
  }
  return out;
}

namespace {
// A ZIP file, which is what a 3MF is.
struct Zip {
  FILE* file;
  std::string directory;
  uint16_t count = 0;
  static void number(std::string& out, uint32_t v, int bytes) { for (int i = 0; i < bytes; i++) out += char(v >> (8 * i)); }
  void add(const std::string& name, const std::string& data) {
    z_stream z{};
    if (deflateInit2(&z, 6, Z_DEFLATED, -15, 8, Z_DEFAULT_STRATEGY) != Z_OK) throw std::runtime_error("cannot compress the 3MF");
    std::string packed(deflateBound(&z, data.size()), '\0');
    if (data.size() > UINT32_MAX || packed.size() > UINT32_MAX) { deflateEnd(&z); throw std::runtime_error("the model is too large for a 3MF"); }
    z.next_in = (Bytef*)data.data(); z.avail_in = uInt(data.size());
    z.next_out = (Bytef*)packed.data(); z.avail_out = uInt(packed.size());
    int done = deflate(&z, Z_FINISH);
    packed.resize(z.total_out);
    deflateEnd(&z);
    if (done != Z_STREAM_END) throw std::runtime_error("cannot compress the 3MF");
    std::string facts;
    number(facts, 20, 2);          // version 2.0
    number(facts, 0, 2);
    number(facts, 8, 2);           // deflate
    number(facts, 0x00210000, 4);  // 1980-01-01, so that the same model gives the same file
    number(facts, uint32_t(crc32(0, (const Bytef*)data.data(), uInt(data.size()))), 4);
    number(facts, uint32_t(packed.size()), 4);
    number(facts, uint32_t(data.size()), 4);
    number(facts, uint32_t(name.size()), 2);
    number(facts, 0, 2);
    uint32_t at = uint32_t(ftello(file));
    std::string head = "PK\x03\x04" + facts + name;
    fwrite(head.data(), 1, head.size(), file);
    fwrite(packed.data(), 1, packed.size(), file);
    directory += "PK\x01\x02";
    number(directory, 20, 2);
    directory += facts;
    number(directory, 0, 2); number(directory, 0, 2); number(directory, 0, 2); number(directory, 0, 4);
    number(directory, at, 4);
    directory += name;
    count++;
  }
  void end() {
    uint32_t at = uint32_t(ftello(file)), size = uint32_t(directory.size());
    directory += "PK\x05\x06";
    number(directory, 0, 4);
    number(directory, count, 2); number(directory, count, 2);
    number(directory, size, 4); number(directory, at, 4); number(directory, 0, 2);
    fwrite(directory.data(), 1, directory.size(), file);
  }
};
}  // namespace

// {path, title, deflection, angle, objects: [{shape, name, move: [x, y, z], settings: {key: text}}]} -> {closed: [bool]}
static Json geom_3mf(const Json& q) {
  Quiet quiet;
  char line[200];
  std::string model =
      "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
      "<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n"
      " <metadata name=\"Title\">" + escaped(q.at("title").string()) + "</metadata>\n"
      " <metadata name=\"Application\">agentcad</metadata>\n <resources>\n";
  std::string build, settings;
  Json closed = Json::list();
  int id = 0;
  for (auto& object : q.at("objects").items) {
    id++;
    Mesh mesh = mesh_of(kept(object), q.at("deflection").number(), q.at("angle").number());
    closed.add(mesh.closed);
    std::string name = escaped(object.at("name").string());
    model += "  <object id=\"" + std::to_string(id) + "\" type=\"model\" name=\"" + name + "\">\n   <mesh>\n    <vertices>\n";
    for (auto& p : mesh.points) model.append(line, snprintf(line, sizeof line, "<vertex x=\"%.5f\" y=\"%.5f\" z=\"%.5f\"/>\n", p.X(), p.Y(), p.Z()));
    model += "    </vertices>\n    <triangles>\n";
    for (auto& t : mesh.triangles) model.append(line, snprintf(line, sizeof line, "<triangle v1=\"%d\" v2=\"%d\" v3=\"%d\"/>\n", t[0], t[1], t[2]));
    model += "    </triangles>\n   </mesh>\n  </object>\n";
    auto& move = object.at("move").items;
    build.append(line, snprintf(line, sizeof line, "  <item objectid=\"%d\" transform=\"1 0 0 0 1 0 0 0 1 %.5f %.5f %.5f\"/>\n", id, move[0].number(), move[1].number(), move[2].number()));
    const Json& wanted = object.at("settings");
    if (wanted.fields.empty()) continue;
    settings += " <object id=\"" + std::to_string(id) + "\">\n  <metadata key=\"name\" value=\"" + name + "\"/>\n";
    for (auto& [key, value] : wanted.fields) settings += "  <metadata key=\"" + escaped(key) + "\" value=\"" + escaped(value.string()) + "\"/>\n";
    settings += " </object>\n";
  }
  model += " </resources>\n <build>\n" + build + " </build>\n</model>\n";
  const std::string& path = q.at("path").string();
  Zip zip{fopen(path.c_str(), "wb")};
  if (!zip.file) throw std::runtime_error("cannot write " + path + ": " + strerror(errno));
  struct Close { FILE*& file; ~Close() { if (file) fclose(file); } } close{zip.file};
  zip.add("[Content_Types].xml",
          "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n"
          " <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n"
          " <Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\n"
          " <Default Extension=\"config\" ContentType=\"text/xml\"/>\n</Types>\n");
  zip.add("_rels/.rels",
          "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n"
          " <Relationship Target=\"/3D/3dmodel.model\" Id=\"rel-1\" Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\"/>\n</Relationships>\n");
  zip.add("3D/3dmodel.model", model);
  // The place where OrcaSlicer and its relatives keep the settings of an object.
  if (!settings.empty()) zip.add("Metadata/model_settings.config", "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<config>\n" + settings + "</config>\n");
  zip.end();
  bool failed = ferror(zip.file);
  FILE* file = zip.file;
  zip.file = nullptr;
  if (fclose(file) != 0 || failed) throw std::runtime_error("cannot write " + path);
  return Json::object().set("closed", closed);
}
static Register r2("geom_3mf", geom_3mf);
