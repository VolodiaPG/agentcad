// What the validation layers ask OpenCascade (validation.py, validation_guidance.py).
#include "geom_util.hpp"
#include <BRepAdaptor_Curve.hxx>
#include <BRepBndLib.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepCheck_ListIteratorOfListOfStatus.hxx>
#include <BRepCheck_Result.hxx>
#include <BRepCheck_Shell.hxx>
#include <BRepExtrema_DistShapeShape.hxx>
#include <BRepGProp.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepTools.hxx>
#include <BRep_Tool.hxx>
#include <Bnd_Box.hxx>
#include <GProp_GProps.hxx>
#include <Poly_PolygonOnTriangulation.hxx>
#include <Poly_Triangulation.hxx>
#include <Standard_Failure.hxx>
#include <TopExp_Explorer.hxx>
#include <TopTools_IndexedDataMapOfShapeListOfShape.hxx>
#include <TopTools_ListIteratorOfListOfShape.hxx>
#include <TopoDS.hxx>
#include <set>
#include <unistd.h>

static const char* STATUS[] = {
  "NoError", "InvalidPointOnCurve", "InvalidPointOnCurveOnSurface", "InvalidPointOnSurface", "No3DCurve", "Multiple3DCurve",
  "Invalid3DCurve", "NoCurveOnSurface", "InvalidCurveOnSurface", "InvalidCurveOnClosedSurface", "InvalidSameRangeFlag",
  "InvalidSameParameterFlag", "InvalidDegeneratedFlag", "FreeEdge", "InvalidMultiConnexity", "InvalidRange", "EmptyWire",
  "RedundantEdge", "SelfIntersectingWire", "NoSurface", "InvalidWire", "RedundantWire", "IntersectingWires",
  "InvalidImbricationOfWires", "EmptyShell", "RedundantFace", "InvalidImbricationOfShells", "UnorientableShape", "NotClosed",
  "NotConnected", "SubshapeNotInShape", "BadOrientation", "BadOrientationOfSubshape", "InvalidPolygonOnTriangulation",
  "InvalidToleranceValue", "EnclosedRegion", "CheckFail"};

// The names of the errors the analyzer holds for one entity. It reads them only for an entity it already faults,
// since that read is slow.
static void statuses(const BRepCheck_Analyzer& analyzer, const TopoDS_Shape& entity, std::set<std::string>& found) {
  if (analyzer.IsValid(entity)) return;
  const Handle(BRepCheck_Result)& result = analyzer.Result(entity);
  if (result.IsNull()) return;
  for (BRepCheck_ListIteratorOfListOfStatus it(result->Status()); it.More(); it.Next())
    if (it.Value() != BRepCheck_NoError) found.insert(std::string("BRepCheck_") + STATUS[it.Value()]);
}
static Json names(const std::set<std::string>& found) { Json list = Json::list(); for (auto& n : found) list.add(n); return list; }

// {shape, entities} -> {valid, errors, entities: [{kind, id, errors}]}
static Json geom_brep_check(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  BRepCheck_Analyzer analyzer(shape);
  bool ok = analyzer.IsValid();
  std::set<std::string> errors;
  Json entities = Json::list();
  if (!ok) {
    for (TopAbs_ShapeEnum kind : {TopAbs_FACE, TopAbs_EDGE, TopAbs_WIRE, TopAbs_SHELL})
      for (TopExp_Explorer e(shape, kind); e.More(); e.Next()) statuses(analyzer, e.Current(), errors);
    if (q.truth("entities", true)) {
      const std::pair<const char*, TopAbs_ShapeEnum> kinds[] = {{"face", TopAbs_FACE}, {"edge", TopAbs_EDGE}, {"vertex", TopAbs_VERTEX}};
      for (auto& [name, kind] : kinds) {
        auto map = indexed(shape, kind);
        for (int i = 1; i <= map.Extent(); i++) {
          std::set<std::string> found;
          statuses(analyzer, map.FindKey(i), found);
          if (kind == TopAbs_FACE)
            for (TopExp_Explorer w(map.FindKey(i), TopAbs_WIRE); w.More(); w.Next()) statuses(analyzer, w.Current(), found);
          if (!found.empty()) entities.add(Json::object().set("kind", name).set("id", i).set("errors", names(found)));
        }
      }
    }
  }
  return Json::object().set("valid", ok).set("errors", names(errors)).set("entities", entities);
}
static Register r1("geom_brep_check", geom_brep_check);

