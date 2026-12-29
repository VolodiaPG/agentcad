#include "kernel.hpp"
#include <BRepGProp.hxx>
#include <BRep_Builder.hxx>
#include <BRepBndLib.hxx>
#include <BRepTools.hxx>
#include <BinTools.hxx>
#include <Bnd_Box.hxx>
#include <GProp_GProps.hxx>
#include <Message.hxx>
#include <Message_Messenger.hxx>
#include <OSD_ThreadPool.hxx>
#include <STEPControl_Reader.hxx>
#include <Standard_Failure.hxx>
#include <Standard_Version.hxx>
#include <TopAbs_ShapeEnum.hxx>
#include <TopExp.hxx>
#include <TopoDS_Iterator.hxx>
#include <cstring>
#include <map>
#include <pthread.h>

static std::map<std::string, Operation>& operations() { static std::map<std::string, Operation> all; return all; }
Register::Register(const char* name, Operation operation) { operations()[name] = operation; }

// OpenCascade's threads don't survive a fork, and a forked copy that waited for them would hang. So they end before each
// fork, and start again when they are needed, here and in the copy.
static void end_threads() {
  try {
    OSD_ThreadPool::DefaultPool()->Init(1);
    OSD_ThreadPool::DefaultPool()->Init(0); // as many as there are cores
  } catch (const Standard_Failure&) {} // They are at work, so another thread of this program forks.
}
static const int forks = pthread_atfork(end_threads, nullptr, nullptr);

static std::map<int64_t, TopoDS_Shape>& shapes() { static std::map<int64_t, TopoDS_Shape> all; return all; }
int64_t keep(const TopoDS_Shape& shape) { static int64_t next = 0; shapes()[++next] = shape; return next; }
const TopoDS_Shape& kept(const Json& request, const char* key) {
  auto found = shapes().find(request.at(key).integer());
  if (found == shapes().end()) throw std::runtime_error("the kernel has no such shape");
  return found->second;
}

extern "C" __attribute__((visibility("default"))) int32_t agentcad_kernel_call(
    const uint8_t* name, size_t name_size, const uint8_t* in, size_t in_size, uint8_t** out, size_t* out_size) {
  static bool quiet = (Message::DefaultMessenger()->ChangePrinters().Clear(), true);
  (void)quiet;
  std::string answer;
  int32_t status = 0;
  try {
    std::string key(reinterpret_cast<const char*>(name), name_size);
    auto found = operations().find(key);
    if (found == operations().end()) throw std::runtime_error("the kernel has no operation " + key);
    found->second(Json::parse({reinterpret_cast<const char*>(in), in_size})).write(answer);
  } catch (const Standard_Failure& e) {
    status = 1;
    answer = std::string(e.ExceptionType()) + ": " + e.what();
  } catch (const std::exception& e) {
    status = 1;
    answer = e.what();
  } catch (...) {
    status = 1;
    answer = "unknown C++ exception";
  }
  *out = static_cast<uint8_t*>(malloc(answer.size() + 1));
  memcpy(*out, answer.data(), answer.size());
  *out_size = answer.size();
  return status;
}
extern "C" __attribute__((visibility("default"))) void agentcad_kernel_free(uint8_t* data) { free(data); }

// {path} -> {shape}
static Json load(const Json& q) {
  const std::string& path = q.at("path").string();
  TopoDS_Shape shape;
  if (path.size() > 5 && strcasecmp(path.c_str() + path.size() - 5, ".brep") == 0) {
    BRep_Builder builder;
    if (!BRepTools::Read(shape, path.c_str(), builder)) throw std::runtime_error("cannot read BREP");
  } else {
    STEPControl_Reader reader;
    if (reader.ReadFile(path.c_str()) != IFSelect_RetDone) throw std::runtime_error("cannot read STEP");
    reader.TransferRoots();
    shape = reader.OneShape();
  }
  if (shape.IsNull()) throw std::runtime_error("the file has no shape");
  return Json::object().set("shape", keep(shape));
}
static Register r1("load", load);

// {path} -> {shapes}: the members of a binary BREP compound, such as script_worker.py writes
static Json load_parts(const Json& q) {
  TopoDS_Shape whole;
  if (!BinTools::Read(whole, q.at("path").string().c_str()) || whole.IsNull()) throw std::runtime_error("cannot read binary BREP");
  Json found = Json::list();
  for (TopoDS_Iterator it(whole); it.More(); it.Next()) found.add(keep(it.Value()));
  return Json::object().set("shapes", found);
}
static Register r5("load_parts", load_parts);

// {shape} -> {}
static Json release(const Json& q) { shapes().erase(q.at("shape").integer()); return Json::object(); }
static Register r2("release", release);

// {shape} -> {volume, area, center, counts: {solid, shell, face, wire, edge, vertex}}
static Json properties(const Json& q) {
  const TopoDS_Shape& shape = kept(q);
  GProp_GProps volume, area;
  BRepGProp::VolumeProperties(shape, volume);
  BRepGProp::SurfaceProperties(shape, area);
  gp_Pnt c = volume.CentreOfMass();
  Json counts = Json::object();
  const std::pair<const char*, TopAbs_ShapeEnum> kinds[] = {{"solid", TopAbs_SOLID}, {"shell", TopAbs_SHELL}, {"face", TopAbs_FACE},
                                                            {"wire", TopAbs_WIRE}, {"edge", TopAbs_EDGE}, {"vertex", TopAbs_VERTEX}};
  for (auto& [key, kind] : kinds) { ShapeSet map; TopExp::MapShapes(shape, kind, map); counts.set(key, map.Extent()); }
  return Json::object().set("volume", volume.Mass()).set("area", area.Mass()).set("center", Json::point(c.X(), c.Y(), c.Z())).set("counts", counts);
}
static Register r3("properties", properties);

// {shape, optimal, use_triangulation, use_tolerance} -> {low, high}, or {} for a shape with no extent
static Json bounds(const Json& q) {
  Bnd_Box box;
  if (q.truth("optimal", false)) BRepBndLib::AddOptimal(kept(q), box, q.truth("use_triangulation", true), q.truth("use_tolerance", false));
  else BRepBndLib::Add(kept(q), box, q.truth("use_triangulation", true));
  if (box.IsVoid()) return Json::object();
  double v[6];
  box.Get(v[0], v[1], v[2], v[3], v[4], v[5]);
  return Json::object().set("low", Json::point(v[0], v[1], v[2])).set("high", Json::point(v[3], v[4], v[5]));
}
static Register r4("bounds", bounds);

// {} -> {version}: OpenCascade's own
static Json version(const Json&) { return Json::object().set("version", std::string(OCC_VERSION_COMPLETE)); }
static Register r6("version", version);
