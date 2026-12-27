//! The composite preview and the comparison images of render.py.
use crate::canvas::{Canvas, Rgb};
use crate::scene::{render_batch, Part, Settings, View};
use crate::{ask, scene};
use base::json::{self, Json};
use base::pyfmt;
use std::path::Path;

const PAPER: Rgb = [245, 245, 245];
const INK: Rgb = [40, 40, 40];
const RULE: Rgb = [200, 200, 200];
const SHARED: Rgb = [210, 214, 220];
const REFERENCE_ONLY: Rgb = [0, 114, 178];
const CANDIDATE_ONLY: Rgb = [230, 159, 0];
const MAGENTA: Rgb = [255, 0, 255];

const LABELS: [&str; 4] = ["TOP", "BOTTOM", "UPPER ISO", "LOWER ISO"];

/// render.py `_COMPOSITE_VIEWS`
pub fn composite_views() -> Vec<View> {
    vec![View::Named("top".to_string()), View::Named("bottom".to_string()), View::Angle(45.0, -25.0), View::Angle(45.0, 25.0)]
}

fn compose_4view(images: &[Canvas], size: i64) -> Result<Canvas, String> {
    let (w, h, label_h) = (size, size, 30);
    let composite = Canvas::new(w * 2, (h + label_h) * 2, PAPER)?;
    let positions = [(0, 0), (w, 0), (0, h + label_h), (w, h + label_h)];
    for (image, (x, y)) in images.iter().zip(positions) { composite.paste(image, x, y + label_h)?; }
    for ((x, y), label) in positions.into_iter().zip(LABELS) { composite.text(x + 10, y + 4, label, 18, INK)?; }
    composite.line((w, 0), (w, (h + label_h) * 2), RULE, 1)?;
    composite.line((0, h + label_h), (w * 2, h + label_h), RULE, 1)?;
    Ok(composite)
}

fn composite_image(shape: i64, size: i64, parts: &[Part], show_edges: bool) -> Result<Canvas, String> {
    let mut settings = Settings::new(size, size);
    settings.show_edges = show_edges;
    compose_4view(&render_batch(shape, &composite_views(), parts, settings)?, size)
}

/// `render_composite_4view`: the preview of `run` and `import`.
pub fn render_composite_4view(shape: i64, path: &Path, size: i64, parts: &[Part], show_edges: bool) -> Result<(), String> {
    composite_image(shape, size, parts, show_edges)?.save(&base::paths::text(path))
}

/// `f"{v:,.{digits}f}"`
fn grouped(v: f64, digits: usize) -> String {
    let plain = pyfmt::fixed(v.abs(), digits);
    if !v.is_finite() { return if v.is_nan() { "nan".to_string() } else if v < 0.0 { "-inf".to_string() } else { "inf".to_string() }; }
    let (whole, fraction) = plain.split_once('.').unwrap_or((&plain, ""));
    let mut out = if v.is_sign_negative() { "-".to_string() } else { String::new() };
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 { out.push(','); }
        out.push(c);
    }
    if !fraction.is_empty() { out.push('.'); out.push_str(fraction); }
    out
}

/// `render_solid_comparison`: `shape` and `parts` show the shared and the one-sided volumes; `data` is the comparison.
pub fn render_solid_comparison(shape: i64, parts: &[Part], path: &Path, size: i64, data: &Json) -> Result<(), String> {
    let legend_h = 132;
    let source = composite_image(shape, size, parts, false)?;
    let output = Canvas::new(source.width, source.height + legend_h, PAPER)?;
    output.paste(&source, 0, legend_h)?;
    let approximate = data.get("accuracy").and_then(|a| a.str()) == Some("approximate");
    output.text(10, 8, if approximate { "APPROXIMATE VOXEL 3D VOLUME | NO ALIGNMENT APPLIED" } else { "SOURCE-FRAME 3D VOLUME | NO ALIGNMENT APPLIED" }, 18, INK)?;
    let unit = data.get("units").and_then(|u| u.get("volume")).and_then(|u| u.str()).unwrap_or("");
    let legend = [(SHARED, "SHARED 3D VOLUME", "shared"), (REFERENCE_ONLY, "REFERENCE-ONLY 3D VOLUME", "reference_only"),
        (CANDIDATE_ONLY, "CANDIDATE-ONLY 3D VOLUME", "candidate_only")];
    for (index, (fill, label, key)) in legend.into_iter().enumerate() {
        let volume = data.get("volumes").and_then(|v| v.get(key)).and_then(|v| v.num());
        let text = match volume {
            Some(v) if !unit.is_empty() => if approximate {
                format!("APPROX. {} | {} {}", label.replace(" 3D VOLUME", ""), grouped(v, 2), unit)
            } else {
                format!("{} | {} {}", label, grouped(v, 4), unit)
            },
            _ => label.to_string(),
        };
        let y = 40 + index as i64 * 30;
        output.rectangle([10, y + 1, 29, y + 20], Some(fill), None)?;
        output.text(38, y, &text, 18, INK)?;
    }
    output.save(&base::paths::text(path))
}

