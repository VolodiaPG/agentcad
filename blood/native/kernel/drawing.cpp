// What a technical drawing shows of a shape: its edges in a flat view, and the planes and cylinders to dimension.
#include "geom_util.hpp"
#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepBndLib.hxx>
#include <BRepClass3d_SolidClassifier.hxx>
#include <BRepGProp.hxx>
#include <BRepLib.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepTools.hxx>
#include <BRep_Tool.hxx>
#include <Bnd_Box.hxx>
#include <GCPnts_TangentialDeflection.hxx>
#include <GProp_GProps.hxx>
#include <HLRAlgo_Projector.hxx>
#include <HLRBRep_Algo.hxx>
#include <HLRBRep_HLRToShape.hxx>
#include <HLRBRep_PolyAlgo.hxx>
#include <HLRBRep_PolyHLRToShape.hxx>
#include <IntCurvesFace_ShapeIntersector.hxx>
#include <Standard_Failure.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <cmath>
#include <memory>
#include <utility>

static gp_Dir direction(const Json& v) { return gp_Dir(v.items.at(0).number(), v.items.at(1).number(), v.items.at(2).number()); }

// The edges of `flat` as numbers: 4 for a line (its ends), 5 for an arc (center, radius, start and end angle, counterclockwise),
// and a list of coordinates for any other curve.
struct Strokes {
  Json lines = Json::list(), arcs = Json::list(), curves = Json::list();
  double deflection;
  explicit Strokes(double deflection) : deflection(deflection) {}

  void add(const TopoDS_Shape& flat) {
    if (flat.IsNull()) return;
    BRepLib::BuildCurves3d(flat);
    for (TopExp_Explorer e(flat, TopAbs_EDGE); e.More(); e.Next()) {
      try { add(TopoDS::Edge(e.Current())); } catch (const Standard_Failure&) {}  // an edge that the projection left without a curve
    }
  }
  Json answer() const { return Json::object().set("lines", lines).set("arcs", arcs).set("curves", curves); }

 private:
  void add(const TopoDS_Edge& edge) {
    BRepAdaptor_Curve curve(edge);
    const double first = curve.FirstParameter(), last = curve.LastParameter();
    const gp_Pnt a = curve.Value(first), b = curve.Value(last);
    if (curve.GetType() == GeomAbs_Line) {
      lines.add(a.X()).add(a.Y()).add(b.X()).add(b.Y());
      return;
    }
    if (curve.GetType() == GeomAbs_Circle && std::abs(curve.Circle().Axis().Direction().Z()) > 1 - 1e-9) {
      const gp_Circ circle = curve.Circle();
      const gp_Pnt c = circle.Location();
      const bool turned = circle.Axis().Direction().Z() < 0;
      const gp_Pnt start = turned ? b : a;
      const double angle = std::atan2(start.Y() - c.Y(), start.X() - c.X());
      arcs.add(c.X()).add(c.Y()).add(circle.Radius()).add(angle).add(angle + (last - first));
      return;
    }
    Json points = Json::list();
    GCPnts_TangentialDeflection walk(curve, first, last, 0.2, deflection);
    for (int i = 1; i <= walk.NbPoints(); i++) { gp_Pnt p = walk.Value(i); points.add(p.X()).add(p.Y()); }
    curves.add(points);
  }
};

// Whether a shape has a whole ring, such as an O-ring. Where the seam of its surface lies on its outline, the exact way
// calls that part of the outline hidden.
static bool has_ring(const TopoDS_Shape& shape) {
  auto faces = indexed(shape, TopAbs_FACE);
  for (int i = 1; i <= faces.Extent(); i++) {
    BRepAdaptor_Surface surface(TopoDS::Face(faces.FindKey(i)));
    if (surface.GetType() == GeomAbs_Torus && surface.IsUClosed() && surface.IsVClosed()) return true;
  }
  return false;
}

