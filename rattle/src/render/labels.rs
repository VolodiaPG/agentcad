//! label_layout.py: where a region's number fits, and the drawing of the label.
use crate::canvas::{textbbox, Canvas, Rgb};

pub const REGION_PALETTE: [Rgb; 8] = [[230, 25, 75], [67, 99, 216], [60, 180, 75], [245, 130, 49], [145, 30, 180], [66, 212, 244],
    [240, 50, 230], [255, 225, 25]];

pub fn hex_color(c: Rgb) -> String { format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]) }

fn even(v: f64) -> i64 { v.round_ties_even() as i64 }

pub fn label_font_size(width: i64, height: i64) -> i64 { even(width.min(height) as f64 * 0.04).min(72).max(10) }

/// A true/false image, rows from the top.
#[derive(Clone)]
pub struct Mask { pub width: i64, pub height: i64, pub data: Vec<bool> }

impl Mask {
    pub fn new(width: i64, height: i64) -> Mask { Mask { width, height, data: vec![false; (width * height) as usize] } }
    pub fn get(&self, x: i64, y: i64) -> bool { self.data[(y * self.width + x) as usize] }
    pub fn set(&mut self, x: i64, y: i64, v: bool) { let at = (y * self.width + x) as usize; self.data[at] = v; }
    /// Marks [x0, x1) by [y0, y1), cut to the image.
    fn fill(&mut self, x0: i64, x1: i64, y0: i64, y1: i64) {
        for y in y0.max(0)..y1.min(self.height) { for x in x0.max(0)..x1.min(self.width) { self.set(x, y, true); } }
    }
    fn any(&self, x0: i64, y0: i64, w: i64, h: i64) -> bool {
        for y in y0..y0 + h { for x in x0..x0 + w { if self.get(x, y) { return true; } } }
        false
    }
    fn count(&self, x0: i64, y0: i64, w: i64, h: i64) -> i64 {
        let mut n = 0;
        for y in y0..y0 + h { for x in x0..x0 + w { if self.get(x, y) { n += 1; } } }
        n
    }
}

struct Table { width: i64, height: i64, data: Vec<i64> }

impl Table {
    fn of(mask: &Mask) -> Table {
        let (w, h) = (mask.width + 1, mask.height + 1);
        let mut data = vec![0i64; (w * h) as usize];
        for y in 1..h {
            let mut run = 0;
            for x in 1..w {
                run += mask.get(x - 1, y - 1) as i64;
                data[(y * w + x) as usize] = data[((y - 1) * w + x) as usize] + run;
            }
        }
        Table { width: mask.width, height: mask.height, data }
    }
    fn at(&self, x: i64, y: i64) -> i64 { self.data[(y * (self.width + 1) + x) as usize] }
    fn sum(&self, x: i64, y: i64, w: i64, h: i64) -> i64 { self.at(x + w, y + h) - self.at(x, y + h) - self.at(x + w, y) + self.at(x, y) }
    /// The top left corners of every w by h box that is wholly inside the mask, row by row.
    fn fitting(&self, w: i64, h: i64) -> Vec<(i64, i64)> {
        let mut out = Vec::new();
        if w < 1 || h < 1 || w > self.width || h > self.height { return out; }
        for y in 0..self.height - h + 1 { for x in 0..self.width - w + 1 { if self.sum(x, y, w, h) == w * h { out.push((x, y)); } } }
        out
    }
}

/// `_place_box`
fn place_box(mask: &Mask, w: i64, h: i64, max_clearance: i64, target: Option<(f64, f64)>) -> Option<(i64, i64)> {
    let table = Table::of(mask);
    if table.fitting(w, h).is_empty() { return None; }
    if let Some((tx, ty)) = target {
        let (x, y) = (even(tx - w as f64 / 2.0), even(ty - h as f64 / 2.0));
        if 0 <= x && x <= mask.width - w && 0 <= y && y <= mask.height - h && table.sum(x, y, w, h) == w * h { return Some((x, y)); }
    }
    let (mut low, mut high) = (0, max_clearance.max(0));
    while low < high {
        let mid = (low + high + 1) / 2;
        if table.fitting(w + 2 * mid, h + 2 * mid).is_empty() { high = mid - 1; } else { low = mid; }
    }
    let clearance = low;
    let (outer_w, outer_h) = (w + 2 * clearance, h + 2 * clearance);
    let (cx, cy) = match target {
        Some(t) => t,
        None => {
            let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
            for y in 0..mask.height { for x in 0..mask.width { if mask.get(x, y) { sx += x as f64; sy += y as f64; n += 1.0; } } }
            (sx / n, sy / n)
        }
    };
    let mut best: Option<(f64, i64, i64)> = None;
    for (x, y) in table.fitting(outer_w, outer_h) {
        let (dx, dy) = (x as f64 + outer_w as f64 / 2.0 - cx, y as f64 + outer_h as f64 / 2.0 - cy);
        let distance = dx * dx + dy * dy;
        if best.map(|b| distance < b.0).unwrap_or(true) { best = Some((distance, x, y)); }
    }
    best.map(|b| (b.1 + clearance, b.2 + clearance))
}