/// `ComparisonSourceViews`: four panels of each shape, and their silhouettes.
pub struct SourceViews {
    pub per_view_size: i64,
    pub reference: Vec<Canvas>,
    pub candidate: Vec<Canvas>,
    pub reference_masks: Vec<Canvas>,
    pub candidate_masks: Vec<Canvas>,
}

/// The panels on the display's gray, and the masks, from renders on magenta.
fn panels(shape: i64, size: i64, parts: &[Part]) -> Result<(Vec<Canvas>, Vec<Canvas>), String> {
    let mut settings = Settings::new(size, size);
    settings.background = Some([1.0, 0.0, 1.0]);
    settings.show_edges = true;
    let (mut shown, mut masks) = (Vec::new(), Vec::new());
    for image in render_batch(shape, &composite_views(), parts, settings)? {
        let mask = image.object_mask(MAGENTA, 8)?;
        let display = Canvas::new(size, size, [77, 77, 77])?;
        display.paste_masked(&image, &mask)?;
        shown.push(display);
        masks.push(mask);
    }
    Ok((shown, masks))
}

/// `render_comparison_source_views`
pub fn render_comparison_source_views(shape_a: i64, shape_b: i64, size: i64, parts_a: &[Part], parts_b: &[Part]) -> Result<SourceViews, String> {
    let (reference, reference_masks) = panels(shape_a, size, parts_a)?;
    let (candidate, candidate_masks) = panels(shape_b, size, parts_b)?;
    Ok(SourceViews { per_view_size: size, reference, candidate, reference_masks, candidate_masks })
}

const NOT_SHARED: &str = "Shared comparison source views do not match the requested size.";

/// `render_diff_side_by_side`: two composites. It returns the panels, which the overlay can reuse.
pub fn render_diff_side_by_side(shape_a: i64, shape_b: i64, label_a: &str, label_b: &str, path: &Path, width: i64, height: i64,
    parts_a: &[Part], parts_b: &[Part], source: Option<SourceViews>) -> Result<SourceViews, String> {
    let label_h = 36;
    let size = width.min(height).max(64);
    let views = match source { Some(v) => v, None => render_comparison_source_views(shape_a, shape_b, size, parts_a, parts_b)? };
    if views.per_view_size != size { return Err(NOT_SHARED.to_string()); }
    let a = compose_4view(&views.reference, size)?;
    let b = compose_4view(&views.candidate, size)?;
    let (w, h) = (a.width + b.width, a.height.max(b.height) + label_h);
    let composite = Canvas::new(w, h, PAPER)?;
    composite.paste(&a, 0, label_h)?;
    composite.paste(&b, a.width, label_h)?;
    composite.text(12, 5, &format!("A (previous) · {}", label_a), 20, INK)?;
    composite.text(a.width + 12, 5, &format!("B (current) · {}", label_b), 20, INK)?;
    composite.line((a.width, 0), (a.width, h), [180, 180, 180], 1)?;
    composite.save(&base::paths::text(path))?;
    Ok(views)
}

