// OpenCascade's viewer off screen, with the settings of render.py `_setup_render`. No window is made or shown.
#include "view_image.hpp"
#include <AIS_InteractiveContext.hxx>
#include <AIS_Shape.hxx>
#include <Aspect_DisplayConnection.hxx>
#include <Aspect_NeutralWindow.hxx>
#include <BRepBuilderAPI_MakeEdge.hxx>
#include <BRepMesh_IncrementalMeshFactory.hxx>
#include <BRepPrimAPI_MakeSphere.hxx>
#include <Graphic3d_Camera.hxx>
#include <Graphic3d_MaterialAspect.hxx>
#include <Image_PixMap.hxx>
#include <OpenGl_GraphicDriver.hxx>
#include <Prs3d_Drawer.hxx>
#include <Quantity_Color.hxx>
#include <Standard_Failure.hxx>
#include <StdPrs_ToolTriangulatedShape.hxx>
#include <V3d_AmbientLight.hxx>
#include <V3d_DirectionalLight.hxx>
#include <V3d_View.hxx>
#include <V3d_Viewer.hxx>
#include <map>
#ifdef __linux__
#include <Xw_Window.hxx>
#endif

Image resized(const Image& in, int w, int h);

namespace {
struct Scene {
  Handle(V3d_Viewer) viewer;
  Handle(V3d_View) view;
  Handle(AIS_InteractiveContext) context;
  Handle(Graphic3d_Camera) home;  // the camera of the fresh view
};
}

// Both are never freed: OpenCascade's own globals may be gone by the time static destructors run.
static std::map<int64_t, Scene>& scenes() { static auto* all = new std::map<int64_t, Scene>; return *all; }
static Scene& scene(const Json& q) {
  auto found = scenes().find(q.at("view").integer());
  if (found == scenes().end()) throw std::runtime_error("the kernel has no such view");
  return found->second;
}
// Drawing uses the GPU. The software renderer is several times slower and gives the same pixels as the Python version.
// It is used where there is no GPU, as on most virtual machines, or if AGENTCAD_SOFTWARE_RENDERING is set.
// On Linux the driver of the X display draws, as for the Python version. Mesa has a variable to make it use software.
static bool& in_software() {
  static bool chosen = [] { const char* asked = getenv("AGENTCAD_SOFTWARE_RENDERING"); return asked && *asked; }();
  return chosen;
}
// A static library leaves out the file that registers OpenCascade's mesher, unless something names it. Without the mesher
// solids are drawn as wires.
static const Handle(BRepMesh_IncrementalMeshFactory) mesher = new BRepMesh_IncrementalMeshFactory();

static Handle(OpenGl_GraphicDriver)& driver() {
  static auto* shared = new Handle(OpenGl_GraphicDriver);
  if (shared->IsNull()) {
    Timing t("start OpenGL");
#ifdef __linux__
    if (in_software()) setenv("LIBGL_ALWAYS_SOFTWARE", "1", 1);
#endif
    Handle(Aspect_DisplayConnection) display = new Aspect_DisplayConnection();
    Handle(OpenGl_GraphicDriver) made = new OpenGl_GraphicDriver(display);
    made->ChangeOptions().contextNoAccel = in_software();
    made->ChangeOptions().buffersNoSwap = true;
    *shared = made;
  }
  return *shared;
}

static Quantity_Color color(const Json& c) {
  return Quantity_Color(c.items.at(0).number(), c.items.at(1).number(), c.items.at(2).number(), Quantity_TOC_RGB);
}

static void display(Scene& s, const Handle(AIS_Shape)& shape, int mode, bool update) {
  if (getenv("AGENTCAD_VIEW_TIMINGS")) {
    Timing t("mesh");
    StdPrs_ToolTriangulatedShape::Tessellate(shape->Shape(), shape->Attributes());
  }
  Timing t("display");
  s.context->Display(shape, mode, -1, update);
}

// What a view draws to. Nothing appears on the screen.
static Handle(Aspect_Window) hidden_window(int width, int height) {
#ifdef __linux__
  // GLX needs a real window of the X server, even if the picture is read from a buffer. A virtual one is never shown.
  Handle(Xw_Window) window = new Xw_Window(driver()->GetDisplayConnection(), "agentcad-render", 0, 0, width, height);
  window->SetVirtual(true);
#else
  Handle(Aspect_NeutralWindow) window = new Aspect_NeutralWindow();
  window->SetSize(width, height);
#endif
  return window;
}

