// What inspection asks of saved geometry (geometry_manifest.py, geometry_search_index.py, commands/inspect_cmd.py).
#include "geom_util.hpp"
#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepBndLib.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_Transform.hxx>
#include <BRepExtrema_DistShapeShape.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <Bnd_Box.hxx>
#include <ShapeAnalysis_Shell.hxx>
#include <TopExp_Explorer.hxx>
#include <TopTools_IndexedDataMapOfShapeListOfShape.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Compound.hxx>
#include <TopoDS_Iterator.hxx>
#include <algorithm>
#include <cmath>
#include <gp_Ax3.hxx>
#include <gp_Pln.hxx>

static const TopAbs_ShapeEnum KINDS[] = {TopAbs_SOLID, TopAbs_FACE, TopAbs_EDGE};

// {shape} -> {shape, same}: every leaf in one compound. `same` says that the indexed maps kept their members.
static Json insp_flat(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  BRep_Builder builder;
  TopoDS_Compound flat;
  builder.MakeCompound(flat);
  auto leaves = [&](auto& self, const TopoDS_Shape& raw) -> void {
    if (raw.ShapeType() == TopAbs_COMPOUND || raw.ShapeType() == TopAbs_COMPSOLID) {
      for (TopoDS_Iterator children(raw); children.More(); children.Next()) self(self, children.Value());
    } else builder.Add(flat, raw);
  };
  leaves(leaves, shape);
  bool same = true;
  for (TopAbs_ShapeEnum kind : KINDS) {
    auto before = indexed(shape, kind), after = indexed(flat, kind);
    same = same && before.Extent() == after.Extent();
    for (int i = 1; same && i <= before.Extent(); i++) same = before.FindKey(i).IsEqual(after.FindKey(i));
  }
  return Json::object().set("shape", keep(flat)).set("same", same);
}
static Register r1("insp_flat", insp_flat);

static int kind_of(const std::string& name) { return name == "solid" ? 0 : name == "face" ? 1 : 2; }

// {shape, kind, index} -> {shape}
static Json insp_member(const Json& q) {
  auto map = indexed(kept(q), KINDS[kind_of(q.at("kind").string())]);
  return Json::object().set("shape", keep(map.FindKey(int(q.at("index").integer()))));
}
static Register r2("insp_member", insp_member);

// {shape, solids, faces, edges} -> {shape}: the solids, then the faces and edges that they don't cover.
static Json insp_compound(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  TopoDS_Compound target;
  BRep_Builder builder;
  builder.MakeCompound(target);
  auto solids = indexed(shape, TopAbs_SOLID);
  for (const Json& id : q.at("solids").items) builder.Add(target, solids.FindKey(int(id.integer())));
  const char* names[] = {"faces", "edges"};
  for (int k = 0; k < 2; k++) {
    auto covered = indexed(target, KINDS[k + 1]);
    auto whole = indexed(shape, KINDS[k + 1]);
    for (const Json& id : q.at(names[k]).items) {
      const TopoDS_Shape& raw = whole.FindKey(int(id.integer()));
      if (!covered.Contains(raw)) builder.Add(target, raw);
    }
  }
  return Json::object().set("shape", keep(target));
}
static Register r3("insp_compound", insp_compound);

static const char* SURFACES[] = {"plane", "cylinder", "cone", "sphere", "torus", "bezier", "bspline", "revolution", "extrusion", "offset", "other"};
static const char* CURVES[] = {"line", "circle", "ellipse", "hyperbola", "parabola", "bezier", "bspline", "offset", "other"};

static Json axis_of(const gp_Pnt& origin, const gp_Dir& direction) {
  return Json::object().set("origin", point(origin)).set("direction", point(direction));
}

// {shape, kind: face|edge} -> {type, axis?, orientation?, radius?}
static Json insp_analytic(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  Json out = Json::object();
  if (q.at("kind").string() == "face") {
    BRepAdaptor_Surface adaptor(TopoDS::Face(shape));
    int type = adaptor.GetType();
    out.set("type", SURFACES[type >= 0 && type < 11 ? type : 10]);
    if (type == GeomAbs_Plane) {
      gp_Dir normal = adaptor.Plane().Axis().Direction();
      if (shape.Orientation() == TopAbs_REVERSED) normal.Reverse();
      out.set("orientation", point(normal));
    }
    gp_Ax1 axis;
    bool has = true;
    if (type == GeomAbs_Cylinder) { axis = adaptor.Cylinder().Axis(); out.set("radius", adaptor.Cylinder().Radius()); }
    else if (type == GeomAbs_Cone) axis = adaptor.Cone().Axis();
    else if (type == GeomAbs_Torus) axis = adaptor.Torus().Axis();
    else has = false;
    if (type == GeomAbs_Sphere) out.set("radius", adaptor.Sphere().Radius());
    if (has) out.set("axis", axis_of(axis.Location(), axis.Direction())).set("orientation", point(axis.Direction()));
  } else {
    TopoDS_Edge edge = TopoDS::Edge(shape);
    if (BRep_Tool::Degenerated(edge)) return out.set("type", "degenerate");
    BRepAdaptor_Curve adaptor(edge);
    int type = adaptor.GetType();
    out.set("type", CURVES[type >= 0 && type < 9 ? type : 8]);
    gp_Ax1 axis;
    bool has = true;
    if (type == GeomAbs_Line) axis = gp_Ax1(adaptor.Line().Location(), adaptor.Line().Direction());
    else if (type == GeomAbs_Circle) { axis = adaptor.Circle().Axis(); out.set("radius", adaptor.Circle().Radius()); }
    else if (type == GeomAbs_Ellipse) axis = adaptor.Ellipse().Axis();
    else has = false;
    if (has) out.set("axis", axis_of(axis.Location(), axis.Direction())).set("orientation", point(axis.Direction()));
  }
  return out;
}
static Register r4("insp_analytic", insp_analytic);

