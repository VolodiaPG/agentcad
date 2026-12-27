// Metrics, indexed topology and cylinders (metrics.py, topo_ids.py, feature_checks.py, helpers.py).
#include "geom_util.hpp"
#include <BOPAlgo_CellsBuilder.hxx>
#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepAlgoAPI_Common.hxx>
#include <BRepBndLib.hxx>
#include <BRepBuilderAPI_Copy.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepGProp.hxx>
#include <BRepPrimAPI_MakeBox.hxx>
#include <BRepTools.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <Bnd_Box.hxx>
#include <GProp_GProps.hxx>
#include <GeomLProp_SLProps.hxx>
#include <Standard_Failure.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Compound.hxx>
#include <TopoDS_Iterator.hxx>
#include <sstream>

// The tight box of the exact geometry; a cached triangulation is dropped first.
static Json tight_box(const TopoDS_Shape& shape) {
  BRepTools::Clean(shape);
  Bnd_Box box;
  BRepBndLib::AddOptimal(shape, box);
  double v[6];
  box.Get(v[0], v[1], v[2], v[3], v[4], v[5]);
  Json out = Json::list();
  for (double x : v) out.add(x);
  return out;
}
static double volume_of(const TopoDS_Shape& shape) {
  GProp_GProps props;
  BRepGProp::VolumeProperties(shape, props);
  return props.Mass();
}

static Json geom_tight_box(const Json& q) { return Json::object().set("box", tight_box(kept(q))); }
static Register r1("geom_tight_box", geom_tight_box);

static Json geom_volume(const Json& q) {
  GProp_GProps props;
  BRepGProp::VolumeProperties(kept(q), props);
  return Json::object().set("volume", props.Mass()).set("center", point(props.CentreOfMass()));
}
static Register r2("geom_volume", geom_volume);

static Json geom_area(const Json& q) {
  GProp_GProps props;
  BRepGProp::SurfaceProperties(kept(q), props);
  return Json::object().set("area", props.Mass());
}
static Register r3("geom_area", geom_area);

static Json geom_counts(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  return Json::object().set("solids", indexed(shape, TopAbs_SOLID).Extent()).set("faces", indexed(shape, TopAbs_FACE).Extent())
      .set("edges", indexed(shape, TopAbs_EDGE).Extent());
}
static Register r4("geom_counts", geom_counts);

static Json geom_face_count(const Json& q) { return Json::object().set("faces", indexed(kept(q), TopAbs_FACE).Extent()); }
static Register r5("geom_face_count", geom_face_count);

static TopoDS_Shape independent_copy(const TopoDS_Shape& shape) {
  BRepBuilderAPI_Copy copier(shape, true, false);
  if (!copier.IsDone()) throw std::runtime_error("copy_shape could not create an independent geometry copy");
  TopoDS_Shape copied = copier.Shape();
  if (copied.IsNull()) throw std::runtime_error("copy_shape did not produce independent geometry");
  if (shape.IsPartner(copied)) {
    if (shape.ShapeType() == TopAbs_COMPOUND && !TopoDS_Iterator(shape).More()) {
      TopoDS_Compound empty;
      BRep_Builder().MakeCompound(empty);
      return empty;
    }
    throw std::runtime_error("copy_shape did not produce independent geometry");
  }
  return copied;
}

// {shape, tolerance} -> {shape} (the space the solids occupy) or {failure, detail: [kernel messages]}
static Json geom_occupied(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  std::vector<TopoDS_Shape> solids;
  for (TopExp_Explorer e(shape, TopAbs_SOLID); e.More(); e.Next()) solids.push_back(e.Current());
  if (solids.size() <= 1) return Json::object().set("shape", q.at("shape").integer()).set("members", int(solids.size()));
  auto failure = [](const char* what, const std::string& detail) { return Json::object().set("failure", what).set("detail", detail); };
  BOPAlgo_CellsBuilder partition;
  partition.SetNonDestructive(true);
  partition.SetFuzzyValue(q.at("tolerance").number());
  for (auto& solid : solids) partition.AddArgument(independent_copy(solid));
  try { partition.Perform(); }
  catch (const Standard_Failure& e) { return failure("kernel", e.GetMessageString()); }
  auto errors = [&] { std::ostringstream out; partition.DumpErrors(out); return out.str(); };
  if (partition.HasErrors()) return failure("validation", errors());
  partition.RemoveAllFromResult();
  partition.AddAllToResult();
  if (partition.HasErrors()) return failure("extraction", errors());
  TopoDS_Shape result = partition.Shape();
  if (result.IsNull() || !BRepCheck_Analyzer(result).IsValid()) return failure("invalid", "");
  return Json::object().set("shape", keep(independent_copy(result))).set("members", int(solids.size()));
}
static Register r6("geom_occupied", geom_occupied);

