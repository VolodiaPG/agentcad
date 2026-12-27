// solid_compare.py: the OpenCascade calls of the exact and approximate comparisons, and the process that they run in.
#include "geom_util.hpp"
#include <BOPAlgo_CellsBuilder.hxx>
#include <BRepBndLib.hxx>
#include <BRepBuilderAPI_Copy.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakePolygon.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepGProp.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepTools.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <Bnd_Box.hxx>
#include <GProp_GProps.hxx>
#include <Poly_Triangulation.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Compound.hxx>
#include <algorithm>
#include <chrono>
#include <cmath>
#include <csignal>
#include <map>
#include <fcntl.h>
#include <memory>
#include <sstream>
#include <sys/wait.h>

static std::vector<TopoDS_Shape> solids_of(const TopoDS_Shape& shape) {
  std::vector<TopoDS_Shape> solids;
  for (TopExp_Explorer it(shape, TopAbs_SOLID); it.More(); it.Next()) solids.push_back(it.Current());
  return solids;
}

static TopTools_ListOfShape listed(const Json& handles) {
  TopTools_ListOfShape list;
  for (const Json& handle : handles.items) list.Append(kept(Json::object().set("shape", handle)));
  return list;
}

// {shape} -> {solids: [handles]}
static Json solids(const Json& q) {
  Json found = Json::list();
  for (const TopoDS_Shape& solid : solids_of(kept(q))) found.add(keep(solid));
  return Json::object().set("solids", found);
}

static Json valid(const Json& q) { return Json::object().set("valid", bool(BRepCheck_Analyzer(kept(q)).IsValid())); }

static Json copy(const Json& q) {
  TopoDS_Shape copied = BRepBuilderAPI_Copy(kept(q), true, false).Shape();
  if (copied.IsNull()) throw std::runtime_error("OpenCascade produced a null independent copy");
  return Json::object().set("shape", keep(copied));
}

static Json volume(const Json& q) {
  GProp_GProps props;
  BRepGProp::VolumeProperties(kept(q), props);
  return Json::object().set("volume", props.Mass());
}

// ---- General Fuse ---------------------------------------------------------

static std::map<int64_t, std::unique_ptr<BOPAlgo_CellsBuilder>>& builders() {
  static auto* all = new std::map<int64_t, std::unique_ptr<BOPAlgo_CellsBuilder>>;
  return *all;
}

// Each line of a dumped report once, with how often it came.
static Json counted(const std::string& text) {
  std::vector<std::pair<std::string, int>> found;
  std::istringstream lines(text);
  for (std::string line; std::getline(lines, line);) {
    size_t from = line.find_first_not_of(" \t\r\n\f\v"), to = line.find_last_not_of(" \t\r\n\f\v");
    if (from == std::string::npos) continue;
    std::string message = line.substr(from, to - from + 1);
    auto same = std::find_if(found.begin(), found.end(), [&](auto& f) { return f.first == message; });
    if (same == found.end()) found.emplace_back(message, 1);
    else same->second++;
  }
  Json out = Json::list();
  for (auto& [message, count] : found) out.add(Json::object().set("message", message).set("count", count));
  return out;
}

static Json report(BOPAlgo_CellsBuilder& operation, const std::string& label) {
  std::ostringstream errors, warnings;
  operation.DumpErrors(errors);
  operation.DumpWarnings(warnings);
  return Json::object().set("operation", label).set("non_destructive", bool(operation.NonDestructive()))
      .set("errors", counted(errors.str())).set("warnings", counted(warnings.str()));
}

// Runs a step of the builder. An exception becomes `exception` beside the report.
template <class Step>
static Json attempted(int64_t id, const std::string& label, Step step) {
  BOPAlgo_CellsBuilder& operation = *builders().at(id);
  Json answer = Json::object().set("operation", id);
  try {
    step(operation, answer);
  } catch (const Standard_Failure& e) {
    answer.set("exception", std::string(e.DynamicType()->Name()) + ": " + e.GetMessageString());
  } catch (const std::exception& e) {
    answer.set("exception", std::string(e.what()));
  }
  answer.set("failed", bool(operation.HasErrors()));
  return answer.set("report", report(operation, label));
}

// {arguments: [handles], tolerance, label} -> {operation, failed, report, exception?}
static Json partition(const Json& q) {
  static int64_t next = 0;
  builders()[++next].reset(new BOPAlgo_CellsBuilder());
  return attempted(next, q.at("label").string(), [&](BOPAlgo_CellsBuilder& operation, Json&) {
    operation.SetNonDestructive(true);
    operation.SetFuzzyValue(q.at("tolerance").number());
    for (const Json& handle : q.at("arguments").items) operation.AddArgument(kept(Json::object().set("shape", handle)));
    operation.Perform();
  });
}