// An empty view with its lights. It fails if the renderer can't start.
static Scene start_view(const Json& q) {
  Scene s;
  Handle(OpenGl_GraphicDriver) gl = driver();
  Timing t("view setup");
  s.viewer = new V3d_Viewer(gl);
  Handle(V3d_AmbientLight) ambient = new V3d_AmbientLight(Quantity_Color(0.5, 0.5, 0.5, Quantity_TOC_RGB));
  s.viewer->AddLight(ambient);
  s.viewer->SetLightOn(ambient);
  const double lights[3][4] = {{1, -1, -1, 0.8}, {-1, 1, 0.5, 0.4}, {0, 0, 1, 0.25}};
  for (auto& l : lights) {
    Handle(V3d_DirectionalLight) light = new V3d_DirectionalLight(gp_Dir(l[0], l[1], l[2]), Quantity_Color(l[3], l[3], l[3], Quantity_TOC_RGB));
    s.viewer->AddLight(light);
    s.viewer->SetLightOn(light);
  }
  s.view = s.viewer->CreateView();
  s.view->ChangeRenderingParams().NbMsaaSamples = int(q.number("msaa", 0));
  s.view->ChangeRenderingParams().ToEnableDepthPrepass = q.truth("depth_prepass", false);
  if (q.find("background")) s.view->SetBackgroundColor(color(q.at("background")));
  s.view->SetWindow(hidden_window(int(q.at("width").integer()), int(q.at("height").integer())));
  s.context = new AIS_InteractiveContext(s.viewer);
  return s;
}

// Reports the failure that is being handled. On Linux it is mostly a missing display, and the words are Python's
// (render.py `_linux_render_unavailable_error`). render.scene.UNAVAILABLE is how they start.
[[noreturn]] static void no_renderer() {
#ifdef __linux__
  try { throw; } catch (const Standard_Failure& e) {
    throw std::runtime_error(std::string("Linux PNG rendering requires an accessible X11/GLX display. Run from an X11/XWayland session, or use "
                                         "`xvfb-run -a agentcad ...` in a headless session. Graphics initialization failed: ") +
                             std::string(e.ExceptionType()) + ": " + e.what());
  }
#else
  throw;
#endif
}

// {shape, width, height, msaa, show_edges, depth_prepass, parts: [{shape, color, material}], background?,
//  highlight?, cap?, markers: [{points}], marker_radius} -> {view}
static Json open_view(const Json& q) {
  Scene s;
  const bool edges = q.truth("show_edges", false);
  try {
    s = start_view(q);
  } catch (const Standard_Failure&) {
    if (in_software()) no_renderer();
    in_software() = true;
    driver().Nullify();
    try { s = start_view(q); } catch (const Standard_Failure&) { no_renderer(); }
  }
  const Json* parts = q.find("parts");
  if (parts && !parts->items.empty()) {
    for (const Json& part : parts->items) {
      Handle(AIS_Shape) shape = new AIS_Shape(kept(part));
      const Json* material = part.find("material");
      shape->SetMaterial(Graphic3d_MaterialAspect(material && material->string() == "matte" ? Graphic3d_NameOfMaterial_Plastered : Graphic3d_NameOfMaterial_Silver));
      shape->Attributes()->SetFaceBoundaryDraw(edges);
      shape->SetColor(color(part.at("color")));
      display(s, shape, 1, false);
    }
    s.context->UpdateCurrentViewer();
  } else {
    Handle(AIS_Shape) shape = new AIS_Shape(kept(q));
    shape->SetMaterial(Graphic3d_MaterialAspect(Graphic3d_NameOfMaterial_Silver));
    shape->Attributes()->SetFaceBoundaryDraw(edges);
    if (q.find("highlight")) shape->SetTransparency(0.75);
    display(s, shape, 1, true);
  }
  if (q.find("cap")) {
    Handle(AIS_Shape) cap = new AIS_Shape(kept(q, "cap"));
    cap->SetMaterial(Graphic3d_MaterialAspect(Graphic3d_NameOfMaterial_Plastered));
    cap->SetColor(Quantity_Color(0.85, 0.42, 0.08, Quantity_TOC_RGB));
    cap->Attributes()->SetFaceBoundaryDraw(true);
    cap->SetPolygonOffsets(Aspect_POM_Fill, -1.0, -1.0);
    display(s, cap, 1, false);
    s.context->UpdateCurrentViewer();
  }
  if (q.find("highlight")) {
    const TopoDS_Shape& target = kept(q, "highlight");
    Handle(AIS_Shape) overlay = new AIS_Shape(target);
    overlay->SetColor(Quantity_Color(1.0, 0.45, 0.02, Quantity_TOC_RGB));
    overlay->SetWidth(5);
    overlay->Attributes()->SetFaceBoundaryDraw(true);
    overlay->SetZLayer(Graphic3d_ZLayerId_Topmost);
    display(s, overlay, target.ShapeType() == TopAbs_EDGE ? 0 : 1, false);
    s.context->UpdateCurrentViewer();
  }
  const Json* markers = q.find("markers");
  if (markers && !markers->items.empty()) {
    const double radius = q.number("marker_radius", 0.05);
    for (const Json& marker : markers->items) {
      std::vector<gp_Pnt> points;
      for (const Json& p : marker.at("points").items) points.emplace_back(p.items.at(0).number(), p.items.at(1).number(), p.items.at(2).number());
      std::vector<TopoDS_Shape> items;
      if (points.size() == 1) items.push_back(BRepPrimAPI_MakeSphere(points[0], radius).Shape());
      else for (size_t i = 1; i < points.size(); i++)
        if (points[i - 1].Distance(points[i]) > 1e-7) items.push_back(BRepBuilderAPI_MakeEdge(points[i - 1], points[i]).Shape());
      for (auto& item : items) {
        Handle(AIS_Shape) overlay = new AIS_Shape(item);
        overlay->SetColor(Quantity_Color(1, 0.05, 0.03, Quantity_TOC_RGB));
        overlay->SetWidth(4);
        overlay->SetZLayer(Graphic3d_ZLayerId_Topmost);
        display(s, overlay, points.size() == 1 ? 1 : 0, false);
      }
    }
    s.context->UpdateCurrentViewer();
  }
  s.home = new Graphic3d_Camera();
  s.home->Copy(s.view->Camera());
  static int64_t next = 0;
  scenes()[++next] = s;
  return Json::object().set("view", next);
}

