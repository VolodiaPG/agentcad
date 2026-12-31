// Mesh export (export.py).
#include "geom_util.hpp"
#include <BRepBuilderAPI_Transform.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRep_Tool.hxx>
#include <Message_ProgressRange.hxx>
#include <NCollection_IndexedDataMap.hxx>
#include <Poly_Triangulation.hxx>
#include <Quantity_Color.hxx>
#include <RWGltf_CafWriter.hxx>
#include <StlAPI_Writer.hxx>
#include <TCollection_AsciiString.hxx>
#include <TDataStd_Name.hxx>
#include <TDocStd_Document.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Solid.hxx>
#include <XCAFApp_Application.hxx>
#include <XCAFDoc_ColorTool.hxx>
#include <XCAFDoc_DocumentTool.hxx>
#include <XCAFDoc_ShapeTool.hxx>
#include <XCAFDoc_VisMaterial.hxx>
#include <XCAFDoc_VisMaterialTool.hxx>
#include <cerrno>
#include <cmath>
#include <cstdio>
#include <cstring>

// {shape, path, deflection} -> {written}
static Json geom_stl(const Json& q) {
  Quiet quiet;
  const TopoDS_Shape& shape = kept(q);
  BRepMesh_IncrementalMesh mesher(shape, q.at("deflection").number());
  StlAPI_Writer writer;
  return Json::object().set("written", bool(writer.Write(shape, q.at("path").string().c_str())));
}
static Register r1("geom_stl", geom_stl);

// (x, y, z) -> (x, z, -y), with exact zeros and ones.
static TopoDS_Shape y_up(const TopoDS_Shape& shape) {
  gp_Trsf turn;
  turn.SetValues(1, 0, 0, 0, 0, 0, 1, 0, 0, -1, 0, 0);
  return BRepBuilderAPI_Transform(shape, turn, true).Shape();
}

static bool has_material(const Json& part) {
  return part.find("metalness") || part.find("roughness") || part.find("opacity") || part.find("emissive");
}

// Gives a painted label the material keys of its part. A missing key keeps glTF's default. The writer takes the red,
// green and blue of the label's color, and the rest from here.
static void set_material(const Handle(TDocStd_Document)& document, const TDF_Label& label, const Json& part) {
  XCAFDoc_VisMaterialPBR pbr;
  pbr.Metallic = float(part.number("metalness", 1));
  pbr.Roughness = float(part.number("roughness", 1));
  pbr.BaseColor.SetAlpha(float(part.number("opacity", 1)));
  if (const Json* emissive = part.find("emissive")) {
    Quantity_Color light(emissive->items[0].number(), emissive->items[1].number(), emissive->items[2].number(), Quantity_TOC_sRGB);
    pbr.EmissiveFactor = NCollection_Vec3<float>(float(light.Red()), float(light.Green()), float(light.Blue()));
  }
  Handle(XCAFDoc_VisMaterial) material = new XCAFDoc_VisMaterial();
  material->SetPbrMaterial(pbr);
  Handle(XCAFDoc_VisMaterialTool) materials = XCAFDoc_DocumentTool::VisMaterialTool(document->Main());
  materials->SetShapeMaterial(label, materials->AddMaterial(material, ""));
}