static void result_copy(BOPAlgo_CellsBuilder& operation, Json& answer) {
  TopoDS_Shape copied = BRepBuilderAPI_Copy(operation.Shape(), true, false).Shape();
  if (copied.IsNull()) throw std::runtime_error("OpenCascade produced a null independent copy");
  answer.set("shape", keep(copied));
}

// {operation, label, take?: [handles], avoid: [handles]} -> {..., shape}: every cell without `take`
static Json region(const Json& q) {
  return attempted(q.at("operation").integer(), q.at("label").string(), [&](BOPAlgo_CellsBuilder& operation, Json& answer) {
    operation.RemoveAllFromResult();
    if (q.find("take")) operation.AddToResult(listed(q.at("take")), listed(q.at("avoid")));
    else operation.AddAllToResult();
    if (!operation.HasErrors()) result_copy(operation, answer);
  });
}

static Json diagnose(const Json& q) {
  return report(*builders().at(q.at("operation").integer()), q.at("label").string());
}

// ---- the worker process ---------------------------------------------------

// {timeout?: seconds, log} -> {child: true} in the copy, whose standard error goes to `log`. The parent waits for it
// and gets {child: false, timed_out, code}. A forked copy starts in about a millisecond and has the shapes already.
static Json fork_worker(const Json& q) {
  const std::string& log = q.at("log").string();
  const Json* timeout = q.find("timeout");
  fflush(stdout);
  fflush(stderr);
  const auto started = std::chrono::steady_clock::now();
  const pid_t child = fork();
  if (child < 0) throw std::runtime_error(std::string("fork: ") + strerror(errno));
  if (child == 0) {
    const int errors = open(log.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0600);
    const int nothing = open("/dev/null", O_WRONLY);
    if (errors >= 0) dup2(errors, 2);
    if (nothing >= 0) dup2(nothing, 1);
    return Json::object().set("child", true);
  }
  int status = 0;
  bool timed_out = false;
  for (useconds_t pause = 100;; pause = std::min<useconds_t>(pause * 2, 5000)) {
    const pid_t done = waitpid(child, &status, timeout ? WNOHANG : 0);
    if (done == child) break;
    if (done < 0 && errno != EINTR) throw std::runtime_error(std::string("waitpid: ") + strerror(errno));
    if (timeout && std::chrono::duration<double>(std::chrono::steady_clock::now() - started).count() > timeout->number()) {
      kill(child, SIGKILL);
      while (waitpid(child, &status, 0) < 0 && errno == EINTR) {}
      timed_out = true;
      break;
    }
    if (timeout) usleep(pause);
  }
  return Json::object().set("child", false).set("timed_out", timed_out)
      .set("code", WIFEXITED(status) ? WEXITSTATUS(status) : -WTERMSIG(status));
}

// {code}: ends the copy without the destructors, which belong to the parent.
static Json exit_worker(const Json& q) {
  fflush(stderr);
  _exit(int(q.at("code").integer()));
}

static Json save_brep(const Json& q) {
  Quiet quiet;
  return Json::object().set("written", bool(BRepTools::Write(kept(q), q.at("path").string().c_str())));
}

// ---- voxels ----------------------------------------------------------------

// {shapes} -> {bounds: [xmin, ymin, zmin, xmax, ymax, zmax]}, or {} for no extent
static Json box(const Json& q) {
  Bnd_Box bounds;
  for (const Json& handle : q.at("shapes").items) BRepBndLib::Add(kept(Json::object().set("shape", handle)), bounds);
  if (bounds.IsVoid()) return Json::object();
  double v[6];
  bounds.Get(v[0], v[1], v[2], v[3], v[4], v[5]);
  Json out = Json::list();
  for (double value : v) out.add(value);
  return Json::object().set("bounds", out);
}

namespace {
struct Flat { double y, z; };
// The sign of a point against an edge. The ends are ordered first, so two triangles that share it agree.
double side(Flat a, Flat b, Flat p) {
  const bool swapped = a.y > b.y || (a.y == b.y && a.z > b.z);
  if (swapped) std::swap(a, b);
  const double value = (b.y - a.y) * (p.z - a.z) - (b.z - a.z) * (p.y - a.y);
  return swapped ? -value : value;
}
}

