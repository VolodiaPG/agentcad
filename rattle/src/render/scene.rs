//! render.py `_setup_render`, `render_shape`, `render_shape_custom`, `render_shape_batch` and `render_views`.
//! One process has one OpenGL driver, and a `Scene` draws all views of one shape.
use crate::{ask, handle, point, Canvas};
use base::json::{self, Json};
use base::paths;
use std::path::Path;

/// export.py `_GLB_PALETTE`
pub const PALETTE: [[f64; 3]; 10] = [
    [0.33, 0.55, 0.80], [0.90, 0.35, 0.30], [0.30, 0.69, 0.31], [0.95, 0.70, 0.20], [0.61, 0.35, 0.71],
    [0.00, 0.59, 0.53], [0.95, 0.50, 0.13], [0.85, 0.44, 0.57], [0.47, 0.33, 0.28], [0.35, 0.76, 0.83],
];

/// export.py `_NAMED_COLORS`
fn named_color(name: &str) -> Option<[f64; 3]> {
    Some(match name {
        "red" => [1.0, 0.0, 0.0], "green" => [0.0, 0.50, 0.0], "blue" => [0.0, 0.0, 1.0], "yellow" => [1.0, 1.0, 0.0],
        "orange" => [1.0, 0.55, 0.0], "purple" => [0.50, 0.0, 0.50], "gray" | "grey" => [0.50, 0.50, 0.50],
        "white" => [1.0, 1.0, 1.0], "black" => [0.0, 0.0, 0.0], "brown" => [0.55, 0.27, 0.07], "pink" => [1.0, 0.41, 0.71],
        "teal" => [0.0, 0.50, 0.50], "gold" => [1.0, 0.84, 0.0], "silver" => [0.75, 0.75, 0.75], "cyan" => [0.0, 1.0, 1.0],
        "steelblue" => [0.27, 0.51, 0.71], "coral" => [1.0, 0.50, 0.31], "forestgreen" => [0.13, 0.55, 0.13],
        _ => return None,
    })
}

/// export.py `_parse_color`
pub fn parse_color(value: &Json) -> Option<[f64; 3]> {
    match value {
        Json::Str(s) => {
            let raw = s.trim().to_lowercase();
            if let Some(c) = named_color(&raw) { return Some(c); }
            let hex = raw.strip_prefix("#")?;
            if raw.chars().count() != 7 || !hex.is_ascii() { return None; }
            let mut out = [0.0; 3];
            for i in 0..3 {
                // Python's int() also takes blanks and a plus sign around the digits.
                out[i] = i64::from_str_radix(hex[2 * i..2 * i + 2].trim(), 16).ok()? as f64 / 255.0;
            }
            Some(out)
        }
        Json::Arr(items) if items.len() == 3 => {
            let mut out = [0.0; 3];
            for i in 0..3 {
                out[i] = match &items[i] {
                    Json::Bool(b) => if *b { 1.0 } else { 0.0 },
                    Json::Str(s) => s.trim().parse::<f64>().ok()?,
                    other => other.num()?,
                };
                if !(out[i] >= 0.0 && out[i] <= 1.0) { return None; }
            }
            Some(out)
        }
        _ => None,
    }
}

/// One entry of the `parts` list: its `topo_shape` as a kernel handle, `color` and `material`.
#[derive(Debug, Clone)]
pub struct Part { pub shape: Option<i64>, pub color: Json, pub material: Option<String> }

/// What `_setup_render` takes besides the shape.
#[derive(Debug, Clone)]
pub struct Settings {
    pub width: i64,
    pub height: i64,
    pub msaa: i64,
    pub background: Option<[f64; 3]>,
    pub show_edges: bool,
    pub depth_prepass: bool,
    pub highlight: Option<i64>,
    pub section_cap: Option<i64>,
    /// validation_guidance.py `validation_markers`, with `radius` from validation.py `deflection_for_shape`.
    pub markers: Option<(Json, f64)>,
}