static Json geom_solid_count(const Json& q) {
  int n = 0;
  for (TopExp_Explorer e(kept(q), TopAbs_SOLID); e.More(); e.Next()) n++;
  return Json::object().set("solids", n);
}
static Register r7("geom_solid_count", geom_solid_count);

// {shape, limit?} -> {rows: [{volume, box}]}
static Json geom_solids(const Json& q) {
  auto map = indexed(kept(q), TopAbs_SOLID);
  Json rows = Json::list();
  for (int i = 1, n = limited(q, map.Extent()); i <= n; i++) {
    TopoDS_Solid solid = TopoDS::Solid(map.FindKey(i));
    double volume = volume_of(solid);
    rows.add(Json::object().set("volume", volume).set("box", tight_box(solid)));
  }
  return Json::object().set("rows", rows);
}
static Register r8("geom_solids", geom_solids);

// The normal at the middle of the face's UV range, or null where the surface has none.
static Json face_normal(const TopoDS_Face& face, bool placed) {
  try {
    double umin, umax, vmin, vmax;
    BRepTools::UVBounds(face, umin, umax, vmin, vmax);
    double u = (umin + umax) / 2, v = (vmin + vmax) / 2;
    BRepAdaptor_Surface adaptor(face);
    GeomLProp_SLProps props(adaptor.Surface().Surface(), u, v, 1, 1e-6);
    if (!props.IsNormalDefined()) return Json();
    gp_Dir n = props.Normal();
    if (placed) n.Transform(adaptor.Trsf());
    if (face.Orientation() == TopAbs_REVERSED) n.Reverse();
    return point(n);
  } catch (const Standard_Failure&) {
    return Json();
  }
}

// {shape, limit?, placed} -> {rows: [{area, centroid, normal, box}]}
static Json geom_faces(const Json& q) {
  auto map = indexed(kept(q), TopAbs_FACE);
  Json rows = Json::list();
  for (int i = 1, n = limited(q, map.Extent()); i <= n; i++) {
    TopoDS_Face face = TopoDS::Face(map.FindKey(i));
    GProp_GProps props;
    BRepGProp::SurfaceProperties(face, props);
    Json normal = face_normal(face, q.truth("placed", true));
    rows.add(Json::object().set("area", props.Mass()).set("centroid", point(props.CentreOfMass())).set("normal", normal).set("box", tight_box(face)));
  }
  return Json::object().set("rows", rows);
}
static Register r9("geom_faces", geom_faces);

static Json edge_geometry(const TopoDS_Edge& edge) {
  GProp_GProps props;
  BRepGProp::LinearProperties(edge, props);
  double length = props.Mass();
  BRepAdaptor_Curve curve(edge);
  gp_Pnt first = curve.Value(curve.FirstParameter());
  gp_Pnt last = curve.Value(curve.LastParameter());
  return Json::object().set("length", length).set("first", point(first)).set("last", point(last));
}

static Json geom_edges(const Json& q) {
  auto map = indexed(kept(q), TopAbs_EDGE);
  Json rows = Json::list();
  for (int i = 1, n = limited(q, map.Extent()); i <= n; i++) rows.add(edge_geometry(TopoDS::Edge(map.FindKey(i))));
  return Json::object().set("rows", rows);
}
static Register r10("geom_edges", geom_edges);

static Json geom_vertices(const Json& q) {
  auto map = indexed(kept(q), TopAbs_VERTEX);
  Json rows = Json::list();
  for (int i = 1, n = limited(q, map.Extent()); i <= n; i++) rows.add(point(BRep_Tool::Pnt(TopoDS::Vertex(map.FindKey(i)))));
  return Json::object().set("rows", rows);
}
static Register r11("geom_vertices", geom_vertices);

// {shape} -> what each face and edge is, in ID order. `type` is the GeomAbs number.
static Json geom_summary(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  Json faces = Json::list(), edges = Json::list();
  auto fmap = indexed(shape, TopAbs_FACE);
  for (int i = 1; i <= fmap.Extent(); i++) {
    TopoDS_Face face = TopoDS::Face(fmap.FindKey(i));
    BRepAdaptor_Surface adaptor;
    int kind = GeomAbs_OtherSurface;
    try { adaptor.Initialize(face); kind = adaptor.GetType(); } catch (const Standard_Failure&) {}
    GProp_GProps props;
    BRepGProp::SurfaceProperties(face, props);
    Json row = Json::object().set("type", kind).set("area", props.Mass());
    if (kind == GeomAbs_Plane) row.set("normal", face_normal(face, true));
    if (kind == GeomAbs_Cylinder) {
      try {
        gp_Cylinder cylinder = adaptor.Cylinder();
        row.set("direction", point(cylinder.Axis().Direction())).set("radius", cylinder.Radius());
      } catch (const Standard_Failure&) {}
    }
    faces.add(row);
  }
  auto emap = indexed(shape, TopAbs_EDGE);
  for (int i = 1; i <= emap.Extent(); i++) {
    TopoDS_Edge edge = TopoDS::Edge(emap.FindKey(i));
    BRepAdaptor_Curve adaptor;
    int kind = GeomAbs_OtherCurve;
    try { adaptor.Initialize(edge); kind = adaptor.GetType(); } catch (const Standard_Failure&) {}
    Json geometry = edge_geometry(edge);
    Json row = Json::object().set("type", kind).set("length", geometry.at("length"));
    try {
      if (kind == GeomAbs_Line) row.set("direction", point(adaptor.Line().Direction()));
      if (kind == GeomAbs_Circle) {
        gp_Circ circle = adaptor.Circle();
        row.set("direction", point(circle.Axis().Direction())).set("radius", circle.Radius());
      }
    } catch (const Standard_Failure&) {}
    edges.add(row);
  }
  return Json::object().set("faces", faces).set("edges", edges);
}
static Register r12("geom_summary", geom_summary);

