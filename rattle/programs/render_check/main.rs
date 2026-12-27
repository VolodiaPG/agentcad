//! Calls the public functions of `render` with a JSON job, for programs/render/check_api.py.
use base::json::{self, Json};
use render::scene::{render_part_previews, Part};
use render::{compose, labels, parts, section, sheet};
use std::path::Path;

fn text(job: &Json, key: &str) -> String { job.get(key).and_then(|v| v.str()).unwrap_or("").to_string() }

fn run(job: &Json) -> Result<Json, String> {
    let load = |key: &str| render::load_cad_shape(Path::new(&text(job, key)));
    let out = text(job, "out");
    let listed = |key: &str, shape: i64| -> Result<Vec<Part>, String> {
        match job.get(key) {
            Some(meta) => Ok(parts::saved_render_parts(shape, meta)?.ok_or("parts were not matched")?),
            None => Ok(Vec::new()),
        }
    };
    let what = text(job, "what");
    match what.as_str() {
        "composite" => {
            let a = load("a")?;
            compose::render_composite_4view(a, Path::new(&out), 512, &listed("parts_a", a)?, true)?;
            Ok(Json::Null)
        }
        "parts" => {
            let a = load("a")?;
            let found = listed("parts_a", a)?;
            let named: Vec<(String, Part)> = found.into_iter().enumerate().map(|(i, p)| (format!("part{}", i), p)).collect();
            render_part_previews(&named, Path::new(&out))?;
            Ok(Json::Null)
        }
        "diff" => {
            let (a, b) = (load("a")?, load("b")?);
            let (pa, pb) = (listed("parts_a", a)?, listed("parts_b", b)?);
            let side = format!("{}/side.png", out);
            let views = compose::render_diff_side_by_side(a, b, "v1_first · é", "v2_second", Path::new(&side), 512, 512, &pa, &pb, None)?;
            let shared = compose::render_diff_overlay(a, b, "v1_first", "v2_second", Path::new(&format!("{}/shared.png", out)), 1024, 1024, &pa, &pb, Some(&views))?;
            let alone = compose::render_diff_overlay(a, b, "v1_first", "v2_second", Path::new(&format!("{}/alone.png", out)), 700, 700, &pa, &pb, None)?;
            Ok(json::obj(vec![("shared", shared), ("alone", alone)]))
        }
        "solid" => {
            let a = load("a")?;
            let data = job.get("data").cloned().unwrap_or(Json::Null);
            compose::render_solid_comparison(a, &listed("parts_a", a)?, Path::new(&out), 512, &data)?;
            Ok(Json::Null)
        }
        "sheet" => {
            let a = load("a")?;
            let target = if job.get("b").is_some() { Some(load("b")?) } else { None };
            let annotations = job.get("annotations").cloned().unwrap_or(Json::Arr(Vec::new()));
            let bounds = sheet::bounds(a)?;
            let size = bounds.get("dimensions").cloned().unwrap_or(Json::Null);
            let projections = sheet::render_geometry_sheet(a, Path::new(&out), &annotations, &size, "MODEL v1", target)?;
            Ok(json::obj(vec![("projections", projections), ("bounds", bounds), ("anchor", sheet::anchor(a)?)]))
        }
        "section" => {
            let a = load("a")?;
            let meta = job.get("parts_a").cloned();
            let found = match &meta { Some(m) => parts::saved_render_parts(a, m)?, None => None };
            let axis = text(job, "axis").chars().next().unwrap_or('x');
            let cut = section::cut_shape_by_section(a, axis, job.get("offset").and_then(|v| v.num()), false, found)?;
            Ok(json::obj(vec![("metadata", cut.metadata), ("parts", cut.parts.map(|p| p.len()).into()),
                ("evidence", section::analyze_cavity_evidence(a)?)]))
        }
        "labels" => {
            let ints = |key: &str| -> Vec<i64> { job.get(key).map(|v| v.items().iter().filter_map(|x| x.int()).collect()).unwrap_or_default() };
            let (width, height) = (ints("size")[0], ints("size")[1]);
            let map = ints("labels");
            let style = labels::LabelStyle::new(width, height, None);
            let count = ints("count")[0];
            let mut sizes = Vec::new();
            for k in 1..count + 1 { sizes.push(style.box_size(&k.to_string())?); }
            let fits = labels::fit_labels(&map, width, &sizes, style.padding * 3, None);
            let mut occupied = labels::Mask::new(width, height);
            for (i, v) in map.iter().enumerate() { occupied.data[i] = *v != 0; }
            let canvas = render::Canvas::new(width, height, [200, 200, 200])?;
            let (mut anchors, mut boxes, mut blocked, mut inside) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for (i, fit) in fits.iter().enumerate() {
                match fit {
                    labels::Fit::Labeled(x, y) => {
                        inside.push(json::arr(vec![*x, *y]));
                        blocked.push((*x, *y, sizes[i].0, sizes[i].1));
                        style.draw(&canvas, &(i + 1).to_string(), (*x, *y))?;
                    }
                    other => {
                        inside.push(if *other == labels::Fit::Hidden { "hidden".into() } else { "too_small".into() });
                        let mut mask = labels::Mask::new(width, height);
                        for (at, v) in map.iter().enumerate() { mask.data[at] = *v == i as i64 + 1; }
                        if let Some((x, y)) = labels::interior_point(&mask) { anchors.push((x as f64, y as f64)); boxes.push(sizes[i]); }
                    }
                }
            }
            let leaders = labels::place_leader_labels(&occupied, &anchors, &boxes, &blocked, Some((width as f64 / 2.0, height as f64 / 2.0)), None);
            let outside: Vec<Json> = leaders.iter().map(|l| json::arr(vec![json::arr(vec![l.position.0, l.position.1]), l.clear.into()])).collect();
            canvas.save(&out)?;
            Ok(json::obj(vec![("sizes", Json::Arr(sizes.iter().map(|s| json::arr(vec![s.0, s.1])).collect())), ("inside", Json::Arr(inside)),
                ("outside", Json::Arr(outside))]))
        }
        _ => Err(format!("no job {}", what)),
    }
}

fn main() {
    let path = std::env::args().nth(1).unwrap_or_default();
    let job = std::fs::read_to_string(&path).ok().and_then(|t| json::parse(&t).ok()).unwrap_or(Json::Null);
    let answer = match run(&job) {
        Ok(result) => json::obj(vec![("result", result)]),
        Err(message) => json::obj(vec![("error", message.into())]),
    };
    println!("{}", answer.dumps());
}