/// Label k (1-based) is `labels[y * width + x] == k`. The bounds (y0, y1, x0, x1) of each, as slice ends.
pub fn label_bounds(labels: &[i64], width: i64, count: usize) -> Vec<Option<(i64, i64, i64, i64)>> {
    let mut out: Vec<Option<(i64, i64, i64, i64)>> = vec![None; count];
    for (at, value) in labels.iter().enumerate() {
        if *value < 1 || *value > count as i64 { continue; }
        let (x, y) = (at as i64 % width, at as i64 / width);
        let slot = &mut out[(*value - 1) as usize];
        *slot = Some(match *slot {
            None => (y, y + 1, x, x + 1),
            Some((y0, y1, x0, x1)) => (y0.min(y), y1.max(y + 1), x0.min(x), x1.max(x + 1)),
        });
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fit { Labeled(i64, i64), TooSmall, Hidden }

/// `fit_labels`
pub fn fit_labels(labels: &[i64], width: i64, box_sizes: &[(i64, i64)], max_clearance: i64, targets: Option<&[Option<(f64, f64)>]>) -> Vec<Fit> {
    let bounds = label_bounds(labels, width, box_sizes.len());
    let mut results = Vec::new();
    for (i, (w, h)) in box_sizes.iter().enumerate() {
        let (y0, y1, x0, x1) = match bounds[i] { Some(b) => b, None => { results.push(Fit::Hidden); continue; } };
        let mut crop = Mask::new(x1 - x0, y1 - y0);
        for y in y0..y1 { for x in x0..x1 { crop.set(x - x0, y - y0, labels[(y * width + x) as usize] == i as i64 + 1); } }
        let target = targets.and_then(|t| t[i]).map(|(x, y)| (x - x0 as f64, y - y0 as f64));
        results.push(match place_box(&crop, *w, *h, max_clearance, target) {
            Some((x, y)) => Fit::Labeled(x + x0, y + y0),
            None => Fit::TooSmall,
        });
    }
    results
}

/// `leader_endpoint` (`_nearest_on_box`)
pub fn leader_endpoint(anchor: (f64, f64), position: (i64, i64), size: (i64, i64)) -> (f64, f64) {
    let (x, y) = position;
    (anchor.0.max(x as f64).min((x + size.0 - 1) as f64), anchor.1.max(y as f64).min((y + size.1 - 1) as f64))
}

fn length(a: (f64, f64), b: (f64, f64)) -> f64 { (b.0 - a.0).hypot(b.1 - a.1) }

/// `_segment_hits`
fn segment_hits(mask: &Mask, start: (f64, f64), end: (f64, f64)) -> i64 {
    let skip = 4.0;
    let long = length(start, end);
    if long <= skip { return 0; }
    let steps = (long / 2.0) as i64 + 1;
    let mut hits = 0;
    for k in 0..steps + 1 {
        let t = k as f64 / steps as f64;
        if t * long < skip { continue; }
        let (x, y) = (even(start.0 + (end.0 - start.0) * t), even(start.1 + (end.1 - start.1) * t));
        if x >= 0 && x < mask.width && y >= 0 && y < mask.height && mask.get(x, y) { hits += 1; }
    }
    hits
}

fn mark_segment(mask: &mut Mask, start: (f64, f64), end: (f64, f64), radius: i64) {
    let steps = (length(start, end) / 2.0) as i64 + 1;
    for k in 0..steps + 1 {
        let t = k as f64 / steps as f64;
        let (x, y) = (even(start.0 + (end.0 - start.0) * t), even(start.1 + (end.1 - start.1) * t));
        mask.fill(x - radius, x + radius + 1, y - radius, y + radius + 1);
    }
}

pub struct Leader { pub position: (i64, i64), pub clear: bool }

/// `place_leader_labels`, with its defaults `gap=4, angles=24, extra_rings=3`.
pub fn place_leader_labels(occupied: &Mask, anchors: &[(f64, f64)], box_sizes: &[(i64, i64)], blocked: &[(i64, i64, i64, i64)],
    away_from: Option<(f64, f64)>, prefer_angles: Option<&[f64]>) -> Vec<Leader> {
    let (gap, angles, extra_rings) = (4i64, 24i64, 3i64);
    let (width, height) = (occupied.width, occupied.height);
    let table = Table::of(occupied);
    let mut boxes = Mask::new(width, height);
    let mut lines = Mask::new(width, height);
    for (x, y, w, h) in blocked { boxes.fill(x - gap, x + w + gap, y - gap, y + h + gap); }
    let mut results = Vec::new();
    for (number, (anchor, (w, h))) in anchors.iter().zip(box_sizes).enumerate() {
        let (anchor, w, h) = (*anchor, *w, *h);
        let base = match (prefer_angles, away_from) {
            (Some(a), _) => a[number],
            (None, Some(from)) if anchor != from => (anchor.1 - from.1).atan2(anchor.0 - from.0),
            _ => -std::f64::consts::PI / 4.0,
        };
        let mut offsets = vec![0i64];
        for step in 1..angles / 2 + 1 { offsets.push(step); offsets.push(-step); }
        offsets.truncate(angles as usize);
        let unit: Vec<(f64, f64)> = offsets.iter().map(|k| {
            let angle = base + 2.0 * std::f64::consts::PI * *k as f64 / angles as f64;
            (angle.cos(), angle.sin())
        }).collect();
        let mut radius = w.max(h) as f64 / 2.0 + gap as f64 + 4.0;
        let step = (h as f64 / 2.0).max(4.0);
        let limit = (width as f64).hypot(height as f64);
        // (line crossings, ring, order, x, y) and (box crossings, on lines, overlap, ring, x, y)
        let mut clear: Option<[i64; 5]> = None;
        let mut fallback: Option<[i64; 6]> = None;
        let mut stop: Option<i64> = None;
        let mut ring = 0i64;
        while radius <= limit && stop.map(|s| ring <= s).unwrap_or(true) {
            for (order, (cos, sin)) in unit.iter().enumerate() {
                let x = even(anchor.0 + radius * cos - w as f64 / 2.0);
                let y = even(anchor.1 + radius * sin - h as f64 / 2.0);
                if x < 1 || y < 1 || x + w >= width || y + h >= height { continue; }
                if boxes.any(x, y, w, h) { continue; }
                let end = leader_endpoint(anchor, (x, y), (w, h));
                let crossings = segment_hits(&boxes, anchor, end);
                let overlap = table.sum(x, y, w, h);
                let on_lines = lines.count(x, y, w, h);
                if overlap == 0 && crossings == 0 && on_lines == 0 {
                    let key = [segment_hits(&lines, anchor, end), ring, order as i64, x, y];
                    if clear.map(|c| key < c).unwrap_or(true) { clear = Some(key); }
                    if stop.is_none() { stop = Some(ring + extra_rings); }
                    if key[0] == 0 { stop = stop.map(|s| s.min(ring)); }
                } else {
                    let key = [crossings, on_lines, overlap, ring, x, y];
                    if fallback.map(|f| key < f).unwrap_or(true) { fallback = Some(key); }
                }
            }
            radius += step;
            ring += 1;
        }
        let (x, y, is_clear) = match (clear, fallback) {
            (Some(c), _) => (c[3], c[4], true),
            (None, Some(f)) => (f[4], f[5], false),
            _ => ((anchor.0 - w as f64 / 2.0).max(0.0).min((width - w).max(0) as f64) as i64,
                  (anchor.1 - h as f64 / 2.0).max(0.0).min((height - h).max(0) as f64) as i64, false),
        };
        boxes.fill(x - gap, x + w + gap, y - gap, y + h + gap);
        mark_segment(&mut lines, anchor, leader_endpoint(anchor, (x, y), (w, h)), 1);
        results.push(Leader { position: (x, y), clear: is_clear });
    }
    results
}

/// `interior_point`: the deepest pixel of the mask.
pub fn interior_point(mask: &Mask) -> Option<(i64, i64)> {
    let (mut x0, mut x1, mut y0, mut y1) = (mask.width, -1, mask.height, -1);
    for y in 0..mask.height { for x in 0..mask.width { if mask.get(x, y) { x0 = x0.min(x); x1 = x1.max(x); y0 = y0.min(y); y1 = y1.max(y); } } }
    if x1 < 0 { return None; }
    let mut crop = Mask::new(x1 - x0 + 1, y1 - y0 + 1);
    for y in y0..y1 + 1 { for x in x0..x1 + 1 { crop.set(x - x0, y - y0, mask.get(x, y)); } }
    place_box(&crop, 1, 1, crop.width.max(crop.height), None).map(|(x, y)| (x + x0, y + y0))
}

/// `LabelStyle`
pub struct LabelStyle { pub font_size: i64, pub padding: i64, pub border: i64, pub radius: i64 }

impl LabelStyle {
    pub fn new(width: i64, height: i64, font_size: Option<i64>) -> LabelStyle {
        let size = font_size.filter(|s| *s != 0).unwrap_or_else(|| label_font_size(width, height));
        LabelStyle { font_size: size, padding: (size / 4).max(2), border: (size / 12).max(1), radius: (size / 4).max(2) }
    }
    pub fn box_size(&self, text: &str) -> Result<(i64, i64), String> {
        let b = textbbox(text, self.font_size)?;
        Ok((b[2] - b[0] + 2 * self.padding, b[3] - b[1] + 2 * self.padding))
    }
    pub fn draw(&self, image: &Canvas, text: &str, position: (i64, i64)) -> Result<(), String> {
        let b = textbbox(text, self.font_size)?;
        let (w, h) = self.box_size(text)?;
        let (x, y) = position;
        image.rounded([x, y, x + w - 1, y + h - 1], self.radius, self.border, [255, 255, 255], [25, 25, 25])?;
        image.text(x + self.padding - b[0], y + self.padding - b[1], text, self.font_size, [20, 20, 20])
    }
}