/// `_projected_shape_extent`
fn projected_extent(shape: i64, view: &View) -> Result<f64, String> {
    let answer = ask("bounds", vec![("shape", shape.into()), ("optimal", true.into())])?;
    let of = |key: &str| -> Vec<f64> { answer.get(key).map(|v| v.items().iter().filter_map(|n| n.num()).collect()).unwrap_or_default() };
    let (low, high) = (of("low"), of("high"));
    if low.len() != 3 || high.len() != 3 { return Err("Bnd_Box is void".to_string()); }
    let size = [high[0] - low[0], high[1] - low[1], high[2] - low[2]];
    let (azimuth, elevation) = match view { View::Named(_) => return Ok(size[0].max(size[1])), View::Angle(a, e) => (*a, *e) };
    let d = scene::direction(azimuth, elevation);
    let right = [d[1], -d[0], 0.0];
    let length = right[0].hypot(right[1]);
    let right = [right[0] / length, right[1] / length, 0.0];
    let up = [right[1] * d[2], -right[0] * d[2], right[0] * d[1] - right[1] * d[0]];
    let half = [size[0] / 2.0, size[1] / 2.0, size[2] / 2.0];
    let span = |axis: [f64; 3]| {
        let (mut least, mut most) = (f64::INFINITY, f64::NEG_INFINITY);
        for x in [-half[0], half[0]] { for y in [-half[1], half[1]] { for z in [-half[2], half[2]] {
            let v = x * axis[0] + y * axis[1] + z * axis[2];
            least = least.min(v);
            most = most.max(v);
        } } }
        most - least
    };
    Ok(span(right).max(span(up)))
}

/// `_scale_image_about_center`. `background` None takes the image's first pixel.
fn scale_about_center(image: &Canvas, scale: f64, background: Option<i64>) -> Result<Canvas, String> {
    if scale >= 0.999 { return image.copy(); }
    let w = ((image.width as f64 * scale).round_ties_even() as i64).max(1);
    let h = ((image.height as f64 * scale).round_ties_even() as i64).max(1);
    let small = image.resized(w, h)?;
    let framed = match background {
        Some(v) => Canvas::gray(image.width, image.height, v)?,
        None => { let p = image.pixel(0, 0)?; Canvas::new(image.width, image.height, [p[0], p[1], p[2]])? }
    };
    framed.paste(&small, (image.width - w) / 2, (image.height - h) / 2)?;
    Ok(framed)
}

struct Stats { shared: i64, union: i64, removed: i64, added: i64 }

/// `_semantic_diff_panel`
fn difference_panel(a: &Canvas, b: &Canvas, mask_a: &Canvas, mask_b: &Canvas) -> Result<(Canvas, Stats), String> {
    let shared = mask_a.chop(mask_b, "multiply")?;
    let removed = mask_a.chop(mask_b, "subtract")?;
    let added = mask_b.chop(mask_a, "subtract")?;
    let union = mask_a.chop(mask_b, "lighter")?;
    let edge_a = a.edge_mask(mask_a)?;
    let edge_b = b.edge_mask(mask_b)?;
    let panel = Canvas::new(a.width, a.height, [255, 255, 255])?;
    panel.fill_masked(SHARED, &shared)?;
    panel.fill_masked(REFERENCE_ONLY, &removed)?;
    panel.fill_masked(CANDIDATE_ONLY, &added)?;
    panel.fill_masked([0, 62, 105], &edge_a.chop(&edge_b, "subtract")?)?;
    panel.fill_masked([145, 82, 0], &edge_b.chop(&edge_a, "subtract")?)?;
    panel.fill_masked([55, 65, 81], &edge_a.chop(&edge_b, "multiply")?)?;
    let stats = Stats { shared: shared.count()?, union: union.count()?, removed: removed.count()?, added: added.count()? };
    Ok((panel, stats))
}

fn fraction(part: i64, whole: i64) -> f64 { pyfmt::round(part as f64 / if whole == 0 { 1.0 } else { whole as f64 }, 4) }

