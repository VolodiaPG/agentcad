// Loading and writing STEP and BREP files (step_io.py).
#include "geom_util.hpp"
#include <BRepTools.hxx>
#include <BRep_Builder.hxx>
#include <STEPControl_Reader.hxx>
#include <STEPControl_Writer.hxx>
#include <Standard_Failure.hxx>
#include <TopExp_Explorer.hxx>

static bool has_geometry(const TopoDS_Shape& shape) {
  for (TopAbs_ShapeEnum kind : {TopAbs_SOLID, TopAbs_SHELL, TopAbs_FACE})
    if (TopExp_Explorer(shape, kind).More()) return true;
  return false;
}

// {path, format} -> {shape, geometry} or {failure, detail}
static Json geom_load(const Json& q) {
  const std::string& path = q.at("path").string();
  TopoDS_Shape shape;
  auto failure = [](const char* what, std::string detail = "") { return Json::object().set("failure", what).set("detail", detail); };
  Quiet quiet;
  try {
    if (q.at("format").string() == "step") {
      STEPControl_Reader reader;
      IFSelect_ReturnStatus status = reader.ReadFile(path.c_str());
      if (status != IFSelect_RetDone) {
        static const char* names[] = {"RetVoid", "RetDone", "RetError", "RetFail", "RetStop"};
        return failure("parse", std::string("STEP reader returned status IFSelect_ReturnStatus.IFSelect_") + names[status]);
      }
      reader.TransferRoots();
      if (!reader.NbShapes()) return failure("no_shapes");
      shape = reader.OneShape();
    } else {
      BRep_Builder builder;
      if (!BRepTools::Read(shape, path.c_str(), builder)) return failure("brep_false");
    }
  } catch (const Standard_Failure& e) {
    return failure("parse", e.GetMessageString());
  } catch (const std::exception& e) {
    return failure("parse", e.what());
  }
  if (shape.IsNull()) return failure("null");
  return Json::object().set("shape", keep(shape)).set("geometry", has_geometry(shape));
}
static Register r1("geom_load", geom_load);

// {shape, path} -> {transfer, write} as IFSelect status numbers
static Json geom_write_step(const Json& q) {
  STEPControl_Writer writer;
  int transfer = writer.Transfer(kept(q), STEPControl_AsIs);
  Json out = Json::object().set("transfer", transfer);
  if (transfer == IFSelect_RetDone) out.set("write", int(writer.Write(q.at("path").string().c_str())));
  return out;
}
static Register r2("geom_write_step", geom_write_step);

static Json geom_write_brep(const Json& q) {
  return Json::object().set("written", bool(BRepTools::Write(kept(q), q.at("path").string().c_str())));
}
static Register r3("geom_write_brep", geom_write_brep);