// Whether so many edges are free-form curves that the exact way would take minutes. It compares each edge with the others,
// and that is slow for these curves: a printed shell with 285 of them took 3 minutes, and a plate with 1367 edges and 3 of
// them took a second.
static bool is_free_form(const TopoDS_Shape& shape) {
  auto edges = indexed(shape, TopAbs_EDGE);
  int count = 0;
  for (int i = 1; i <= edges.Extent(); i++) {
    const TopoDS_Edge& edge = TopoDS::Edge(edges.FindKey(i));
    if (BRep_Tool::Degenerated(edge)) continue;
    const auto type = BRepAdaptor_Curve(edge).GetType();
    if (type == GeomAbs_BSplineCurve || type == GeomAbs_BezierCurve || type == GeomAbs_OffsetCurve || type == GeomAbs_OtherCurve) count++;
  }
  return count > 100;
}

// {shape, toward: the direction from the shape to the eye, right: the direction that points right on paper, deflection, exact}
// -> {sharp, smooth, hidden}: the visible edges, those where two faces meet without a corner, and the hidden ones.
// `exact` false takes the edges from a mesh, which is much faster for a shape with many faces.
static Json view(const Json& q) {
  Quiet quiet;
  const TopoDS_Shape& shape = kept(q);
  const double deflection = q.at("deflection").number();
  const HLRAlgo_Projector projector(gp_Ax2(gp_Pnt(0, 0, 0), direction(q.at("toward")), direction(q.at("right"))));
  Strokes sharp(deflection), smooth(deflection), hidden(deflection);
  auto collect = [&](auto& edges) {
    sharp.add(edges.VCompound());
    sharp.add(edges.OutLineVCompound());
    smooth.add(edges.Rg1LineVCompound());
    hidden.add(edges.HCompound());
    hidden.add(edges.OutLineHCompound());
  };
  if (q.truth("exact", true) && !has_ring(shape) && !is_free_form(shape)) {
    Handle(HLRBRep_Algo) algorithm = new HLRBRep_Algo();
    algorithm->Add(shape, 0);
    algorithm->Projector(projector);
    algorithm->Update();
    algorithm->Hide();
    HLRBRep_HLRToShape edges(algorithm);
    collect(edges);
  } else {
    BRepMesh_IncrementalMesh mesher(shape, deflection * 4, false, 0.25, true);
    Handle(HLRBRep_PolyAlgo) algorithm = new HLRBRep_PolyAlgo();
    algorithm->Load(shape);
    algorithm->Projector(projector);
    algorithm->Update();
    HLRBRep_PolyHLRToShape edges;
    edges.Update(algorithm);
    collect(edges);
  }
  return Json::object().set("sharp", sharp.answer()).set("smooth", smooth.answer()).set("hidden", hidden.answer());
}
static Register r1("drawing_view", view);

// Where the axis of a cylinder leaves it at both ends, as places along the axis. A tilted hole ends in a slanted curve, and
// the axis goes through the middle of it. `v0` and `v1` are the outermost places of the face.
static std::pair<double, double> crossings(const TopoDS_Face& face, const gp_Cylinder& cylinder, double v0, double v1) {
  double low[2] = {v1, v0}, high[2] = {v1, v0};
  for (TopExp_Explorer e(face, TopAbs_EDGE); e.More(); e.Next()) {
    const TopoDS_Edge& edge = TopoDS::Edge(e.Current());
    BRepAdaptor_Curve curve(edge);
    if (BRep_Tool::Degenerated(edge) || curve.GetType() == GeomAbs_Line) continue;  // lines go along the cylinder
    const double first = curve.FirstParameter(), last = curve.LastParameter();
    double from = v1, to = v0;
    for (int i = 0; i <= 64; i++) {
      const double v = gp_Vec(cylinder.Location(), curve.Value(first + (last - first) * i / 64)).Dot(cylinder.Axis().Direction());
      from = std::min(from, v), to = std::max(to, v);
    }
    double* end = from + to < v0 + v1 ? low : high;
    end[0] = std::min(end[0], from), end[1] = std::max(end[1], to);
  }
  return {low[0] <= low[1] ? (low[0] + low[1]) / 2 : v0, high[0] <= high[1] ? (high[0] + high[1]) / 2 : v1};
}

