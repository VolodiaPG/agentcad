// Shapes that came from STEP files, in a form that loads much faster (src/step_cache).
//
// OpenCascade's binary format alone would change them: its reader normalizes each direction and rebuilds each axis and
// each transformation, which moves some numbers by a last digit. So a file here also has those numbers as they were, and
// they are put back after reading. `step_cache_write` reads its own result and refuses a shape that doesn't come back
// byte for byte, so a cached shape gives the same answers as its STEP file.
#include "geom_util.hpp"
#include <BRep_CurveOnClosedSurface.hxx>
#include <BRep_CurveOnSurface.hxx>
#include <BRep_TEdge.hxx>
#include <BRep_TFace.hxx>
#include <BRep_TVertex.hxx>
#include <BinTools.hxx>
#include <BinTools_ShapeSet.hxx>
#include <Geom2d_BSplineCurve.hxx>
#include <Geom2d_BezierCurve.hxx>
#include <Geom2d_Conic.hxx>
#include <Geom2d_Line.hxx>
#include <Geom2d_TrimmedCurve.hxx>
#include <Geom_BSplineCurve.hxx>
#include <Geom_BSplineSurface.hxx>
#include <Geom_BezierCurve.hxx>
#include <Geom_BezierSurface.hxx>
#include <Geom_Conic.hxx>
#include <Geom_ElementarySurface.hxx>
#include <Geom_Line.hxx>
#include <Geom_RectangularTrimmedSurface.hxx>
#include <Geom_SurfaceOfLinearExtrusion.hxx>
#include <Geom_SurfaceOfRevolution.hxx>
#include <Geom_TrimmedCurve.hxx>
#include <Standard_Failure.hxx>
#include <Standard_Version.hxx>
#include <TopLoc_Datum3D.hxx>
#include <cstddef>
#include <cstring>
#include <fstream>
#include <set>
#include <sstream>
#include <type_traits>
#ifdef __APPLE__
#include <CommonCrypto/CommonDigest.h>
#else
#include <openssl/sha.h>
#endif

// A file starts with this. Change the number when the layout or the loading of STEP files changes.
static const std::string HEAD = "agentcad shape 1, OpenCascade " OCC_VERSION_COMPLETE "\n";

namespace {
struct Unsupported : std::runtime_error { using std::runtime_error::runtime_error; };

// Visits the axes and directions of a shape's geometry in a fixed order, and either collects or replaces them.
struct Axes {
  bool replacing;
  std::string bytes;
  size_t at = 0;
  std::set<const void*> seen;

  // Whether `value` has a new content that must be set.
  template <class T> bool visit(T& value) {
    static_assert(std::is_trivially_copyable<T>::value && std::is_standard_layout<T>::value, "copied as bytes");
    if (!replacing) { bytes.append(reinterpret_cast<const char*>(&value), sizeof value); return false; }
    if (bytes.size() - at < sizeof value) throw Unsupported("the axes don't belong to this shape");
    memcpy(&value, bytes.data() + at, sizeof value);
    at += sizeof value;
    return true;
  }