// Sets `bit` for the grid's cell centers inside one solid: a ray along X crosses the surface an odd number of times.
// Python asks VTK, which shoots random rays; the two can differ only for a center that lies on the surface.
static void classify(const TopoDS_Shape& solid, const double origin[3], const int cells[3], double resolution, char bit, std::string& out) {
  BRepMesh_IncrementalMesh(solid, resolution / 4);
  // The ray is moved off the grid by far less than a tolerance, so that it never runs through an edge or a corner.
  auto row_y = [&](int j) { return origin[1] + (j + 0.5) * resolution + resolution * 1.3e-9; };
  auto row_z = [&](int k) { return origin[2] + (k + 0.5) * resolution + resolution * 7.1e-10; };
  std::vector<std::vector<double>> crossings(size_t(cells[1]) * cells[2]);
  for (TopExp_Explorer it(solid, TopAbs_FACE); it.More(); it.Next()) {
    TopLoc_Location location;
    Handle(Poly_Triangulation) mesh = BRep_Tool::Triangulation(TopoDS::Face(it.Current()), location);
    if (mesh.IsNull()) continue;
    const gp_Trsf transform = location.Transformation();
    for (int t = 1; t <= mesh->NbTriangles(); t++) {
      int ids[3];
      mesh->Triangle(t).Get(ids[0], ids[1], ids[2]);
      gp_Pnt p[3];
      for (int c = 0; c < 3; c++) p[c] = mesh->Node(ids[c]).Transformed(transform);
      const Flat a{p[0].Y(), p[0].Z()}, b{p[1].Y(), p[1].Z()}, c{p[2].Y(), p[2].Z()};
      auto first = [&](double low, int axis) { return std::max(0, int(std::floor((low - origin[axis]) / resolution - 0.5))); };
      auto last = [&](double high, int axis) { return std::min(cells[axis] - 1, int(std::ceil((high - origin[axis]) / resolution - 0.5))); };
      const int j1 = last(std::max({a.y, b.y, c.y}), 1), k1 = last(std::max({a.z, b.z, c.z}), 2);
      for (int k = first(std::min({a.z, b.z, c.z}), 2); k <= k1; k++)
        for (int j = first(std::min({a.y, b.y, c.y}), 1); j <= j1; j++) {
          const Flat at{row_y(j), row_z(k)};
          const double wc = side(a, b, at), wa = side(b, c, at), wb = side(c, a, at);
          if (!((wa > 0 && wb > 0 && wc > 0) || (wa < 0 && wb < 0 && wc < 0))) continue;
          crossings[size_t(k) * cells[1] + j].push_back((wa * p[0].X() + wb * p[1].X() + wc * p[2].X()) / (wa + wb + wc));
        }
    }
  }
  for (size_t row = 0; row < crossings.size(); row++) {
    std::vector<double>& xs = crossings[row];
    std::sort(xs.begin(), xs.end());
    size_t passed = 0;
    for (int i = 0; i < cells[0]; i++) {
      const double x = origin[0] + (i + 0.5) * resolution;
      while (passed < xs.size() && xs[passed] < x - 1e-7) passed++;
      // A center on the surface counts as inside.
      const bool on = passed < xs.size() && xs[passed] <= x + 1e-7;
      if (on || (xs.size() - passed) % 2) out[row * cells[0] + i] |= bit;
    }
  }
}

// {reference, candidate, origin, dimensions, resolution} -> {cells}: one digit for each cell, x fastest:
// 1 is in the reference, 2 in the candidate, 3 in both.
static Json voxels(const Json& q) {
  double origin[3];
  int cells[3];
  for (int i = 0; i < 3; i++) { origin[i] = q.at("origin").items.at(i).number(); cells[i] = int(q.at("dimensions").items.at(i).integer()); }
  std::string out(size_t(cells[0]) * cells[1] * cells[2], 0);
  const std::pair<const char*, char> roles[] = {{"reference", 1}, {"candidate", 2}};
  for (auto& [key, bit] : roles)
    for (const TopoDS_Shape& solid : solids_of(kept(q, key))) classify(solid, origin, cells, q.at("resolution").number(), bit, out);
  for (char& c : out) c += '0';
  return Json::object().set("cells", out);
}

// {quads: [x, y, z, ...]} -> {shape}: a compound of one face for each twelve numbers
static Json faces(const Json& q) {
  const auto& numbers = q.at("quads").items;
  TopoDS_Compound compound;
  BRep_Builder builder;
  builder.MakeCompound(compound);
  for (size_t at = 0; at + 12 <= numbers.size(); at += 12) {
    BRepBuilderAPI_MakePolygon polygon;
    for (size_t c = at; c < at + 12; c += 3) polygon.Add(gp_Pnt(numbers[c].number(), numbers[c + 1].number(), numbers[c + 2].number()));
    polygon.Close();
    builder.Add(compound, BRepBuilderAPI_MakeFace(polygon.Wire()).Face());
  }
  return Json::object().set("shape", keep(compound));
}

static Json compound(const Json& q) {
  TopoDS_Compound out;
  BRep_Builder builder;
  builder.MakeCompound(out);
  for (const Json& handle : q.at("shapes").items) builder.Add(out, kept(Json::object().set("shape", handle)));
  return Json::object().set("shape", keep(out));
}

static Register r1("compare_solids", solids), r2("compare_valid", valid), r3("compare_copy", copy), r4("compare_volume", volume),
    r5("compare_partition", partition), r6("compare_region", region), r7("compare_report", diagnose), r8("compare_fork", fork_worker),
    r9("compare_exit", exit_worker), r10("compare_save_brep", save_brep), r11("compare_box", box), r12("compare_voxels", voxels),
    r13("compare_faces", faces), r14("compare_compound", compound);
