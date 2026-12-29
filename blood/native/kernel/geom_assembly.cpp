// The STEP document reader, which keeps names and the assembly tree (step_assembly.py).
#include "geom_util.hpp"
#include <STEPCAFControl_Reader.hxx>
#include <STEPCAFControl_Writer.hxx>
#include <TColStd_SequenceOfAsciiString.hxx>
#include <TCollection_AsciiString.hxx>
#include <TDF_Label.hxx>
#include <TDF_LabelSequence.hxx>
#include <TDF_Tool.hxx>
#include <TDataStd_Name.hxx>
#include <TDocStd_Document.hxx>
#include <TopExp_Explorer.hxx>
#include <TopLoc_Location.hxx>
#include <XCAFDoc_DocumentTool.hxx>
#include <XCAFDoc_ShapeTool.hxx>
#include <map>
#include <set>

static std::map<int64_t, Handle(TDocStd_Document)>& documents() { static std::map<int64_t, Handle(TDocStd_Document)> all; return all; }

static std::string entry_of(const TDF_Label& label) {
  TCollection_AsciiString entry;
  TDF_Tool::Entry(label, entry);
  return entry.ToCString();
}
static Json name_of(const TDF_Label& label) {
  Handle(TDataStd_Name) name;
  if (!label.FindAttribute(TDataStd_Name::GetID(), name)) return Json();
  std::string text = TCollection_AsciiString(name->Get()).ToCString();
  return text.empty() ? Json() : Json(text);
}

// {path} -> {shape, document, units, definitions, occurrences} or {failure}
static Json geom_assembly_read(const Json& q) {
  const std::string& path = q.at("path").string();
  auto failure = [](const std::string& why) { return Json::object().set("failure", why); };
  Handle(TDocStd_Document) document = new TDocStd_Document(TCollection_ExtendedString("XCAF"));
  XCAFDoc_DocumentTool::SetLengthUnit(document, 0.001);
  STEPCAFControl_Reader reader;
  reader.SetNameMode(true);
  reader.SetColorMode(false);
  reader.SetLayerMode(false);
  if (reader.ReadFile(path.c_str()) != IFSelect_RetDone) return failure("STEP parser did not complete");
  reader.ChangeReader().SetSystemLengthUnit(1.0);
  TColStd_SequenceOfAsciiString units, angles, solid_angles;
  reader.ChangeReader().FileUnits(units, angles, solid_angles);
  if (!reader.Transfer(document)) return failure("STEP document transfer did not complete");
  TopoDS_Shape shape = reader.ChangeReader().OneShape();
  bool geometry = false;
  if (!shape.IsNull())
    for (TopAbs_ShapeEnum kind : {TopAbs_SOLID, TopAbs_SHELL, TopAbs_FACE}) geometry = geometry || TopExp_Explorer(shape, kind).More();
  if (!geometry) return failure("file contains no solids, shells, or faces");

  Handle(XCAFDoc_ShapeTool) tool = XCAFDoc_DocumentTool::ShapeTool(document->Main());
  const TopAbs_ShapeEnum kinds[] = {TopAbs_SOLID, TopAbs_FACE, TopAbs_EDGE};
  const char* fields[] = {"solid_ids", "face_ids", "edge_ids"};
  TopTools_IndexedMapOfShape maps[3];
  for (int i = 0; i < 3; i++) maps[i] = indexed(shape, kinds[i]);
  std::map<std::string, TopoDS_Shape> defined;
  Json definitions = Json::list(), occurrences = Json::list();
  std::string why;

  auto visit = [&](auto& self, const TDF_Label& label, const std::string& parent, const TopLoc_Location& parent_location,
                   std::set<std::string>& ancestors) -> bool {
    TDF_Label target;
    if (!XCAFDoc_ShapeTool::GetReferredShape(label, target)) target = label;
    std::string definition = entry_of(target);
    if (ancestors.count(definition)) { why = "cyclic STEP assembly reference"; return false; }
    bool assembly = XCAFDoc_ShapeTool::IsAssembly(target);
    if (!defined.count(definition)) {
      defined[definition] = XCAFDoc_ShapeTool::GetShape(target).Located(TopLoc_Location());
      definitions.add(Json::object().set("source_id", definition).set("name", name_of(target)).set("assembly", assembly)
          .set("shape", keep(defined[definition])));
    }
    std::string source = parent.empty() ? entry_of(label) : parent + "/" + entry_of(label);
    TopLoc_Location location = parent_location.Multiplied(XCAFDoc_ShapeTool::GetLocation(label));
    const TopoDS_Shape intrinsic = defined[definition];
    if (intrinsic.IsNull()) { why = "component " + source + " has no geometry"; return false; }
    Json row = Json::object().set("source_id", source).set("definition_id", definition).set("parent_id", parent.empty() ? Json() : Json(parent))
        .set("name", name_of(label)).set("assembly", assembly);
    Json placement = Json::list();
    gp_Trsf transform = location.Transformation();
    for (int r = 1; r <= 3; r++) {
      Json line = Json::list();
      for (int c = 1; c <= 4; c++) line.add(transform.Value(r, c));
      placement.add(line);
    }
    row.set("placement", placement);
    for (int i = 0; i < 3; i++) {
      Json ids = Json::list();
      if (!assembly) {
        TopTools_IndexedMapOfShape members = indexed(intrinsic.Located(location), kinds[i]);
        for (int m = 1; m <= members.Extent(); m++) {
          int id = maps[i].FindIndex(members.FindKey(m));
          if (!id) { why = "source occurrence does not map to the loaded topology"; return false; }
          ids.add(id);
        }
      }
      row.set(fields[i], ids);
    }
    occurrences.add(row);
    if (assembly) {
      TDF_LabelSequence children;
      XCAFDoc_ShapeTool::GetComponents(target, children);
      ancestors.insert(definition);
      for (int i = 1; i <= children.Length(); i++)
        if (!self(self, children.Value(i), source, location, ancestors)) return false;
      ancestors.erase(definition);
    }
    return true;
  };
  TDF_LabelSequence roots;
  tool->GetFreeShapes(roots);
  for (int i = 1; i <= roots.Length(); i++) {
    std::set<std::string> ancestors;
    if (!visit(visit, roots.Value(i), "", TopLoc_Location(), ancestors)) return failure(why);
  }
  Json source_units = Json::list();
  for (int i = 1; i <= units.Length(); i++) source_units.add(units.Value(i).ToCString());
  int64_t id = keep(shape);
  documents()[id] = document;
  return Json::object().set("shape", id).set("units", source_units).set("definitions", definitions).set("occurrences", occurrences);
}
static Register r1("geom_assembly_read", geom_assembly_read);

// {document, path} -> {transfer, write}
static Json geom_assembly_write(const Json& q) {
  STEPCAFControl_Writer writer;
  writer.SetNameMode(true);
  if (!writer.Transfer(documents().at(q.at("document").integer()), STEPControl_AsIs)) return Json::object().set("transfer", false);
  return Json::object().set("transfer", true).set("write", writer.Write(q.at("path").string().c_str()) == IFSelect_RetDone);
}
static Register r2("geom_assembly_write", geom_assembly_write);