  void curve(const Handle(Geom_Curve)& handle) {
    Geom_Curve* c = handle.get();
    if (!c || !seen.insert(c).second) return;
    if (auto* line = dynamic_cast<Geom_Line*>(c)) { gp_Ax1 a = line->Position(); if (visit(a)) line->SetPosition(a); }
    else if (auto* conic = dynamic_cast<Geom_Conic*>(c)) { gp_Ax2 a = conic->Position(); if (visit(a)) conic->SetPosition(a); }
    else if (auto* trimmed = dynamic_cast<Geom_TrimmedCurve*>(c)) curve(trimmed->BasisCurve());
    else if (!dynamic_cast<Geom_BSplineCurve*>(c) && !dynamic_cast<Geom_BezierCurve*>(c)) throw Unsupported(c->DynamicType()->Name());
  }
  void curve(const Handle(Geom2d_Curve)& handle) {
    Geom2d_Curve* c = handle.get();
    if (!c || !seen.insert(c).second) return;
    if (auto* line = dynamic_cast<Geom2d_Line*>(c)) { gp_Ax2d a = line->Position(); if (visit(a)) line->SetPosition(a); }
    else if (auto* conic = dynamic_cast<Geom2d_Conic*>(c)) { gp_Ax22d a = conic->Position(); if (visit(a)) conic->SetAxis(a); }
    else if (auto* trimmed = dynamic_cast<Geom2d_TrimmedCurve*>(c)) curve(trimmed->BasisCurve());
    else if (!dynamic_cast<Geom2d_BSplineCurve*>(c) && !dynamic_cast<Geom2d_BezierCurve*>(c)) throw Unsupported(c->DynamicType()->Name());
  }
  void surface(const Handle(Geom_Surface)& handle) {
    Geom_Surface* s = handle.get();
    if (!s || !seen.insert(s).second) return;
    if (auto* plain = dynamic_cast<Geom_ElementarySurface*>(s)) { gp_Ax3 a = plain->Position(); if (visit(a)) plain->SetPosition(a); }
    else if (auto* turned = dynamic_cast<Geom_SurfaceOfRevolution*>(s)) { gp_Dir d = turned->Direction(); if (visit(d)) turned->SetDirection(d); curve(turned->BasisCurve()); }
    else if (auto* pulled = dynamic_cast<Geom_SurfaceOfLinearExtrusion*>(s)) { gp_Dir d = pulled->Direction(); if (visit(d)) pulled->SetDirection(d); curve(pulled->BasisCurve()); }
    else if (auto* trimmed = dynamic_cast<Geom_RectangularTrimmedSurface*>(s)) surface(trimmed->BasisSurface());
    else if (!dynamic_cast<Geom_BSplineSurface*>(s) && !dynamic_cast<Geom_BezierSurface*>(s)) throw Unsupported(s->DynamicType()->Name());
  }
  // The points at the ends of a curve on a surface are computed when it is made, and the format leaves them out.
  void ends(BRep_CurveOnSurface& on) {
    gp_Pnt2d p[2];
    on.UVPoints(p[0], p[1]);
    if (visit(p)) on.SetUVPoints(p[0], p[1]);
    if (auto* closed = dynamic_cast<BRep_CurveOnClosedSurface*>(&on)) {
      closed->UVPoints2(p[0], p[1]);
      if (visit(p)) closed->SetUVPoints2(p[0], p[1]);
    }
  }
  void shape(const TopoDS_Shape& whole) {
    auto faces = indexed(whole, TopAbs_FACE), edges = indexed(whole, TopAbs_EDGE), vertices = indexed(whole, TopAbs_VERTEX);
    for (int i = 1; i <= faces.Extent(); i++) {
      auto* face = static_cast<BRep_TFace*>(faces.FindKey(i).TShape().get());
      if (face->NbTriangulations()) throw Unsupported("a mesh");
      surface(face->Surface());
    }
    for (int i = 1; i <= edges.Extent(); i++) {
      auto* edge = static_cast<BRep_TEdge*>(edges.FindKey(i).TShape().get());
      if (!seen.insert(edge).second) continue;
      for (NCollection_List<Handle(BRep_CurveRepresentation)>::Iterator it(edge->Curves()); it.More(); it.Next()) {
        const Handle(BRep_CurveRepresentation)& kind = it.Value();
        if (kind->IsCurve3D()) curve(kind->Curve3D());
        else if (kind->IsCurveOnSurface()) {
          surface(kind->Surface());
          curve(kind->PCurve());
          if (kind->IsCurveOnClosedSurface()) curve(kind->PCurve2());
          ends(dynamic_cast<BRep_CurveOnSurface&>(*kind));
        }
        else if (kind->IsRegularity()) { surface(kind->Surface()); surface(kind->Surface2()); }
        else throw Unsupported("a mesh on an edge");
      }
    }
    for (int i = 1; i <= vertices.Extent(); i++)
      if (!static_cast<BRep_TVertex*>(vertices.FindKey(i).TShape().get())->Points().IsEmpty()) throw Unsupported("a point on a curve");
  }
};

bool single(const TopLoc_Location& location) { return location.NextLocation().IsIdentity() && location.FirstPower() == 1; }

// The binary format, with the transformations put back before the shapes that use them are read.
struct ExactSet : BinTools_ShapeSet {
  std::vector<gp_Trsf> transformations;
  void ReadGeometry(Standard_IStream& in, const Message_ProgressRange& range) override {
    BinTools_LocationSet& all = ChangeLocations();
    std::vector<TopLoc_Location> exact;
    size_t next = 0;
    for (int i = 1; i <= all.NbLocations(); i++) {
      TopLoc_Location rest = all.Location(i), made;
      if (single(rest)) made = TopLoc_Location(transformations.at(next++));
      else for (; !rest.IsIdentity(); rest = rest.NextLocation())
        made = exact.at(all.Index(TopLoc_Location(rest.FirstDatum())) - 1).Powered(rest.FirstPower()) * made;
      exact.push_back(made);
    }
    all.Clear();
    for (const TopLoc_Location& location : exact) all.Add(location);
    BinTools_ShapeSet::ReadGeometry(in, range);
  }
};

// gp_Trsf has four unused bytes after its second member, which would make equal files differ.
std::string raw(const gp_Trsf& t) {
  static_assert(std::is_trivially_copyable<gp_Trsf>::value && sizeof(gp_Trsf) == 14 * 8 && sizeof(gp_TrsfForm) == 4, "copied as bytes");
  std::string bytes(reinterpret_cast<const char*>(&t), sizeof t);
  memset(&bytes[12], 0, 4);
  return bytes;
}

void put_size(std::string& out, uint64_t n) { out.append(reinterpret_cast<const char*>(&n), sizeof n); }
// The next `size` bytes, or the next number.
const char* take(const std::string& in, size_t& at, size_t size) {
  if (in.size() - at < size) throw Unsupported("the file is too short");
  at += size;
  return in.data() + at - size;
}
uint64_t take_size(const std::string& in, size_t& at) { uint64_t n; memcpy(&n, take(in, at, sizeof n), sizeof n); return n; }
}