static Json geom_shells(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  auto edges = indexed(shape, TopAbs_EDGE);
  TopTools_IndexedMapOfShape shelled;
  std::vector<TopoDS_Shape> open;
  int closed = 0;
  for (TopExp_Explorer e(shape, TopAbs_SHELL); e.More(); e.Next()) {
    TopoDS_Shell shell = TopoDS::Shell(e.Current());
    TopExp::MapShapes(shell, TopAbs_FACE, shelled);
    if (BRepCheck_Shell(shell).Closed() == BRepCheck_NoError) closed++;
    else open.push_back(shell);
  }
  auto faces = indexed(shape, TopAbs_FACE);
  Json loose = Json::list();
  std::vector<int> loose_ids;
  for (int i = 1; i <= faces.Extent(); i++)
    if (!shelled.Contains(faces.FindKey(i))) { loose.add(i); loose_ids.push_back(i); }
  Json free_edges = Json::list();
  std::set<int> seen;
  TopTools_IndexedDataMapOfShapeListOfShape full;
  TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, full);
  auto collect = [&](const TopoDS_Shape& container) {
    TopTools_IndexedDataMapOfShapeListOfShape ancestry;
    TopExp::MapShapesAndAncestors(container, TopAbs_EDGE, TopAbs_FACE, ancestry);
    for (int i = 1; i <= ancestry.Extent(); i++) {
      const TopoDS_Shape& edge = ancestry.FindKey(i);
      if (ancestry.FindFromIndex(i).Extent() >= 2) continue;
      int id = edges.FindIndex(edge);
      if (!seen.insert(id).second) continue;
      TopoDS_Edge e = TopoDS::Edge(edge);
      GProp_GProps props;
      BRepGProp::LinearProperties(e, props);
      BRepAdaptor_Curve curve(e);
      gp_Pnt first = curve.Value(curve.FirstParameter()), last = curve.Value(curve.LastParameter());
      std::set<int> owners;
      for (TopTools_ListIteratorOfListOfShape it(full.FindFromKey(edge)); it.More(); it.Next()) owners.insert(faces.FindIndex(it.Value()));
      Json ids = Json::list();
      for (int owner : owners) ids.add(owner);
      free_edges.add(Json::object().set("id", id).set("length", props.Mass()).set("first", point(first)).set("last", point(last)).set("face_ids", ids));
    }
  };
  for (auto& shell : open) collect(shell);
  for (int id : loose_ids) collect(faces.FindKey(id));
  return Json::object().set("closed", closed).set("open", int(open.size())).set("loose", loose).set("free_edges", free_edges);
}
static Register r2("geom_shells", geom_shells);

static Json geom_structure(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  auto solids = indexed(shape, TopAbs_SOLID);
  int shells = indexed(shape, TopAbs_SHELL).Extent();
  auto faces = indexed(shape, TopAbs_FACE);
  int edges = indexed(shape, TopAbs_EDGE).Extent();
  TopTools_IndexedMapOfShape inside;
  for (int i = 1; i <= solids.Extent(); i++) TopExp::MapShapes(solids.FindKey(i), TopAbs_FACE, inside);
  int loose = 0;
  for (int i = 1; i <= faces.Extent(); i++) loose += !inside.Contains(faces.FindKey(i));
  bool covers = false;
  if (solids.Extent() == 1 && loose == 0) {
    const TopoDS_Shape& solid = solids.FindKey(1);
    int solid_edges = indexed(solid, TopAbs_EDGE).Extent();
    int vertices = indexed(shape, TopAbs_VERTEX).Extent();
    int solid_vertices = indexed(solid, TopAbs_VERTEX).Extent();
    covers = edges == solid_edges && vertices == solid_vertices;
  }
  return Json::object().set("solids", solids.Extent()).set("shells", shells).set("faces", faces.Extent()).set("edges", edges)
      .set("loose", loose).set("covers", covers);
}
static Register r3("geom_structure", geom_structure);