// {shape, path, deflection, parts: [{shape, name, color?, metalness?, roughness?, opacity?, emissive?}], palette: [[r,g,b]]} -> {written}
static Json geom_glb(const Json& q) {
  Quiet quiet;
  double deflection = q.at("deflection").number();
  TopoDS_Shape shape = y_up(kept(q));
  BRepMesh_IncrementalMesh mesher(shape, deflection);
  Handle(XCAFApp_Application) app = XCAFApp_Application::GetApplication();
  Handle(TDocStd_Document) document = new TDocStd_Document(TCollection_ExtendedString("XmlXCAF"));
  app->InitDocument(document);
  Handle(XCAFDoc_ShapeTool) shapes = XCAFDoc_DocumentTool::ShapeTool(document->Main());
  Handle(XCAFDoc_ColorTool) colors = XCAFDoc_DocumentTool::ColorTool(document->Main());
  const Json& palette = q.at("palette");
  auto paint = [&](const TDF_Label& label, const Json& rgb, Quantity_TypeOfColor space = Quantity_TOC_RGB) {
    colors->SetColor(label, Quantity_Color(rgb.items[0].number(), rgb.items[1].number(), rgb.items[2].number(), space), XCAFDoc_ColorSurf);
  };
  std::vector<std::pair<TopoDS_Shape, const Json*>> parts;
  if (const Json* list = q.find("parts"))
    for (auto& part : list->items) {
      TopoDS_Shape turned = y_up(kept(part));
      BRepMesh_IncrementalMesh part_mesher(turned, deflection);
      parts.emplace_back(turned, &part);
    }
  if (!parts.empty()) {
    for (size_t i = 0; i < parts.size(); i++) {
      TDF_Label label = shapes->AddShape(parts[i].first);
      const std::string& name = parts[i].second->at("name").string();
      if (!name.empty()) TDataStd_Name::Set(label, TCollection_ExtendedString(name.c_str(), true));
      const Json* color = parts[i].second->find("color");
      // glTF wants linear light, but a color is written as a screen shows it (sRGB). A part without material keys
      // keeps the paler look that it always had.
      bool material = has_material(*parts[i].second);
      paint(label, color ? *color : palette.items[i % palette.items.size()], material ? Quantity_TOC_sRGB : Quantity_TOC_RGB);
      if (material) set_material(document, label, *parts[i].second);
    }
  } else {
    std::vector<TopoDS_Shape> solids;
    for (TopExp_Explorer e(shape, TopAbs_SOLID); e.More(); e.Next()) solids.push_back(TopoDS::Solid(e.Current()));
    if (solids.empty()) {
      shapes->AddShape(shape);
    } else {
      for (size_t i = 0; i < solids.size(); i++) paint(shapes->AddShape(solids[i]), palette.items[i % palette.items.size()]);
      // Loose faces must not vanish from the export just because solids were painted.
      for (TopExp_Explorer e(shape, TopAbs_FACE, TopAbs_SOLID); e.More(); e.Next()) shapes->AddShape(e.Current());
    }
  }
  RWGltf_CafWriter writer(TCollection_AsciiString(q.at("path").string().c_str()), true);
  return Json::object().set("written", bool(writer.Perform(document, NCollection_IndexedDataMap<TCollection_AsciiString, TCollection_AsciiString>(), Message_ProgressRange())));
}
static Register r2("geom_glb", geom_glb);

struct V { double x, y, z; };

// {shape, path, deflection} -> {} or {errno, why}
static Json geom_obj(const Json& q) {
  Quiet quiet;
  const TopoDS_Shape& shape = kept(q);
  BRepMesh_IncrementalMesh mesher(shape, q.at("deflection").number());
  std::vector<V> vertices, normals;
  std::vector<std::array<int64_t, 3>> triangles;
  int64_t offset = 0;
  for (TopExp_Explorer e(shape, TopAbs_FACE); e.More(); e.Next()) {
    TopoDS_Face face = TopoDS::Face(e.Current());
    TopLoc_Location location;
    Handle(Poly_Triangulation) mesh = BRep_Tool::Triangulation(face, location);
    if (mesh.IsNull()) continue;
    gp_Trsf transform = location.Transformation();
    for (int i = 1; i <= mesh->NbNodes(); i++) {
      gp_Pnt p = mesh->Node(i).Transformed(transform);
      vertices.push_back({p.X(), p.Y(), p.Z()});
    }
    for (int i = 1; i <= mesh->NbTriangles(); i++) {
      int a, b, c;
      mesh->Triangle(i).Get(a, b, c);
      if (face.Orientation() == TopAbs_REVERSED) std::swap(b, c);
      std::array<int64_t, 3> t = {a + offset, b + offset, c + offset};
      triangles.push_back(t);
      V v0 = vertices[t[0] - 1], v1 = vertices[t[1] - 1], v2 = vertices[t[2] - 1];
      double ax = v1.x - v0.x, ay = v1.y - v0.y, az = v1.z - v0.z, bx = v2.x - v0.x, by = v2.y - v0.y, bz = v2.z - v0.z;
      // Volatile, so that the compiler can't fuse a multiply with the subtraction, which Python doesn't.
      volatile double p1 = ay * bz, p2 = az * by, p3 = az * bx, p4 = ax * bz, p5 = ax * by, p6 = ay * bx;
      double cx = p1 - p2, cy = p3 - p4, cz = p5 - p6;
      volatile double s1 = cx * cx, s2 = cy * cy, s3 = cz * cz;
      double length = std::sqrt(s1 + s2 + s3);
      normals.push_back(length < 1e-12 ? V{0.0, 0.0, 1.0} : V{cx / length, cy / length, cz / length});
    }
    offset += mesh->NbNodes();
  }
  FILE* f = fopen(q.at("path").string().c_str(), "w");
  if (!f) return Json::object().set("errno", errno).set("why", strerror(errno));
  fputs("# agentcad OBJ export\n", f);
  for (auto& v : vertices) fprintf(f, "v %.6f %.6f %.6f\n", v.x, v.y, v.z);
  for (auto& n : normals) fprintf(f, "vn %.6f %.6f %.6f\n", n.x, n.y, n.z);
  for (size_t i = 0; i < triangles.size(); i++) {
    auto& t = triangles[i];
    long long ni = i + 1;
    fprintf(f, "f %lld//%lld %lld//%lld %lld//%lld\n", (long long)t[0], ni, (long long)t[1], ni, (long long)t[2], ni);
  }
  fclose(f);
  return Json::object();
}
static Register r3("geom_obj", geom_obj);