static std::string packed(const TopoDS_Shape& shape) {
  ExactSet set;
  set.SetWithTriangles(false);
  set.SetFormatNb(BinTools_FormatVersion_CURRENT);
  set.Add(shape);
  Axes axes{false};
  axes.shape(shape);
  std::string places;
  for (int i = 1; i <= set.Locations().NbLocations(); i++)
    if (single(set.Locations().Location(i))) places += raw(set.Locations().Location(i).Transformation());
  std::ostringstream rest;
  set.Write(rest);
  set.Write(shape, rest);
  std::string out;
  put_size(out, places.size());
  out += places;
  put_size(out, axes.bytes.size());
  return out + axes.bytes + rest.str();
}

static TopoDS_Shape unpacked(const std::string& in) {
  size_t at = 0;
  ExactSet set;
  set.transformations.resize(take_size(in, at) / sizeof(gp_Trsf));
  for (gp_Trsf& t : set.transformations) memcpy(static_cast<void*>(&t), take(in, at, sizeof t), sizeof t);
  Axes axes{true};
  const size_t size = take_size(in, at);
  axes.bytes.assign(take(in, at, size), size);
  std::istringstream rest(in.substr(at));
  set.Read(rest);
  TopoDS_Shape shape;
  set.ReadSubs(shape, rest, set.NbShapes());
  axes.shape(shape);
  if (axes.at != size) throw Unsupported("the axes don't belong to this shape");
  return shape;
}

static const size_t DIGEST_SIZE = 32;
static std::string digest(const std::string& data) {
  unsigned char out[DIGEST_SIZE];
#ifdef __APPLE__
  CC_SHA256(data.data(), CC_LONG(data.size()), out);
#else
  SHA256(reinterpret_cast<const unsigned char*>(data.data()), data.size(), out);
#endif
  return std::string(reinterpret_cast<char*>(out), sizeof out);
}

// {shape, path} -> {written}. A shape that can't be kept exactly isn't written.
static Json step_cache_write(const Json& q) {
  const Json no = Json::object().set("written", false);
  Quiet quiet;
  try {
    const std::string body = packed(kept(q));
    if (body.size() > UINT32_MAX || packed(unpacked(body)) != body) return no;
    std::ofstream file(q.at("path").string(), std::ios::binary | std::ios::trunc);
    file << HEAD << digest(body) << body;
    file.close();
    return Json::object().set("written", !file.fail());
  } catch (const Standard_Failure&) { return no; }
  catch (const std::exception&) { return no; }
}
static Register r1("step_cache_write", step_cache_write);

// {shapes} -> {digest}: the SHA-256 of everything that the shapes consist of, with their meshes and the version of
// OpenCascade (src/answer_cache)
static Json shape_digest(const Json& q) {
  std::string all = HEAD;
  for (auto& id : q.at("shapes").items) {
    std::ostringstream out;
    BinTools::Write(kept(Json::object().set("shape", id.integer())), out, true, false, BinTools_FormatVersion_CURRENT);
    all += digest(out.str());
  }
  std::string hex;
  for (unsigned char c : digest(all)) { hex += "0123456789abcdef"[c >> 4]; hex += "0123456789abcdef"[c & 15]; }
  return Json::object().set("digest", hex);
}
static Register r3("shape_digest", shape_digest);

// {path} -> {shape}, or {} if there is no such file or it isn't whole
static Json step_cache_read(const Json& q) {
  std::ifstream file(q.at("path").string(), std::ios::binary | std::ios::ate);
  if (!file) return Json::object();
  std::string all(size_t(file.tellg()), 0);
  file.seekg(0);
  if (!file.read(&all[0], all.size())) return Json::object();
  const size_t start = HEAD.size() + DIGEST_SIZE;
  if (all.size() < start || all.compare(0, HEAD.size(), HEAD) != 0) return Json::object();
  const std::string body = all.substr(start);
  if (body.size() > UINT32_MAX || all.compare(HEAD.size(), DIGEST_SIZE, digest(body)) != 0) return Json::object();
  Quiet quiet;
  try { return Json::object().set("shape", keep(unpacked(body))); }
  catch (const Standard_Failure&) { return Json::object(); }
  catch (const std::exception&) { return Json::object(); }
}
static Register r2("step_cache_read", step_cache_read);
