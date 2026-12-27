//! An image that lives in the kernel. Sizes and pixels are Pillow's.
use crate::{ask, handle};
use base::json::{self, Json};

pub type Rgb = [i64; 3];

fn color(c: Rgb) -> Json { json::arr(vec![c[0], c[1], c[2]]) }

pub struct Canvas { pub id: i64, pub width: i64, pub height: i64 }

impl Drop for Canvas {
    fn drop(&mut self) { let _ = ask("view_free", vec![("image", self.id.into())]); }
}

impl Canvas {
    fn made(answer: Json, width: i64, height: i64) -> Result<Canvas, String> {
        Ok(Canvas { id: handle(&answer, "image")?, width, height })
    }
    pub fn new(width: i64, height: i64, fill: Rgb) -> Result<Canvas, String> {
        Canvas::made(ask("view_new", vec![("w", width.into()), ("h", height.into()), ("color", color(fill))])?, width, height)
    }
    pub fn gray(width: i64, height: i64, value: i64) -> Result<Canvas, String> {
        Canvas::made(ask("view_new", vec![("w", width.into()), ("h", height.into()), ("color", value.into())])?, width, height)
    }
    pub fn pixel(&self, x: i64, y: i64) -> Result<Vec<i64>, String> {
        let answer = ask("view_pixel_color", vec![("image", self.id.into()), ("x", x.into()), ("y", y.into())])?;
        Ok(answer.get("color").map(|c| c.items().iter().filter_map(|v| v.int()).collect()).unwrap_or_default())
    }
    pub fn paste(&self, source: &Canvas, x: i64, y: i64) -> Result<(), String> {
        ask("view_paste", vec![("dst", self.id.into()), ("src", source.id.into()), ("x", x.into()), ("y", y.into())]).map(|_| ())
    }
    pub fn paste_masked(&self, source: &Canvas, mask: &Canvas) -> Result<(), String> {
        ask("view_paste", vec![("dst", self.id.into()), ("src", source.id.into()), ("mask", mask.id.into())]).map(|_| ())
    }
    pub fn fill_masked(&self, fill: Rgb, mask: &Canvas) -> Result<(), String> {
        ask("view_paste", vec![("dst", self.id.into()), ("color", color(fill)), ("mask", mask.id.into())]).map(|_| ())
    }
    /// `image.resize((width, height), Image.Resampling.LANCZOS)`
    pub fn resized(&self, width: i64, height: i64) -> Result<Canvas, String> {
        Canvas::made(ask("view_resize", vec![("image", self.id.into()), ("w", width.into()), ("h", height.into())])?, width, height)
    }
    pub fn copy(&self) -> Result<Canvas, String> { self.resized(self.width, self.height) }
    pub fn text(&self, x: i64, y: i64, text: &str, size: i64, fill: Rgb) -> Result<(), String> {
        ask("view_text", vec![("image", self.id.into()), ("x", x.into()), ("y", y.into()), ("text", text.into()), ("size", size.into()),
            ("color", color(fill))]).map(|_| ())
    }
    pub fn line(&self, from: (i64, i64), to: (i64, i64), fill: Rgb, width: i64) -> Result<(), String> {
        ask("view_line", vec![("image", self.id.into()), ("from", json::arr(vec![from.0, from.1])), ("to", json::arr(vec![to.0, to.1])),
            ("color", color(fill)), ("width", width.into())]).map(|_| ())
    }
    /// `draw.rectangle`: both corners are inside.
    pub fn rectangle(&self, corners: [i64; 4], fill: Option<Rgb>, outline: Option<Rgb>) -> Result<(), String> {
        let mut request = json::obj(vec![("image", self.id.into()), ("box", json::arr(corners.to_vec()))]);
        if let Some(c) = fill { request.set("fill", color(c)); }
        if let Some(c) = outline { request.set("outline", color(c)); }
        kernel::call("view_rect", &request).map(|_| ())
    }
    /// A filled circle of radius 3.
    pub fn dot(&self, x: i64, y: i64, fill: Rgb) -> Result<(), String> {
        ask("view_dot", vec![("image", self.id.into()), ("x", x.into()), ("y", y.into()), ("color", color(fill))]).map(|_| ())
    }
    /// `draw.rounded_rectangle`, for the radii and outline widths of a `LabelStyle`.
    pub fn rounded(&self, corners: [i64; 4], radius: i64, width: i64, fill: Rgb, outline: Rgb) -> Result<(), String> {
        ask("view_rounded", vec![("image", self.id.into()), ("box", json::arr(corners.to_vec())), ("radius", radius.into()),
            ("width", width.into()), ("fill", color(fill)), ("outline", color(outline))]).map(|_| ())
    }
    pub fn object_mask(&self, background: Rgb, threshold: i64) -> Result<Canvas, String> {
        Canvas::made(ask("view_object_mask", vec![("image", self.id.into()), ("background", color(background)),
            ("threshold", threshold.into())])?, self.width, self.height)
    }
    pub fn threshold(&self, above: i64) -> Result<Canvas, String> {
        Canvas::made(ask("view_threshold", vec![("image", self.id.into()), ("threshold", above.into())])?, self.width, self.height)
    }
    /// ImageChops: "multiply", "subtract" or "lighter".
    pub fn chop(&self, other: &Canvas, kind: &str) -> Result<Canvas, String> {
        Canvas::made(ask("view_chop", vec![("a", self.id.into()), ("b", other.id.into()), ("kind", kind.into())])?, self.width, self.height)
    }
    pub fn edge_mask(&self, object: &Canvas) -> Result<Canvas, String> {
        Canvas::made(ask("view_edge_mask", vec![("image", self.id.into()), ("mask", object.id.into())])?, self.width, self.height)
    }
    /// The number of pixels that are 255.
    pub fn count(&self) -> Result<i64, String> { handle(&ask("view_count", vec![("image", self.id.into())])?, "count") }
    pub fn save(&self, path: &str) -> Result<(), String> {
        ask("view_save", vec![("image", self.id.into()), ("path", path.into())]).map(|_| ())
    }
}

/// `draw.textbbox((0, 0), text)`: left, top, right, bottom.
pub fn textbbox(text: &str, size: i64) -> Result<[i64; 4], String> {
    let answer = ask("view_textbbox", vec![("text", text.into()), ("size", size.into())])?;
    let v: Vec<i64> = answer.get("box").map(|b| b.items().iter().filter_map(|x| x.int()).collect()).unwrap_or_default();
    if v.len() == 4 { Ok([v[0], v[1], v[2], v[3]]) } else { Err("the geometry kernel gave no text box".to_string()) }
}