// {shape} -> {min_area (null without faces), max_tolerance}
static Json geom_advisory(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  double area = 0, tolerance = 0;
  bool any = false;
  for (TopExp_Explorer e(shape, TopAbs_FACE); e.More(); e.Next()) {
    TopoDS_Face face = TopoDS::Face(e.Current());
    GProp_GProps props;
    BRepGProp::SurfaceProperties(face, props);
    double a = std::abs(props.Mass());
    if (!any || a < area) area = a;
    any = true;
    tolerance = std::max(tolerance, BRep_Tool::Tolerance(face));
  }
  for (TopExp_Explorer e(shape, TopAbs_EDGE); e.More(); e.Next()) tolerance = std::max(tolerance, BRep_Tool::Tolerance(TopoDS::Edge(e.Current())));
  for (TopExp_Explorer e(shape, TopAbs_VERTEX); e.More(); e.Next()) tolerance = std::max(tolerance, BRep_Tool::Tolerance(TopoDS::Vertex(e.Current())));
  return Json::object().set("min_area", any ? Json(area) : Json()).set("max_tolerance", tolerance);
}
static Register r4("geom_advisory", geom_advisory);

// {shape} -> {low, high} of the loose box, or {} for a shape with no extent
static Json geom_loose_box(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  BRepTools::Clean(shape);
  Bnd_Box box;
  BRepBndLib::Add(shape, box);
  if (box.IsVoid()) return Json::object();
  double v[6];
  box.Get(v[0], v[1], v[2], v[3], v[4], v[5]);
  return Json::object().set("low", Json::point(v[0], v[1], v[2])).set("high", Json::point(v[3], v[4], v[5]));
}
static Register r5("geom_loose_box", geom_loose_box);

// Big arrays go to a file as raw numbers, each block after its length. JSON would cost more than the mesher.
template <class T> static void block(FILE* f, const std::vector<T>& values) {
  int64_t n = values.size();
  fwrite(&n, sizeof n, 1, f);
  if (n) fwrite(values.data(), sizeof(T), n, f);
}