impl Settings {
    pub fn new(width: i64, height: i64) -> Settings {
        Settings { width, height, msaa: 0, background: None, show_edges: false, depth_prepass: false, highlight: None, section_cap: None, markers: None }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum View {
    Named(String),
    /// Azimuth and elevation in degrees.
    Angle(f64, f64),
}

/// The direction of `_set_view_orientation` for a pair of angles.
pub fn direction(azimuth: f64, elevation: f64) -> [f64; 3] {
    let (az, el) = (azimuth.to_radians(), elevation.to_radians());
    [-az.sin() * el.cos(), az.cos() * el.cos(), -el.sin()]
}

pub struct Camera { pub zoom: f64, pub focus: Option<[f64; 3]>, pub fit: bool, pub margin: Option<f64> }

impl Camera {
    pub fn fitted() -> Camera { Camera { zoom: 1.0, focus: None, fit: true, margin: None } }
}

pub struct Scene { id: i64, settings: Settings }

impl Drop for Scene {
    fn drop(&mut self) { let _ = ask("view_close", vec![("view", self.id.into())]); }
}

impl Scene {
    pub fn open(shape: i64, parts: &[Part], settings: Settings) -> Result<Scene, String> {
        let mut shown = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            let part_shape = match part.shape { Some(s) => s, None => continue };
            let rgb = parse_color(&part.color).unwrap_or(PALETTE[i % PALETTE.len()]);
            shown.push(json::obj(vec![("shape", part_shape.into()), ("color", point(rgb[0], rgb[1], rgb[2])),
                ("material", part.material.clone().into())]));
        }
        let mut request = json::obj(vec![
            ("shape", shape.into()), ("width", settings.width.into()), ("height", settings.height.into()), ("msaa", settings.msaa.into()),
            ("show_edges", settings.show_edges.into()), ("depth_prepass", settings.depth_prepass.into()), ("parts", Json::Arr(shown)),
        ]);
        if let Some(c) = settings.background { request.set("background", point(c[0], c[1], c[2])); }
        if let Some(h) = settings.highlight { request.set("highlight", h.into()); }
        if let Some(c) = settings.section_cap { request.set("cap", c.into()); }
        if let Some((markers, radius)) = &settings.markers { request.set("markers", markers.clone()); request.set("marker_radius", (*radius).into()); }
        let id = handle(&kernel::call("view_open", &request)?, "view")?;
        Ok(Scene { id, settings })
    }

    /// Points the camera from the state of a fresh view, then redraws.
    pub fn look(&self, view: &View, camera: &Camera) -> Result<(), String> { self.aim(view, camera, true) }

    /// `look` from the camera as the last call left it, as Python's loops over one view do.
    pub fn look_again(&self, view: &View, camera: &Camera) -> Result<(), String> { self.aim(view, camera, false) }

    fn aim(&self, view: &View, camera: &Camera, fresh: bool) -> Result<(), String> {
        let mut request = json::obj(vec![("view", self.id.into()), ("fit", camera.fit.into()), ("zoom", camera.zoom.into()), ("fresh", fresh.into())]);
        match view {
            View::Named(name) if name.as_str() == "lower_iso" => { let d = direction(-135.0, 25.0); request.set("direction", point(d[0], d[1], d[2])); }
            View::Named(name) => request.set("named", name.as_str().into()),
            View::Angle(az, el) => { let d = direction(*az, *el); request.set("direction", point(d[0], d[1], d[2])); }
        }
        if let Some(f) = camera.focus { request.set("focus", point(f[0], f[1], f[2])); }
        if let Some(m) = camera.margin { request.set("margin", m.into()); }
        kernel::call("view_look", &request).map(|_| ())
    }

    pub fn capture(&self) -> Result<Canvas, String> {
        let s = &self.settings;
        let answer = ask("view_capture", vec![("view", self.id.into()), ("width", s.width.into()), ("height", s.height.into()), ("msaa", s.msaa.into())])?;
        Ok(Canvas { id: handle(&answer, "image")?, width: s.width, height: s.height })
    }

    /// `view.Convert`: the pixel of a model point in the view as it is now.
    pub fn pixel_of(&self, at: &Json) -> Result<(i64, i64), String> {
        let answer = ask("view_pixel", vec![("view", self.id.into()), ("point", at.clone())])?;
        Ok((handle(&answer, "x")?, handle(&answer, "y")?))
    }

    /// `_capture`: the current view as a PNG, with its folder made.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        make_parent(path)?;
        self.capture()?.save(&paths::text(path))
    }
}

pub fn make_parent(path: &Path) -> Result<(), String> {
    match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() =>
            std::fs::create_dir_all(folder).map_err(|e| format!("cannot make {}: {}", paths::text(folder), e)),
        _ => Ok(()),
    }
}

/// `render_shape` and `render_shape_custom`.
pub fn render_shape(shape: i64, view: &View, path: &Path, parts: &[Part], settings: Settings, camera: &Camera) -> Result<(), String> {
    let scene = Scene::open(shape, parts, settings)?;
    scene.look(view, camera)?;
    scene.save(path)
}

/// `render_shape_batch`, with the images kept in memory.
pub fn render_batch(shape: i64, views: &[View], parts: &[Part], settings: Settings) -> Result<Vec<Canvas>, String> {
    let scene = Scene::open(shape, parts, settings)?;
    let mut images = Vec::new();
    for view in views {
        scene.look_again(view, &Camera::fitted())?;
        images.push(scene.capture()?);
    }
    Ok(images)
}

/// `render_views`: `NAME.png` in the folder for each named view, as {name: path}.
pub fn render_views(shape: i64, names: &[String], folder: &Path) -> Result<Json, String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("cannot make {}: {}", paths::text(folder), e))?;
    let scene = Scene::open(shape, &[], Settings::new(800, 600))?;
    let mut result = Json::Obj(Vec::new());
    for name in names {
        let path = folder.join(format!("{}.png", name));
        scene.look(&View::Named(name.clone()), &Camera::fitted())?;
        scene.save(&path)?;
        result.set(name, paths::text(&path).into());
    }
    Ok(result)
}

/// The per-part previews of `run`: an 800x600 iso view of each part, at `folder/ID.png`.
pub fn render_part_previews(parts: &[(String, Part)], folder: &Path) -> Result<(), String> {
    for (id, part) in parts {
        let shape = match part.shape { Some(s) => s, None => return Err(format!("part {} has no shape", id)) };
        render_shape(shape, &View::Named("iso".to_string()), &folder.join(format!("{}.png", id)), std::slice::from_ref(part),
            Settings::new(800, 600), &Camera::fitted())?;
    }
    Ok(())
}