// {view, fresh, named? | direction?: [x, y, z], focus?: [x, y, z], fit, margin?, zoom} -> {}
static Json look(const Json& q) {
  Timing t("camera and redraw");
  Scene& s = scene(q);
  if (q.truth("fresh", true)) s.view->Camera()->Copy(s.home);
  if (q.find("named")) {
    const std::string& name = q.at("named").string();
    V3d_TypeOfOrientation o = name == "front" ? V3d_TypeOfOrientation_Zup_Front : name == "back" ? V3d_TypeOfOrientation_Zup_Back
        : name == "left" ? V3d_TypeOfOrientation_Zup_Left : name == "right" ? V3d_TypeOfOrientation_Zup_Right
        : name == "top" ? V3d_TypeOfOrientation_Zup_Top : name == "bottom" ? V3d_TypeOfOrientation_Zup_Bottom
        : V3d_TypeOfOrientation_Zup_AxoRight;
    s.view->SetProj(o);
  } else {
    const Json& d = q.at("direction");
    s.view->SetProj(d.items.at(0).number(), d.items.at(1).number(), d.items.at(2).number());
    s.view->SetUp(0, 0, 1);
  }
  if (const Json* f = q.find("focus")) s.view->SetAt(f->items.at(0).number(), f->items.at(1).number(), f->items.at(2).number());
  if (q.truth("fit", true)) { if (q.find("margin")) s.view->FitAll(q.number("margin", 0)); else s.view->FitAll(); }
  double zoom = q.number("zoom", 1.0);
  if (zoom != 1.0) s.view->SetZoom(zoom);
  s.view->Redraw();
  return Json::object();
}

// {view, width, height, msaa} -> {image}. With MSAA it draws at twice the size and reduces.
static Json capture(const Json& q) {
  Scene& s = scene(q);
  const int w = int(q.at("width").integer()), h = int(q.at("height").integer()), scale = q.number("msaa", 0) != 0 ? 2 : 1;
  Image_PixMap pixels;
  {
    Timing t("draw and read back");
    if (!s.view->ToPixMap(pixels, w * scale, h * scale)) throw std::runtime_error("cannot read the rendered image");
  }
  Image out(w * scale, h * scale, 3);
  const Image_Format format = pixels.Format();
  const bool blue_first = format == Image_Format_BGR || format == Image_Format_BGRA || format == Image_Format_BGR32;
  if (!blue_first && format != Image_Format_RGB && format != Image_Format_RGBA && format != Image_Format_RGB32)
    throw std::runtime_error("unknown pixel format");
  const size_t step = pixels.SizePixelBytes();
  for (int y = 0; y < out.h; y++) {
    const uint8_t* from = pixels.Row(y);
    uint8_t* to = out.row(y);
    for (int x = 0; x < out.w; x++, from += step, to += 3) {
      to[0] = from[blue_first ? 2 : 0];
      to[1] = from[1];
      to[2] = from[blue_first ? 0 : 2];
    }
  }
  if (scale > 1) { Timing t("downsample"); out = resized(out, w, h); }
  return Json::object().set("image", keep_image(std::move(out)));
}

// {view, point: [x, y, z]} -> {x, y}: `view.Convert`
static Json pixel(const Json& q) {
  const Json& p = q.at("point");
  int x = 0, y = 0;
  scene(q).view->Convert(p.items.at(0).number(), p.items.at(1).number(), p.items.at(2).number(), x, y);
  return Json::object().set("x", int(x)).set("y", int(y));
}

static Json close_view(const Json& q) {
  Scene& s = scene(q);
  s.context->RemoveAll(false);
  s.view->Remove();
  scenes().erase(q.at("view").integer());
  return Json::object();
}

static Register r1("view_open", open_view), r2("view_look", look), r3("view_capture", capture), r4("view_pixel", pixel), r5("view_close", close_view);