static void add_cylinder(Json& rows, const TopoDS_Face& face, int index) {
  BRepAdaptor_Surface adaptor(face);
  if (adaptor.GetType() != GeomAbs_Cylinder) return;
  gp_Cylinder cylinder = adaptor.Cylinder();
  gp_Ax1 axis = cylinder.Axis();
  rows.add(Json::object().set("index", index).set("direction", point(axis.Direction())).set("location", point(axis.Location())).set("radius", cylinder.Radius()));
}

// {shape, skip_failures} -> {rows}. The measure command walks an explorer and skips faces that fail;
// the feature checks walk the indexed map and don't.
static Json geom_cylinders(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  Json rows = Json::list();
  if (q.truth("explorer", false)) {
    int index = 0;
    for (TopExp_Explorer e(shape, TopAbs_FACE); e.More(); e.Next()) {
      try { add_cylinder(rows, TopoDS::Face(e.Current()), ++index); } catch (const Standard_Failure&) {}
    }
  } else {
    auto map = indexed(shape, TopAbs_FACE);
    for (int i = 1; i <= map.Extent(); i++) add_cylinder(rows, TopoDS::Face(map.FindKey(i)), i);
  }
  return Json::object().set("rows", rows);
}
static Register r13("geom_cylinders", geom_cylinders);

static Json geom_solid_volumes(const Json& q) {
  auto map = indexed(kept(q), TopAbs_SOLID);
  Json volumes = Json::list();
  for (int i = 1; i <= map.Extent(); i++) volumes.add(volume_of(TopoDS::Solid(map.FindKey(i))));
  return Json::object().set("volumes", volumes);
}
static Register r14("geom_solid_volumes", geom_solid_volumes);

// {shape, low, high} -> {volume} of the material inside the box, or {failure}
static Json geom_box_volume(const Json& q) {
  const Json &low = q.at("low"), &high = q.at("high");
  try {
    TopoDS_Shape tool = BRepPrimAPI_MakeBox(gp_Pnt(low.items[0].number(), low.items[1].number(), low.items[2].number()),
                                           gp_Pnt(high.items[0].number(), high.items[1].number(), high.items[2].number())).Shape();
    BRepAlgoAPI_Common common(kept(q), tool);
    common.Build();
    if (!common.IsDone()) return Json::object().set("failure", "ValueError: OCCT did not complete the Boolean intersection");
    return Json::object().set("volume", volume_of(common.Shape()));
  } catch (const Standard_Failure& e) {
    std::string message = e.GetMessageString(), name = e.DynamicType()->Name();
    return Json::object().set("failure", message.empty() ? name : name + ": " + message);
  }
}
static Register r15("geom_box_volume", geom_box_volume);

// {shape, edge, segments} -> {points} along the edge
static Json geom_edge_points(const Json& q) {
  auto map = indexed(kept(q), TopAbs_EDGE);
  int id = int(q.at("edge").integer()), segments = int(q.at("segments").integer());
  BRepAdaptor_Curve curve(TopoDS::Edge(map.FindKey(id)));
  double start = curve.FirstParameter(), end = curve.LastParameter();
  Json points = Json::list();
  for (int i = 0; i <= segments; i++) points.add(point(curve.Value(start + (end - start) * i / segments)));
  return Json::object().set("points", points);
}
static Register r16("geom_edge_points", geom_edge_points);

// {shape, face} -> {edges}: the IDs of the face's edges
static Json geom_face_edges(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  auto faces = indexed(shape, TopAbs_FACE), edges = indexed(shape, TopAbs_EDGE);
  Json ids = Json::list();
  for (TopExp_Explorer e(faces.FindKey(int(q.at("face").integer())), TopAbs_EDGE); e.More(); e.Next()) ids.add(edges.FindIndex(e.Current()));
  return Json::object().set("edges", ids);
}
static Register r17("geom_face_edges", geom_face_edges);
