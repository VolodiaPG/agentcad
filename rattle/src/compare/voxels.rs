//! `approximate_compare_solid_volumes`: occupied volumes sampled on a common voxel grid.
use crate::exact::round4;
use crate::Comparison;
use base::json::{self, Json};
use base::pyfmt;
use geom_base::{ask, int, list, Shape};
use std::collections::{BTreeMap, BTreeSet};
use voxels::Region;

const AXIS_CELLS: f64 = 96.0;
const MAX_CELLS: i64 = 250000;
const NEIGHBOURS: [[i64; 3]; 6] = [[-1, 0, 0], [1, 0, 0], [0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1]];

pub(crate) fn unavailable(code: &str, message: &str) -> Comparison {
    Comparison {
        data: json::obj(vec![("method", "approximate_voxel_volume".into()), ("status", "unavailable".into()),
            ("reason", json::obj(vec![("code", code.into()), ("message", message.into())]))]),
        shared: None, reference_only: None, candidate_only: None,
    }
}

struct Grid { origin: [f64; 3], cells: [i64; 3], resolution: f64 }

impl Grid {
    fn index(&self, at: [i64; 3]) -> usize { ((at[2] * self.cells[1] + at[1]) * self.cells[0] + at[0]) as usize }
    fn at(&self, index: usize) -> [i64; 3] {
        let i = index as i64;
        [i % self.cells[0], i / self.cells[0] % self.cells[1], i / (self.cells[0] * self.cells[1])]
    }
    fn holds(&self, cells: &[u8], region: Region, at: [i64; 3]) -> bool { (0..3).all(|i| at[i] >= 0 && at[i] < self.cells[i]) && region.has(cells[self.index(at)]) }
}

/// `_voxel_grid`
fn grid(reference: Shape, candidate: Shape, resolution: Option<f64>) -> Result<Grid, String> {
    let answer = kernel::call("compare_box", &json::obj(vec![("shapes", json::arr(vec![reference.0, candidate.0]))]))?;
    let bounds: Vec<f64> = list(&answer, "bounds").iter().filter_map(|v| v.num()).collect();
    if bounds.len() != 6 { return Err("The comparison inputs have no finite bounding box.".to_string()); }
    if !bounds.iter().all(|v| v.is_finite()) { return Err("The comparison inputs have a non-finite bounding box.".to_string()); }
    let spans = [bounds[3] - bounds[0], bounds[4] - bounds[1], bounds[5] - bounds[2]];
    let longest = f64::max(f64::max(spans[0], spans[1]), spans[2]);
    if longest <= 0.0 { return Err("The comparison inputs have no positive spatial extent.".to_string()); }
    let mut resolution = resolution.unwrap_or(longest / AXIS_CELLS);
    if !resolution.is_finite() || resolution <= 0.0 { return Err("Approximate resolution must be a positive finite number.".to_string()); }
    loop {
        let size = spans.map(|span| f64::max(1.0, (span / resolution).ceil()));
        let total = size[0] * size[1] * size[2];
        if total <= MAX_CELLS as f64 {
            return Ok(Grid { origin: [bounds[0], bounds[1], bounds[2]], cells: [size[0] as i64, size[1] as i64, size[2] as i64], resolution });
        }
        resolution *= f64::max((total / MAX_CELLS as f64).powf(1.0 / 3.0), 1.001);
    }
}

/// `_merge_grid_cells`: unit cells into rectangles (u_min, v_min, u_max, v_max). The set holds (v, u).
fn merge(mut cells: BTreeSet<(i64, i64)>) -> Vec<[i64; 4]> {
    let mut rectangles = Vec::new();
    while let Some(&(v, u)) = cells.iter().next() {
        let mut right = u + 1;
        while cells.contains(&(v, right)) { right += 1; }
        let mut top = v + 1;
        while (u..right).all(|x| cells.contains(&(top, x))) { top += 1; }
        for y in v..top { for x in u..right { cells.remove(&(y, x)); } }
        rectangles.push([u, v, right, top]);
    }
    rectangles
}