// {shape} -> {planes: [{normal, at, area}], cylinders: [{direction, location, radius, from, to, start, stop, angle, middle, hollow}],
//             others}
// `at` is a point of the plane. `from` and `to` are places along the axis from `location`, `angle` is how far the face goes
// around it, and `middle` is a point in the middle of the face. The axis leaves the cylinder at `start` and `stop`.
// A hollow cylinder has its material outside, as a hole does. `others` is the number of the remaining faces.
static Json features(const Json& q) {
  Json planes = Json::list(), cylinders = Json::list();
  int others = 0;
  auto faces = indexed(kept(q), TopAbs_FACE);
  for (int i = 1; i <= faces.Extent(); i++) {
    const TopoDS_Face face = TopoDS::Face(faces.FindKey(i));
    try {
      BRepAdaptor_Surface surface(face);
      if (surface.GetType() == GeomAbs_Plane) {
        GProp_GProps area;
        BRepGProp::SurfaceProperties(face, area);
        planes.add(Json::object().set("normal", point(surface.Plane().Axis().Direction())).set("at", point(surface.Plane().Location())).set("area", area.Mass()));
      } else if (surface.GetType() == GeomAbs_Cylinder) {
        const gp_Cylinder cylinder = surface.Cylinder();
        double u0, u1, v0, v1;
        BRepTools::UVBounds(face, u0, u1, v0, v1);
        // The normal of a right-handed cylinder points away from its axis. A reversed face turns it around.
        const bool hollow = (face.Orientation() == TopAbs_REVERSED) == cylinder.Direct();
        const auto ends = crossings(face, cylinder, v0, v1);
        cylinders.add(Json::object().set("direction", point(cylinder.Axis().Direction())).set("location", point(cylinder.Location()))
            .set("radius", cylinder.Radius()).set("from", v0).set("to", v1).set("start", ends.first).set("stop", ends.second)
            .set("angle", u1 - u0).set("middle", point(surface.Value((u0 + u1) / 2, (v0 + v1) / 2)))
            .set("hollow", hollow));
      } else {
        others++;
      }
    } catch (const Standard_Failure&) { others++; }
  }
  return Json::object().set("planes", planes).set("cylinders", cylinders).set("others", others);
}
static Register r2("drawing_features", features);

// Tells whether points are in a solid. A ray from a point in the material leaves the solid once more than it enters it, so it
// meets an odd number of faces. OpenCascade's own test is sure in every case, but it compares its ray with each edge, and
// that takes half a second per point if many edges are free-form curves. So it only decides where two rays don't agree, or
// where one of them meets the border of a face.
class Material {
 public:
  explicit Material(const TopoDS_Shape& solid) : solid(solid) { rays.Load(solid, 1e-7); }

  bool holds(const gp_Pnt& at) {
    static const gp_Dir ways[2] = {gp_Dir(0.5377, 0.3119, 0.7833), gp_Dir(-0.4211, 0.8147, -0.3989)};
    const int first = crossed(at, ways[0]), second = crossed(at, ways[1]);
    if (first >= 0 && second >= 0 && first % 2 == second % 2) return first % 2 == 1;
    if (!sure) sure = std::make_unique<BRepClass3d_SolidClassifier>(solid);
    sure->Perform(at, 1e-6);
    return sure->State() == TopAbs_IN;
  }

 private:
  TopoDS_Shape solid;
  IntCurvesFace_ShapeIntersector rays;
  std::unique_ptr<BRepClass3d_SolidClassifier> sure;

  // The number of faces that a ray meets, or -1 if that isn't certain.
  int crossed(const gp_Pnt& at, const gp_Dir& way) {
    rays.Perform(gp_Lin(at, way), 0, 1e6);
    if (!rays.IsDone()) return -1;
    for (int i = 1; i <= rays.NbPnt(); i++)
      if (rays.State(i) != TopAbs_IN || rays.WParameter(i) < 1e-6) return -1;
    return rays.NbPnt();
  }
};

// {shape, points: [[x, y, z]]} -> {inside: [whether each is in the material]}
static Json inside(const Json& q) {
  std::vector<std::unique_ptr<Material>> solids;
  for (TopExp_Explorer e(kept(q), TopAbs_SOLID); e.More(); e.Next()) solids.push_back(std::make_unique<Material>(e.Current()));
  Json answers = Json::list();
  for (const Json& p : q.at("points").items) {
    const gp_Pnt at(p.items.at(0).number(), p.items.at(1).number(), p.items.at(2).number());
    bool in = false;
    for (auto& solid : solids) in = in || solid->holds(at);
    answers.add(in);
  }
  return Json::object().set("inside", answers);
}
static Register r3("drawing_inside", inside);