// {shape, deflection, parallel, ceiling, path} -> the triangulation, numbered so that node `k` of face `f` comes after every
// node of the faces before it. {count} alone above the ceiling.
static Json geom_tessellate(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  // OCCT's thread pool doesn't survive a fork.
  static pid_t pool = 0;
  bool parallel = q.truth("parallel", true) && (!pool || pool == getpid());
  if (parallel) pool = getpid();
  Quiet quiet;
  BRepTools::Clean(shape);
  BRepMesh_IncrementalMesh mesher(shape, q.at("deflection").number(), false, 0.5, parallel);
  auto faces = indexed(shape, TopAbs_FACE), edges = indexed(shape, TopAbs_EDGE), vertices = indexed(shape, TopAbs_VERTEX);
  std::vector<double> coords;
  std::vector<int64_t> triangles, polygons, missing;
  int64_t offset = 0, count = 0;
  const int64_t ceiling = q.at("ceiling").integer();
  for (int fi = 1; fi <= faces.Extent(); fi++) {
    TopoDS_Face face = TopoDS::Face(faces.FindKey(fi));
    TopLoc_Location location;
    Handle(Poly_Triangulation) mesh = BRep_Tool::Triangulation(face, location);
    if (mesh.IsNull() || !mesh->NbTriangles()) { missing.push_back(fi); continue; }
    count += mesh->NbTriangles();
    if (count > ceiling) continue;
    gp_Trsf transform = location.Transformation();
    for (int k = 1; k <= mesh->NbNodes(); k++) {
      gp_Pnt p = mesh->Node(k).Transformed(transform);
      coords.push_back(p.X()); coords.push_back(p.Y()); coords.push_back(p.Z());
    }
    bool flip = face.Orientation() == TopAbs_REVERSED;
    for (int t = 1; t <= mesh->NbTriangles(); t++) {
      int a, b, c;
      mesh->Triangle(t).Get(a, b, c);
      if (flip) std::swap(b, c);
      triangles.push_back(offset + a - 1); triangles.push_back(offset + b - 1); triangles.push_back(offset + c - 1); triangles.push_back(fi);
    }
    for (TopExp_Explorer e(face, TopAbs_EDGE); e.More(); e.Next()) {
      TopoDS_Edge edge = TopoDS::Edge(e.Current());
      const Handle(Poly_PolygonOnTriangulation)& polygon = BRep_Tool::PolygonOnTriangulation(edge, mesh, location);
      if (polygon.IsNull() || !polygon->NbNodes()) continue;
      // length, edge, degenerate, first vertex, last vertex, nodes
      polygons.push_back(4 + polygon->NbNodes());
      polygons.push_back(edges.FindIndex(edge));
      polygons.push_back(BRep_Tool::Degenerated(edge) ? 1 : 0);
      polygons.push_back(vertices.FindIndex(TopExp::FirstVertex(edge, false)));
      polygons.push_back(vertices.FindIndex(TopExp::LastVertex(edge, false)));
      for (int i = 1; i <= polygon->NbNodes(); i++) polygons.push_back(offset + polygon->Node(i) - 1);
    }
    offset += mesh->NbNodes();
  }
  if (count > ceiling) return Json::object().set("count", count);
  FILE* f = fopen(q.at("path").string().c_str(), "wb");
  if (!f) throw std::runtime_error("cannot write the tessellation");
  block(f, coords);
  block(f, triangles);
  block(f, polygons);
  block(f, missing);
  if (fclose(f)) throw std::runtime_error("cannot write the tessellation");
  return Json::object().set("count", count);
}
static Register r6("geom_tessellate", geom_tessellate);

// Boxes to prune the part distance checks. Never evidence of contact.
static bool connection_box(const TopoDS_Shape& shape, Bnd_Box& box) {
  try {
    BRepBndLib::Add(shape, box);
    box.Enlarge(1e-7);
    return !(box.IsVoid() || box.IsWhole());
  } catch (const Standard_Failure&) {
    return false;
  }
}
// {shapes} -> {gaps: [[box distance for every other shape]]}
static Json geom_box_gaps(const Json& q) {
  std::vector<Bnd_Box> boxes;
  std::vector<bool> usable;
  for (auto& id : q.at("shapes").items) {
    Bnd_Box box;
    usable.push_back(connection_box(kept(Json::object().set("shape", id.integer())), box));
    boxes.push_back(box);
  }
  Json gaps = Json::list();
  for (size_t i = 0; i < boxes.size(); i++) {
    Json row = Json::list();
    for (size_t j = 0; j < boxes.size(); j++) {
      double d = 0;
      if (i != j && usable[i] && usable[j]) { try { d = boxes[i].Distance(boxes[j]); } catch (const Standard_Failure&) { d = 0; } }
      row.add(d);
    }
    gaps.add(row);
  }
  return Json::object().set("gaps", gaps);
}
static Register r7("geom_box_gaps", geom_box_gaps);

// {a, b} -> {distance}, or {} if it couldn't be found
static Json geom_distance(const Json& q) {
  try {
    BRepExtrema_DistShapeShape tool(kept(q, "a"), kept(q, "b"));
    if (tool.IsDone()) return Json::object().set("distance", tool.Value());
  } catch (const Standard_Failure&) {}
  return Json::object();
}
static Register r8("geom_distance", geom_distance);