/// `_rectangle_corners`, in cell units.
fn corners(face: usize, plane: i64, [u0, v0, u1, v1]: [i64; 4]) -> [[i64; 3]; 4] {
    match face {
        0 => [[plane, u0, v0], [plane, u0, v1], [plane, u1, v1], [plane, u1, v0]],
        1 => [[plane, u0, v0], [plane, u1, v0], [plane, u1, v1], [plane, u0, v1]],
        2 => [[u0, plane, v0], [u1, plane, v0], [u1, plane, v1], [u0, plane, v1]],
        3 => [[u0, plane, v0], [u0, plane, v1], [u1, plane, v1], [u1, plane, v0]],
        4 => [[u0, v0, plane], [u0, v1, plane], [u1, v1, plane], [u1, v0, plane]],
        _ => [[u0, v0, plane], [u1, v0, plane], [u1, v1, plane], [u0, v1, plane]],
    }
}

/// `_voxel_surface_shape`
fn surface(grid: &Grid, cells: &[u8], region: Region) -> Result<Option<Shape>, String> {
    let mut exposed: BTreeMap<(usize, i64), BTreeSet<(i64, i64)>> = BTreeMap::new();
    for index in 0..cells.len() {
        if !region.has(cells[index]) { continue; }
        let at = grid.at(index);
        for (face, step) in NEIGHBOURS.iter().enumerate() {
            if grid.holds(cells, region, [at[0] + step[0], at[1] + step[1], at[2] + step[2]]) { continue; }
            let axis = face / 2;
            let plane = at[axis] + (face % 2) as i64;
            let (u, v) = match axis { 0 => (at[1], at[2]), 1 => (at[0], at[2]), _ => (at[0], at[1]) };
            exposed.entry((face, plane)).or_insert_with(BTreeSet::new).insert((v, u));
        }
    }
    if exposed.is_empty() { return Ok(None); }
    let mut quads = Vec::new();
    for ((face, plane), cells) in exposed {
        for rectangle in merge(cells) {
            for corner in corners(face, plane, rectangle) {
                for i in 0..3 { quads.push(Json::from(grid.origin[i] + corner[i] as f64 * grid.resolution)); }
            }
        }
    }
    let answer = kernel::call("compare_faces", &json::obj(vec![("quads", Json::Arr(quads))]))?;
    Ok(Some(Shape(int(&answer, "shape"))))
}

fn solid_count(shape: Shape) -> Result<usize, String> { Ok(list(&ask("compare_solids", shape, vec![])?, "solids").len()) }

fn sample(reference: Shape, candidate: Shape, resolution: Option<f64>) -> Result<(Grid, Vec<u8>, bool), String> {
    let grid = grid(reference, candidate, resolution)?;
    let (a, b) = (solid_count(reference)?, solid_count(candidate)?);
    if a == 0 || b == 0 { return Err("Both inputs must contain at least one closed solid.".to_string()); }
    let answer = kernel::call("compare_voxels", &json::obj(vec![
        ("reference", reference.0.into()), ("candidate", candidate.0.into()), ("origin", json::arr(grid.origin.to_vec())),
        ("dimensions", json::arr(grid.cells.to_vec())), ("resolution", grid.resolution.into()),
    ]))?;
    let cells: Vec<u8> = answer.get("cells").and_then(|c| c.str()).unwrap_or("").bytes().map(|b| b - b'0').collect();
    Ok((grid, cells, a > 1 || b > 1))
}

fn failed(why: &str) -> Comparison {
    let mut found = unavailable("approximate_comparison_failed", &format!("Could not sample approximate 3D occupancy: {}", why));
    found.data = json::obj(vec![
        ("method", "approximate_voxel_volume".into()),
        ("alignment", json::obj(vec![("mode", "source_frame".into()), ("transform_applied", false.into())])),
        ("units", json::obj(vec![("length", "mm".into()), ("volume", "mm^3".into())])),
        ("tolerance", json::obj(vec![("linear", 1e-7.into()), ("unit", "mm".into())])),
        ("status", "unavailable".into()),
        ("reason", found.data.get("reason").cloned().unwrap_or(Json::Null)),
    ]);
    found
}