static gp_Pnt at_point(const Json& v) { return gp_Pnt(v.items[0].number(), v.items[1].number(), v.items[2].number()); }
static gp_Dir at_direction(const Json& v) { return gp_Dir(v.items[0].number(), v.items[1].number(), v.items[2].number()); }

// {shape, origin, normal, coplanar, tolerance} -> {matches} or {failure}
static Json insp_plane(const Json& q) {
  gp_Ax3 frame(at_point(q.at("origin")), at_direction(q.at("normal")));
  gp_Trsf transform;
  transform.SetTransformation(frame);
  TopoDS_Shape projected = BRepBuilderAPI_Transform(kept(q), transform, true).Shape();
  Bnd_Box box;
  BRepBndLib::AddOptimal(projected, box, false, false);
  double lx, ly, lz, hx, hy, hz;
  box.Get(lx, ly, lz, hx, hy, hz);
  double tolerance = q.at("tolerance").number();
  if (q.truth("coplanar", false))
    return Json::object().set("matches", std::max(std::fabs(lz), std::fabs(hz)) <= tolerance);
  double extent = 1;
  for (double v : {lx, hx, ly, hy}) extent = std::max(extent, std::fabs(v));
  extent = extent + tolerance + 1;
  TopoDS_Shape plane = BRepBuilderAPI_MakeFace(gp_Pln(frame), -extent, extent, -extent, extent).Face();
  BRepExtrema_DistShapeShape operation(kept(q), plane);
  if (!operation.IsDone()) return Json::object().set("failure", "Plane intersection evaluation did not complete.");
  return Json::object().set("matches", operation.Value() <= tolerance);
}
static Register r5("insp_plane", insp_plane);

// {a, b} -> {value} or {failure}
static Json insp_distance(const Json& q) {
  BRepExtrema_DistShapeShape operation(kept(q, "a"), kept(q, "b"));
  if (!operation.IsDone()) return Json::object().set("failure", "Minimum-distance evaluation did not complete.");
  return Json::object().set("value", operation.Value());
}
static Register r6("insp_distance", insp_distance);

// {a, b, dimension: 1|2|3} -> {shared}: whether they have a vertex, edge or face in common.
static Json insp_shares(const Json& q) {
  int dimension = int(q.at("dimension").integer());
  TopAbs_ShapeEnum kind = dimension == 1 ? TopAbs_VERTEX : dimension == 2 ? TopAbs_EDGE : TopAbs_FACE;
  auto left = indexed(kept(q, "a"), kind), right = indexed(kept(q, "b"), kind);
  bool shared = false;
  for (int i = 1; !shared && i <= left.Extent(); i++) shared = right.Contains(left.FindKey(i));
  return Json::object().set("shared", shared);
}
static Register r7("insp_shares", insp_shares);

// {shape} -> the counts of `_topology_report`
static Json insp_topology(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  Quiet quiet;
  int solids = 0, forward = 0, reversed = 0, free_edges = 0;
  for (TopExp_Explorer e(shape, TopAbs_SOLID); e.More(); e.Next()) solids++;
  Json shells = Json::list();
  for (TopExp_Explorer e(shape, TopAbs_SHELL); e.More(); e.Next()) {
    TopoDS_Shell shell = TopoDS::Shell(e.Current());
    ShapeAnalysis_Shell analysis;
    analysis.LoadShells(shell);
    analysis.CheckOrientedShells(shell, true);
    bool open = analysis.HasFreeEdges();
    int faces = 0;
    for (TopExp_Explorer f(shell, TopAbs_FACE); f.More(); f.Next()) faces++;
    shells.add(Json::object().set("closed", !open).set("face_count", faces));
  }
  for (TopExp_Explorer e(shape, TopAbs_FACE); e.More(); e.Next()) {
    if (e.Current().Orientation() == TopAbs_FORWARD) forward++;
    else if (e.Current().Orientation() == TopAbs_REVERSED) reversed++;
  }
  auto edges = indexed(shape, TopAbs_EDGE);
  TopTools_IndexedDataMapOfShapeListOfShape owners;
  TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, owners);
  for (int i = 1; i <= edges.Extent(); i++) {
    const TopoDS_Shape& edge = edges.FindKey(i);
    if (!owners.Contains(edge) || owners.FindFromKey(edge).Extent() < 2) free_edges++;
  }
  return Json::object().set("solids", solids).set("shells", shells).set("faces", indexed(shape, TopAbs_FACE).Extent())
      .set("forward", forward).set("reversed", reversed).set("edges", edges.Extent()).set("free_edges", free_edges)
      .set("vertices", indexed(shape, TopAbs_VERTEX).Extent());
}
static Register r8("insp_topology", insp_topology);
