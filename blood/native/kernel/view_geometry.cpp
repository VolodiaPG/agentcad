// What section.py, part_rendering.py, geometry_images.py and step_io.py `load_cad_shape` ask OpenCascade.
#include "view_image.hpp"
#include <BRepAlgoAPI_Common.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepBndLib.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakeVertex.hxx>
#include <BRepClass3d.hxx>
#include <BRepClass3d_SolidClassifier.hxx>
#include <BRepExtrema_DistShapeShape.hxx>
#include <BRepGProp.hxx>
#include <BRepPrimAPI_MakeBox.hxx>
#include <BRepTools.hxx>
#include <BRep_Builder.hxx>
#include <Bnd_Box.hxx>
#include <GProp_GProps.hxx>
#include <IntCurvesFace_ShapeIntersector.hxx>
#include <STEPControl_Reader.hxx>
#include <ShapeAnalysis_Shell.hxx>
#include <Standard_Failure.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <algorithm>
#include <TopoDS_Iterator.hxx>
#include <cstdio>
#include <gp_Lin.hxx>
#include <gp_Pln.hxx>
#include <set>
#include <unistd.h>

static gp_Pnt point(const Json& p) { return gp_Pnt(p.items.at(0).number(), p.items.at(1).number(), p.items.at(2).number()); }
static gp_Dir direction(const Json& p) { return gp_Dir(p.items.at(0).number(), p.items.at(1).number(), p.items.at(2).number()); }
static Json shape_answer(const TopoDS_Shape& shape) { return Json::object().set("shape", keep(shape)); }

// Sends OpenCascade's own printing to standard error, so that standard output stays JSON.
struct Silence {
  int saved;
  Silence() { fflush(stdout); saved = dup(1); dup2(2, 1); }
  ~Silence() { fflush(stdout); dup2(saved, 1); close(saved); }
};

// {path, format: "step" | "brep", name} -> {shape} or {message}: step_io.py's loaders, with their messages.
static Json load(const Json& q) {
  const std::string &path = q.at("path").string(), &name = q.at("name").string();
  auto failed = [](std::string message) { return Json::object().set("message", std::move(message)); };
  Timing t("load file");
  TopoDS_Shape shape;
  Silence quiet;
  if (q.at("format").string() == "brep") {
    try {
      BRep_Builder builder;
      if (!BRepTools::Read(shape, path.c_str(), builder))
        return failed("BRepTools.Read returned false for " + name + ". The file may be incomplete or corrupted.");
    } catch (const Standard_Failure& e) {
      return failed("Could not parse BREP file " + name + ": " + e.what() + ".");
    }
  } else {
    try {
      STEPControl_Reader reader;
      IFSelect_ReturnStatus status = reader.ReadFile(path.c_str());
      if (status != IFSelect_RetDone) {
        const char* kinds[] = {"IFSelect_RetVoid", "IFSelect_RetDone", "IFSelect_RetError", "IFSelect_RetFail", "IFSelect_RetStop"};
        return failed("Could not parse STEP file " + name + ": STEP reader returned status IFSelect_ReturnStatus." + kinds[status]
                      + ". The file may be incomplete or corrupted.");
      }
      reader.TransferRoots();
      if (!reader.NbShapes())
        return failed(name + " parsed but contains no geometric shapes. The file may be empty or contain only metadata. "
                      "Try re-exporting with 'include solids' enabled in your CAD tool.");
      shape = reader.OneShape();
    } catch (const Standard_Failure& e) {
      return failed("Could not parse STEP file " + name + ": " + e.what() + ". The file may be incomplete or corrupted.");
    }
  }
  if (shape.IsNull()) return failed(name + " parsed but produced a null shape. The file may be truncated or corrupted.");
  if (!TopExp_Explorer(shape, TopAbs_SOLID).More() && !TopExp_Explorer(shape, TopAbs_SHELL).More() && !TopExp_Explorer(shape, TopAbs_FACE).More())
    return failed(name + " parsed but contains no solids, shells, or faces. Common causes: assembly references missing their children, "
                  "or surfaces-only export from a CAD tool that stripped the solid bodies. Try re-exporting with 'include solids' enabled.");
  return shape_answer(shape);
}

// {low, high} -> {shape}
static Json box(const Json& q) { return shape_answer(BRepPrimAPI_MakeBox(point(q.at("low")), point(q.at("high"))).Shape()); }