pub fn compare(reference: Shape, candidate: Shape, resolution: Option<f64>) -> Result<Comparison, String> {
    let (grid, cells, compound) = match sample(reference, candidate, resolution) { Ok(found) => found, Err(why) => return Ok(failed(&why)) };
    let [nx, ny, nz] = grid.cells.map(|n| n as usize);
    let occupied = match voxels::Grid::new(&cells, nx, ny, nz) {
        Some(found) => found,
        None => return Ok(failed("The kernel returned no classification.")),
    };
    let regions = [("reference", Region::Reference), ("candidate", Region::Candidate), ("shared", Region::Shared),
        ("reference_only", Region::ReferenceOnly), ("candidate_only", Region::CandidateOnly), ("union", Region::Union)];
    let counts = regions.map(|(_, region)| occupied.count(region));
    let missing: Vec<&str> = [("reference", 0), ("candidate", 1)].iter().filter(|(_, i)| counts[*i] == 0).map(|(name, _)| *name).collect();
    let rounded_resolution = pyfmt::round(grid.resolution, 6);
    if !missing.is_empty() {
        let mut found = unavailable("approximate_resolution_insufficient",
            &format!("The voxel grid sampled no occupied cells for the {} input.", missing.join(" and ")));
        found.data.set("resolution_mm", rounded_resolution.into());
        found.data.set("suggestion", "Retry the saved-model diff with a smaller AGENTCAD_APPROX_RESOLUTION_MM value.".into());
        return Ok(found);
    }
    let cell = grid.resolution.powf(3.0);
    let volume: Vec<f64> = counts.iter().map(|c| *c as f64 * cell).collect();
    let named = |order: [usize; 6], value: &dyn Fn(usize) -> f64| Json::Obj(order.iter().map(|i| (regions[*i].0.to_string(), Json::from(round4(value(*i))))).collect());
    let boundary = |i: usize| occupied.surface(regions[i].1) as f64 * cell;
    let (reference_volume, candidate_volume, shared, union) = (volume[0], volume[1], volume[2], volume[5]);
    let ratio = |part: f64, whole: f64| Json::from(round4(if whole != 0.0 { part / whole } else { 0.0 }));
    let classification = if shared == 0.0 { "no_shared_volume" }
        else if volume[3] == 0.0 && volume[4] == 0.0 { "same_occupied_volume" }
        else { "partial_shared_volume" };
    let mut semantics = json::obj(vec![("measurement", "sampled_voxel_occupancy".into())]);
    if compound { semantics.set("compound_members", "Overlapping members are counted once.".into()); }
    let data = json::obj(vec![
        ("method", "approximate_voxel_volume".into()), ("accuracy", "approximate".into()), ("status", "success".into()),
        ("classification", classification.into()),
        ("alignment", json::obj(vec![("mode", "source_frame".into()), ("transform_applied", false.into())])),
        ("units", json::obj(vec![("length", "mm".into()), ("volume", "mm^3".into())])),
        ("resolution_mm", rounded_resolution.into()),
        ("grid", json::obj(vec![("dimensions", json::arr(grid.cells.to_vec())), ("sampled_cells", Json::Int(cells.len() as i64)),
            ("max_sampled_cells", Json::Int(MAX_CELLS)), ("sampling", "voxel_center_occupancy".into()),
            ("surface_tessellation_mm", pyfmt::round(grid.resolution / 4.0, 6).into())])),
        ("error_estimate", json::obj(vec![("method", "boundary_voxel_count".into()), ("unit", "mm^3".into()),
            ("absolute_volume", named([3, 4, 2, 0, 1, 5], &boundary)), ("is_strict_bound", false.into()),
            ("interpretation", "These are heuristic absolute errors for the named volume measurements, not additional measured volumes. Zero for an empty sampled region is not proof that sub-resolution features are absent.".into())])),
        ("volume_semantics", semantics),
        ("volumes", named([0, 1, 2, 3, 4, 5], &|i| volume[i])),
        ("ratios", json::obj(vec![("volume_iou", ratio(shared, union)), ("reference_coverage", ratio(shared, reference_volume)),
            ("candidate_coverage", ratio(shared, candidate_volume))])),
        ("meaning", json::obj(vec![("shared", "Approximate volume occupied by both models.".into()),
            ("reference_only", "Approximate volume occupied only by the reference.".into()),
            ("candidate_only", "Approximate volume occupied only by the candidate.".into())])),
        ("limitations", json::arr(vec![
            "Volumes come from voxel-center samples, not exact CAD Booleans.",
            "Input surfaces are tessellated at the reported grid surface tolerance before occupancy classification.",
            "The error estimate counts boundary voxels and is not a strict bound.",
            "Features thinner than the reported resolution may be missed.",
            "Requested resolution is coarsened when needed to keep the grid bounded.",
            "Models were compared at the positions stored in their files; no alignment was applied.",
        ])),
    ]);
    Ok(Comparison { data, shared: surface(&grid, &cells, Region::Shared)?, reference_only: surface(&grid, &cells, Region::ReferenceOnly)?,
        candidate_only: surface(&grid, &cells, Region::CandidateOnly)? })
}
