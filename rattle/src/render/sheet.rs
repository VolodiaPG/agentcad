//! `render_geometry_sheet` and the parts of geometry_images.py that need no saved manifest.
use crate::canvas::{textbbox, Canvas, Rgb};
use crate::scene::{Camera, Scene, Settings, View};
use crate::{ask, handle, point};
use base::json::{self, Json};
use base::pyfmt;
use std::path::Path;

pub const IMAGE_REVISION: &str = "geometry-image-v5";
pub const IMAGE_SIZE: i64 = 1024;
pub const IMAGE_VIEWS: [&str; 4] = ["iso", "top", "front", "right"];

/// topo_ids.py `_bbox`: without triangulation, to 4 places.
pub fn tight_box(shape: i64) -> Result<[[f64; 2]; 3], String> {
    ask("view_clean", vec![("shape", shape.into())])?;
    let answer = ask("bounds", vec![("shape", shape.into()), ("optimal", true.into())])?;
    let of = |key: &str, i: usize| answer.get(key).and_then(|v| v.items().get(i)).and_then(|n| n.num()).ok_or_else(|| "Bnd_Box is void".to_string());
    let mut out = [[0.0; 2]; 3];
    for i in 0..3 { out[i] = [pyfmt::round(of("low", i)?, 4), pyfmt::round(of("high", i)?, 4)]; }
    Ok(out)
}

/// geometry_images.py `_bounds`: {bbox, dimensions}.
pub fn bounds(shape: i64) -> Result<Json, String> {
    let b = tight_box(shape)?;
    let pair = |i: usize| json::arr(vec![b[i][0], b[i][1]]);
    let size = |i: usize| Json::Float(pyfmt::round(b[i][1] - b[i][0], 6));
    Ok(json::obj(vec![
        ("bbox", json::obj(vec![("x", pair(0)), ("y", pair(1)), ("z", pair(2))])),
        ("dimensions", json::obj(vec![("x", size(0)), ("y", size(1)), ("z", size(2))])),
    ]))
}

/// geometry_images.py `_anchor`: a point of the target near the middle of its box.
pub fn anchor(shape: i64) -> Result<Json, String> {
    let b = tight_box(shape)?;
    let center = point((b[0][0] + b[0][1]) / 2.0, (b[1][0] + b[1][1]) / 2.0, (b[2][0] + b[2][1]) / 2.0);
    let answer = ask("view_nearest", vec![("shape", shape.into()), ("point", center)])?;
    answer.get("point").cloned().ok_or_else(|| "Cannot locate a point on the requested image target.".to_string())
}

/// What `_geometry_image` returns: the saved result without its projections, and the two paths.
pub fn image_response(result: &Json, png: &str, metadata: &str) -> Json {
    let mut out = result.clone();
    out.remove("projections");
    out.set("png", png.into());
    out.set("metadata", metadata.into());
    out
}

/// `render_geometry_sheet`. `annotations` is [{id, point}], `dimensions` is {x, y, z}. It returns the projections.
pub fn render_geometry_sheet(shape: i64, path: &Path, annotations: &Json, dimensions: &Json, title: &str, target: Option<i64>) -> Result<Json, String> {
    const INK: Rgb = [25, 25, 25];
    const BROWN: Rgb = [150, 65, 0];
    let (width, height, header, label_h) = (512, 452, 88, 24);
    let output = Canvas::new(1024, 1024, [245, 245, 245])?;
    output.text(16, 10, title, 21, INK)?;
    let of = |key: &str| pyfmt::general(dimensions.get(key).and_then(|v| v.num()).unwrap_or(0.0));
    output.text(16, 40, &format!("X {}  Y {}  Z {} mm | assembly coordinates", of("x"), of("y"), of("z")), 15, INK)?;
    output.text(16, 64, if target.is_some() { "ORANGE: target shown through model" } else {
        "ID leaders point to target geometry; labels are a sample for overall views" }, 15, INK)?;
    let mut settings = Settings::new(width, height - label_h);
    settings.background = Some([0.9, 0.91, 0.93]);
    settings.show_edges = true;
    settings.highlight = target;
    settings.depth_prepass = true;
    let scene = Scene::open(shape, &[], settings)?;
    let mut projections = Vec::new();
    for (i, name) in IMAGE_VIEWS.into_iter().enumerate() {
        scene.look_again(&View::Named(name.to_string()), &Camera { zoom: 1.0, focus: None, fit: true, margin: Some(0.18) })?;
        let (x0, y0) = ((i as i64 % 2) * width, header + (i as i64 / 2) * height);
        output.text(x0 + 12, y0 + 3, &name.to_uppercase(), 15, INK)?;
        output.paste(&scene.capture()?, x0, y0 + label_h)?;
        for (j, annotation) in annotations.items().iter().enumerate() {
            let at = annotation.get("point").cloned().unwrap_or(Json::Null);
            let (px, py) = scene.pixel_of(&at)?;
            let end = (x0 + px, y0 + label_h + py);
            let label = annotation.get("id").and_then(|v| v.str()).unwrap_or("").to_string();
            let text_w = textbbox(&label, 15)?[2] + 10;
            let right = px * 2 >= width;
            let lx = if right { x0 + width - text_w - 6 } else { x0 + 6 };
            let ly = y0 + label_h + 8 + j as i64 * 25;
            output.line((if right { lx } else { lx + text_w }, ly + 10), end, BROWN, 2)?;
            output.dot(end.0, end.1, [230, 95, 0])?;
            output.rectangle([lx, ly, lx + text_w, ly + 21], Some([255, 255, 255]), Some(BROWN))?;
            output.text(lx + 4, ly + 2, &label, 15, [70, 35, 0])?;
            projections.push(json::obj(vec![("id", label.into()), ("view", name.into()), ("point", at),
                ("pixel", json::arr(vec![end.0, end.1])), ("label_box", json::arr(vec![lx, ly, lx + text_w, ly + 21]))]));
        }
        output.line((x0, y0), (x0, y0 + height), [180, 180, 180], 1)?;
    }
    output.text(16, 999, "Next: agentcad inspect FILE --id ID --image | Inventory: geometry_manifest.json", 13, INK)?;
    output.save(&base::paths::text(path))?;
    Ok(Json::Arr(projections))
}