// {origin, normal, half} -> {shape}: a square face on the plane.
static Json plane(const Json& q) {
  double half = q.at("half").number();
  gp_Pln pln(gp_Ax3(point(q.at("origin")), direction(q.at("normal"))));
  return shape_answer(BRepBuilderAPI_MakeFace(pln, -half, half, -half, half).Face());
}

// {kind: "cut" | "common", a, b} -> {shape}, or {} when it fails also with a fuzzy value.
static Json boolean(const Json& q) {
  const TopoDS_Shape &a = kept(q, "a"), &b = kept(q, "b");
  auto run = [&](auto make) -> Json {
    for (double fuzzy : {0.0, 1e-4}) {
      auto op = make();
      if (fuzzy != 0.0) op.SetFuzzyValue(fuzzy);
      op.Build();
      if (op.IsDone()) return shape_answer(op.Shape());
    }
    return Json::object();
  };
  if (q.at("kind").string() == "cut") return run([&] { return BRepAlgoAPI_Cut(a, b); });
  return run([&] { return BRepAlgoAPI_Common(a, b); });
}

static int explored(const TopoDS_Shape& shape, TopAbs_ShapeEnum kind) {
  int count = 0;
  for (TopExp_Explorer e(shape, kind); e.More(); e.Next()) count++;
  return count;
}
// {shape} -> {faces, wires}, each counted as often as the explorer meets it.
static Json counts(const Json& q) {
  return Json::object().set("faces", explored(kept(q), TopAbs_FACE)).set("wires", explored(kept(q), TopAbs_WIRE));
}

// {shape} -> {solids: [shape]}
static Json solids(const Json& q) {
  Json all = Json::list();
  for (TopExp_Explorer e(kept(q), TopAbs_SOLID); e.More(); e.Next()) all.add(keep(e.Current()));
  return Json::object().set("solids", all);
}

// {shape: a solid} -> {outer: whether OuterShell found one, shells: [{shape, outer}]}
static Json shells(const Json& q) {
  const TopoDS_Shape& solid = kept(q);
  TopoDS_Shell outer;
  try { outer = BRepClass3d::OuterShell(TopoDS::Solid(solid)); } catch (const Standard_Failure&) {}
  Json all = Json::list();
  for (TopExp_Explorer e(solid, TopAbs_SHELL); e.More(); e.Next())
    all.add(Json::object().set("shape", keep(e.Current())).set("outer", !outer.IsNull() && e.Current().IsSame(outer)));
  return Json::object().set("outer", !outer.IsNull()).set("shells", all);
}

// {shape: a shell} -> {closed}
static Json closed(const Json& q) {
  ShapeAnalysis_Shell analysis;
  analysis.LoadShells(kept(q));
  analysis.CheckOrientedShells(kept(q), true);
  return Json::object().set("closed", !analysis.HasFreeEdges());
}

// {solids, point} -> {inside}
static Json classify(const Json& q) {
  const gp_Pnt at = point(q.at("point"));
  for (const Json& id : q.at("solids").items) {
    Json one = Json::object().set("shape", id.integer());
    if (BRepClass3d_SolidClassifier(kept(one), at, 1e-6).State() == TopAbs_IN) return Json::object().set("inside", true);
  }
  return Json::object().set("inside", false);
}

// {shape, origin, direction, from, to} -> {at: the ray's parameters where it meets a face}
static Json ray(const Json& q) {
  IntCurvesFace_ShapeIntersector intersector;
  intersector.Load(kept(q), 1e-6);
  intersector.Perform(gp_Lin(point(q.at("origin")), direction(q.at("direction"))), q.at("from").number(), q.at("to").number());
  Json at = Json::list();
  if (intersector.IsDone()) for (int i = 1; i <= intersector.NbPnt(); i++) at.add(double(intersector.WParameter(i)));
  return Json::object().set("at", at);
}

// {shape, point} -> {point}: the point of the shape that is nearest to the given one.
static Json nearest(const Json& q) {
  TopoDS_Shape vertex = BRepBuilderAPI_MakeVertex(point(q.at("point"))).Vertex();
  BRepExtrema_DistShapeShape distance(vertex, kept(q));
  if (!distance.IsDone() || distance.NbSolution() < 1) return Json::object();
  gp_Pnt p = distance.PointOnShape2(1);
  return Json::object().set("point", Json::point(p.X(), p.Y(), p.Z()));
}