/// `render_diff_overlay`: four difference maps, and what they measure.
pub fn render_diff_overlay(shape_a: i64, shape_b: i64, label_a: &str, label_b: &str, path: &Path, width: i64, height: i64,
    parts_a: &[Part], parts_b: &[Part], source: Option<&SourceViews>) -> Result<Json, String> {
    let size = (width.min(height).div_euclid(2)).max(64);
    let (label_h, legend_h) = (34, 108);
    let made;
    let views = match source {
        Some(v) => v,
        None => { made = render_comparison_source_views(shape_a, shape_b, size, parts_a, parts_b)?; &made }
    };
    if views.per_view_size != size { return Err(NOT_SHARED.to_string()); }
    let (mut panels, mut stats) = (Vec::new(), Vec::new());
    for (i, spec) in composite_views().iter().enumerate() {
        let (extent_a, extent_b) = (projected_extent(shape_a, spec)?, projected_extent(shape_b, spec)?);
        let common = extent_a.max(extent_b);
        let (scale_a, scale_b) = if common <= 0.0 { (1.0, 1.0) } else { (extent_a / common, extent_b / common) };
        let a = scale_about_center(&views.reference[i], scale_a, None)?;
        let b = scale_about_center(&views.candidate[i], scale_b, None)?;
        let mask_a = scale_about_center(&views.reference_masks[i], scale_a, Some(0))?.threshold(127)?;
        let mask_b = scale_about_center(&views.candidate_masks[i], scale_b, Some(0))?.threshold(127)?;
        let (panel, found) = difference_panel(&a, &b, &mask_a, &mask_b)?;
        panels.push(panel);
        stats.push(found);
    }
    let stride = size + label_h;
    let composite = Canvas::new(size * 2, legend_h + stride * 2, PAPER)?;
    let positions = [(0, legend_h), (size, legend_h), (0, legend_h + stride), (size, legend_h + stride)];
    for (panel, (x, y)) in panels.iter().zip(positions) { composite.paste(panel, x, y + label_h)?; }
    composite.rectangle([10, 9, 29, 28], Some(SHARED), None)?;
    composite.text(38, 8, "COINCIDENT PROJECTED PIXELS", 18, INK)?;
    composite.rectangle([10, 41, 29, 60], Some(REFERENCE_ONLY), None)?;
    composite.text(38, 40, &format!("REFERENCE-ONLY PROJECTION | A (previous) | {}", label_a), 18, INK)?;
    composite.rectangle([10, 73, 29, 92], Some(CANDIDATE_ONLY), None)?;
    composite.text(38, 72, &format!("CANDIDATE-ONLY PROJECTION | B (current) | {}", label_b), 18, INK)?;
    for (i, (x, y)) in positions.into_iter().enumerate() {
        let overlap = (fraction(stats[i].shared, stats[i].union) * 100.0).round_ties_even() as i64;
        composite.text(x + 10, y + 5, &format!("{} | SILHOUETTE OVERLAP {}%", LABELS[i], overlap), 18, INK)?;
    }
    composite.line((size, legend_h), (size, composite.height), RULE, 1)?;
    composite.line((0, legend_h + stride), (composite.width, legend_h + stride), RULE, 1)?;
    composite.save(&base::paths::text(path))?;

    let ratio = fraction(stats.iter().map(|s| s.shared).sum::<i64>(), stats.iter().map(|s| s.union).sum::<i64>());
    let views_out: Vec<Json> = stats.iter().zip(LABELS).map(|(s, label)| json::obj(vec![
        ("view", label.to_lowercase().replace(" ", "_").replace("-", "_").into()),
        ("coincident_fraction_of_union", fraction(s.shared, s.union).into()),
        ("reference_only_fraction_of_union", fraction(s.removed, s.union).into()),
        ("candidate_only_fraction_of_union", fraction(s.added, s.union).into()),
    ])).collect();
    Ok(json::obj(vec![
        ("method", "four_view_image_mask".into()), ("scope", "2d_projected_pixels".into()),
        ("alignment", json::obj(vec![("mode", "bounding_box_center".into()), ("rotation", "preserved".into()), ("relative_scale", "preserved".into())])),
        ("score", json::obj(vec![
            ("metric", "projection_intersection_over_union".into()), ("value", ratio.into()),
            ("classification", if ratio >= 0.8 { "high" } else if ratio >= 0.5 { "moderate" } else { "low" }.into()),
            ("aggregation", "foreground_union_pixel_weighted_across_views".into()),
        ])),
        ("meaning", "Visual silhouette overlap across four rendered viewpoints; not shared physical volume or model correctness.".into()),
        ("limitations", json::arr(vec!["Does not establish shared 3D geometry.", "Does not identify physical material additions or removals."])),
        ("views", Json::Arr(views_out)),
    ]))
}