static std::vector<int> indices_of(const TopoDS_Shape& member, const ShapeSet& whole, TopAbs_ShapeEnum kind) {
  ShapeSet own;
  TopExp::MapShapes(member, kind, own);
  std::vector<int> out;
  for (int i = 1; i <= own.Extent(); i++) out.push_back(whole.FindIndex(own.FindKey(i)));
  return out;
}

// {shape} -> {faces, children, members: [{shape, faces: [index], metrics, child}]}: part_rendering.py's candidates, in its order.
// `children` counts the shapes directly in the file's compound, and `child` is the place of a member among them, from 0.
static Json members(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  ShapeSet faces;
  TopExp::MapShapes(shape, TopAbs_FACE, faces);
  Json all = Json::list();
  std::set<std::vector<int>> seen;
  std::vector<TopoDS_Shape> pending = {shape};
  std::vector<TopoDS_Shape> direct;
  if (shape.ShapeType() == TopAbs_COMPOUND)
    for (TopoDS_Iterator children(shape); children.More(); children.Next()) direct.push_back(children.Value());
  while (faces.Extent() && !pending.empty()) {
    TopoDS_Shape member = pending.back();
    pending.pop_back();
    std::vector<int> indices = indices_of(member, faces, TopAbs_FACE);
    const int count = int(indices.size());
    std::sort(indices.begin(), indices.end());
    indices.erase(std::unique(indices.begin(), indices.end()), indices.end());
    if (!indices.empty() && seen.insert(indices).second) {
      Bnd_Box bounds;
      BRepBndLib::AddOptimal(member, bounds);
      double low[3], high[3];
      bounds.Get(low[0], low[1], low[2], high[0], high[1], high[2]);
      GProp_GProps volume, area;
      BRepGProp::VolumeProperties(member, volume);
      BRepGProp::SurfaceProperties(member, area);
      gp_Pnt c = volume.CentreOfMass();
      ShapeSet edges;
      TopExp::MapShapes(member, TopAbs_EDGE, edges);
      Json metrics = Json::object().set("low", Json::point(low[0], low[1], low[2])).set("high", Json::point(high[0], high[1], high[2]))
          .set("volume", volume.Mass()).set("surface_area", area.Mass()).set("center", Json::point(c.X(), c.Y(), c.Z()))
          .set("face_count", count).set("edge_count", edges.Extent());
      Json list = Json::list();
      for (int i : indices) list.add(i);
      Json row = Json::object().set("shape", keep(member)).set("faces", list).set("metrics", metrics);
      auto place = std::find_if(direct.begin(), direct.end(), [&](const TopoDS_Shape& one) { return one.IsSame(member); });
      if (place != direct.end()) row.set("child", int(place - direct.begin()));
      all.add(row);
    }
    if (member.ShapeType() == TopAbs_COMPOUND || member.ShapeType() == TopAbs_COMPSOLID)
      for (TopoDS_Iterator children(member); children.More(); children.Next()) pending.push_back(children.Value());
  }
  return Json::object().set("faces", faces.Extent()).set("children", int(direct.size())).set("members", all);
}

// {shape, parts: [shape]} -> {covered}: whether the parts hold every face, edge and vertex of the shape.
static Json covers(const Json& q) {
  for (TopAbs_ShapeEnum kind : {TopAbs_FACE, TopAbs_EDGE, TopAbs_VERTEX}) {
    ShapeSet whole;
    TopExp::MapShapes(kept(q), kind, whole);
    std::set<int> covered;
    for (const Json& id : q.at("parts").items) {
      Json one = Json::object().set("shape", id.integer());
      for (int i : indices_of(kept(one), whole, kind)) covered.insert(i);
    }
    if (int(covered.size()) != whole.Extent() || covered.count(0)) return Json::object().set("covered", false);
  }
  return Json::object().set("covered", true);
}

static Register r1("view_load", load), r2("view_box", box), r3("view_plane", plane), r4("view_boolean", boolean), r5("view_counts", counts),
    r6("view_solids", solids), r7("view_shells", shells), r8("view_closed", closed), r9("view_classify", classify), r10("view_ray", ray),
    r11("view_nearest", nearest), r12("view_members", members), r13("view_covers", covers);

// {shape} -> {}: BRepTools::Clean, which topo_ids._bbox does before it measures.
static Json clean(const Json& q) { BRepTools::Clean(kept(q)); return Json::object(); }
static Register r14("view_clean", clean);
