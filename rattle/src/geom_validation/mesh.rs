//! The mesh manifold check: tessellate, stitch by shared topology, check the closed-manifold rules.
use base::json::{self, Json};
use base::pyfmt;
use geom_base::{ask, list, round4, sum, xyz4, Shape};
use std::collections::{HashMap, HashSet};

unsafe extern "C" { fn memcpy(to: *mut u8, from: *const u8, size: usize) -> *mut u8; }

pub const DEFLECTION_LADDER: [i64; 4] = [1, 4, 16, 32];
pub const MAX_TRIANGLES: i64 = 1_000_000;

// Plain vectors, not maps: these loops run once for every triangle of a mesh.
/// A map from two numbers to one. The library's HashMap is slow without optimization.
pub struct Table { slots: Vec<usize>, keys: Vec<(u64, u64)>, pub values: Vec<usize> }
impl Table {
    pub fn new() -> Table { Table { slots: vec![0; 1024], keys: Vec::new(), values: Vec::new() } }
    fn slot(&self, a: u64, b: u64) -> usize {
        let mut h = (a ^ b.rotate_left(29)).wrapping_mul(0x9E3779B97F4A7C15);
        h ^= h >> 32;
        let mask = self.slots.len() - 1;
        let mut at = h as usize & mask;
        loop {
            let entry = self.slots[at];
            if entry == 0 || (self.keys[entry - 1].0 == a && self.keys[entry - 1].1 == b) { return at; }
            at = (at + 1) & mask;
        }
    }
    pub fn get(&self, a: u64, b: u64) -> Option<usize> {
        let entry = self.slots[self.slot(a, b)];
        if entry == 0 { None } else { Some(self.values[entry - 1]) }
    }
    /// The value of the key, which becomes `value` first if the key is new.
    pub fn entry(&mut self, a: u64, b: u64, value: usize) -> usize {
        let at = self.slot(a, b);
        if self.slots[at] != 0 { return self.values[self.slots[at] - 1]; }
        self.keys.push((a, b));
        self.values.push(value);
        self.slots[at] = self.keys.len();
        if self.keys.len() * 2 > self.slots.len() {
            self.slots = vec![0; self.slots.len() * 2];
            for i in 0..self.keys.len() { let to = self.slot(self.keys[i].0, self.keys[i].1); self.slots[to] = i + 1; }
        }
        value
    }
}

/// `_UnionFind` over node or triangle numbers.
pub struct UnionFind { parent: Vec<usize> }
impl UnionFind {
    pub fn new() -> UnionFind { UnionFind { parent: Vec::new() } }
    fn up(&self, key: usize) -> usize { if key < self.parent.len() { self.parent[key] } else { key } }
    fn set(&mut self, key: usize, parent: usize) {
        while self.parent.len() <= key { let next = self.parent.len(); self.parent.push(next); }
        self.parent[key] = parent;
    }
    pub fn find(&mut self, key: usize) -> usize {
        let mut root = key;
        while self.up(root) != root { root = self.up(root); }
        let mut at = key;
        while self.up(at) != root { let next = self.up(at); self.set(at, root); at = next; }
        root
    }
    pub fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb { self.set(rb, ra); }
    }
}

/// Mesh edges in the order first seen, each with its (triangle, forward) uses.
pub struct Edges { pub keys: Vec<(usize, usize)>, pub uses: Vec<Vec<(usize, bool)>>, index: Table, of: Vec<Vec<usize>> }
impl Edges {
    pub fn new() -> Edges { Edges { keys: Vec::new(), uses: Vec::new(), index: Table::new(), of: Vec::new() } }
    /// Adds a triangle's side from `u` to `v` and returns the first triangle that uses it.
    pub fn add(&mut self, triangle: usize, u: usize, v: usize) -> usize {
        let key = if u < v { (u, v) } else { (v, u) };
        let at = self.index.entry(key.0 as u64, key.1 as u64, self.keys.len());
        if at == self.keys.len() { self.keys.push(key); self.uses.push(Vec::new()); }
        while self.of.len() <= triangle { self.of.push(Vec::new()); }
        self.of[triangle].push(at);
        self.uses[at].push((triangle, u < v));
        self.uses[at][0].0
    }
}

/// `_find_pinch_vertex`: a vertex whose triangles form more than one fan, with those triangles.
pub fn find_pinch(triangles: &[[usize; 3]], dropped: &HashSet<usize>, edges: &Edges) -> Option<(usize, Vec<usize>)> {
    let mut order: Vec<usize> = Vec::new();
    let mut incident: Vec<Vec<usize>> = Vec::new();
    for (index, t) in triangles.iter().enumerate() {
        if dropped.contains(&index) { continue; }
        for &v in t {
            while incident.len() <= v { incident.push(Vec::new()); }
            if incident[v].is_empty() { order.push(v); }
            incident[v].push(index);
        }
    }
    // One entry for every triangle, reset after each vertex.
    let mut fan: Vec<usize> = (0..triangles.len()).collect();
    fn root(fan: &mut Vec<usize>, key: usize) -> usize {
        let mut at = key;
        while fan[at] != at { fan[at] = fan[fan[at]]; at = fan[at]; }
        at
    }
    for vertex in order {
        let members = &incident[vertex];
        if members.len() < 4 { continue; }
        for &index in members {
            for &at in &edges.of[index] {
                let (u, w) = edges.keys[at];
                if vertex != u && vertex != w { continue; }
                for &(other, _) in &edges.uses[at] {
                    let (a, b) = (root(&mut fan, index), root(&mut fan, other));
                    if a != b { fan[b] = a; }
                }
            }
        }
        let first = root(&mut fan, members[0]);
        let mut split = false;
        for &m in members { if root(&mut fan, m) != first { split = true; } }
        if split { return Some((vertex, members.clone())); }
        for &m in members { fan[m] = m; }
    }
    None
}

/// One block of the tessellation file: a count, then that many 8-byte numbers.
fn numbers(bytes: &[u8], at: &mut usize) -> Result<Vec<u64>, String> {
    let short = || "the tessellation file is cut short".to_string();
    if *at + 8 > bytes.len() { return Err(short()); }
    let mut head = [0u64; 1];
    unsafe { memcpy(head.as_mut_ptr() as *mut u8, bytes.as_ptr().add(*at), 8) };
    *at += 8;
    let count = head[0] as usize;
    if count > (bytes.len() - *at) / 8 { return Err(short()); }
    let mut out = vec![0u64; count];
    unsafe { memcpy(out.as_mut_ptr() as *mut u8, bytes.as_ptr().add(*at), count * 8) };
    *at += count * 8;
    Ok(out)
}

fn sorted_ints(values: impl Iterator<Item = i64>) -> Vec<i64> { let mut v: Vec<i64> = values.collect(); v.sort(); v.dedup(); v }

/// One tessellation at one deflection.
fn once(shape: Shape, deflection: f64, evidence_limit: usize, parallel: bool) -> Result<Json, String> {
    let folder = crate::worker::scratch("agentcad-tess-").map_err(|e| format!("OSError: {}", e))?;
    let file = folder.join("mesh.bin");
    let answer = ask("geom_tessellate", shape, vec![("deflection", deflection.into()), ("parallel", parallel.into()), ("ceiling", Json::Int(MAX_TRIANGLES)), ("path", base::paths::text(&file).into())]);
    let bytes = std::fs::read(&file).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&folder);
    let data = answer?;
    let count = geom_base::int(&data, "count");
    let deflection_mm = pyfmt::round(deflection, 6);
    if count > MAX_TRIANGLES {
        return Ok(json::obj(vec![("status", "fail".into()), ("deflection_mm", deflection_mm.into()), ("triangle_count", count.into()),
            ("defect", json::obj(vec![("kind", "triangle_ceiling".into()), ("count", count.into()), ("ceiling", Json::Int(MAX_TRIANGLES))]))]));
    }
    let mut at_byte = 0;
    let coords: Vec<f64> = numbers(&bytes, &mut at_byte)?.into_iter().map(f64::from_bits).collect();
    let raw: Vec<u64> = numbers(&bytes, &mut at_byte)?;
    let polygons: Vec<u64> = numbers(&bytes, &mut at_byte)?;
    let missing: Vec<u64> = numbers(&bytes, &mut at_byte)?;
    if !missing.is_empty() {
        let shown: Vec<Json> = missing.iter().take(evidence_limit).map(|&f| Json::Int(f as i64)).collect();
        return Ok(json::obj(vec![("status", "fail".into()), ("deflection_mm", deflection_mm.into()),
            ("defect", json::obj(vec![("kind", "missing_triangulation".into()), ("face_ids", Json::Arr(shown)), ("count", missing.len().into())]))]));
    }
    let at = |n: usize| [coords[n * 3], coords[n * 3 + 1], coords[n * 3 + 2]];

    let mut edge_order: Vec<i64> = Vec::new();
    let mut edge_polygons: HashMap<i64, Vec<Vec<usize>>> = HashMap::new();
    let mut vertex_order: Vec<i64> = Vec::new();
    let mut vertex_nodes: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut degenerate: Vec<Vec<usize>> = Vec::new();
    let mut row_at = 0;
    while row_at < polygons.len() {
        let length = polygons[row_at] as usize;
        let row = &polygons[row_at + 1..row_at + 1 + length];
        row_at += 1 + length;
        let edge = row[0] as i64;
        let nodes: Vec<usize> = row[4..].iter().map(|&v| v as usize).collect();
        if row[1] == 1 { degenerate.push(nodes.clone()); }
        for (field, node) in [(2usize, nodes[0]), (3usize, nodes[nodes.len() - 1])] {
            let vertex = row[field] as i64;
            if !vertex_nodes.contains_key(&vertex) { vertex_order.push(vertex); vertex_nodes.insert(vertex, Vec::new()); }
            if let Some(list) = vertex_nodes.get_mut(&vertex) { list.push(node); }
        }
        if !edge_polygons.contains_key(&edge) { edge_order.push(edge); edge_polygons.insert(edge, Vec::new()); }
        if let Some(list) = edge_polygons.get_mut(&edge) { list.push(nodes); }
    }

    let mut uf = UnionFind::new();
    let dist2 = |a: usize, b: usize| { let (p, q) = (at(a), at(b)); let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]]; sum(&[d[0] * d[0], d[1] * d[1], d[2] * d[2]]) };
    for edge in &edge_order {
        let polys = match edge_polygons.get(edge) { Some(p) => p, None => continue };
        let base = &polys[0];
        for other in &polys[1..] {
            let mut other = other.clone();
            if other.len() == base.len() {
                // Comparing end points alone is ambiguous on closed edges, so compare the whole run.
                let forward: Vec<f64> = base.iter().zip(other.iter()).map(|(&a, &b)| dist2(a, b)).collect();
                let backward: Vec<f64> = base.iter().zip(other.iter().rev()).map(|(&a, &b)| dist2(a, b)).collect();
                if sum(&backward) < sum(&forward) { other.reverse(); }
                for (&a, &b) in base.iter().zip(other.iter()) { uf.union(a, b); }
            } else {
                for &b in &other {
                    let mut nearest = base[0];
                    let mut best = dist2(nearest, b);
                    for &a in &base[1..] { let d = dist2(a, b); if d < best { best = d; nearest = a; } }
                    uf.union(nearest, b);
                }
            }
        }
    }
    for vertex in &vertex_order {
        if let Some(nodes) = vertex_nodes.get(vertex) { for &other in &nodes[1..] { uf.union(nodes[0], other); } }
    }
    for nodes in &degenerate { for &other in &nodes[1..] { uf.union(nodes[0], other); } }

    let mut triangles: Vec<[usize; 3]> = Vec::new();
    let mut faces: Vec<i64> = Vec::new();
    // Triangles by their set of corners.
    let mut sets = Table::new();
    let mut by_set: Vec<Vec<usize>> = Vec::new();
    let mut t = 0;
    while t < raw.len() {
        let (ra, rb, rc) = (uf.find(raw[t] as usize), uf.find(raw[t + 1] as usize), uf.find(raw[t + 2] as usize));
        let face = raw[t + 3] as i64;
        t += 4;
        if ra == rb || rb == rc || ra == rc { continue; }
        let index = triangles.len();
        triangles.push([ra, rb, rc]);
        faces.push(face);
        let mut key = [ra, rb, rc];
        key.sort();
        let set = sets.entry((key[0] as u64) << 32 | key[1] as u64, key[2] as u64, by_set.len());
        if set == by_set.len() { by_set.push(Vec::new()); }
        by_set[set].push(index);
    }
    // A pair of the same triangle with opposite winding carries no surface; drop both.
    let mut dropped: HashSet<usize> = HashSet::new();
    for indices in &by_set {
            if indices.len() != 2 { continue; }
            let [a, b, c] = triangles[indices[0]];
            let [d, e, f] = triangles[indices[1]];
            let other = [(d, e), (e, f), (f, d)];
            if ![(a, b), (b, c), (c, a)].iter().any(|side| other.contains(side)) { dropped.insert(indices[0]); dropped.insert(indices[1]); }
    }
    let mut edges = Edges::new();
    for (index, &[a, b, c]) in triangles.iter().enumerate() {
        if dropped.contains(&index) { continue; }
        for (u, v) in [(a, b), (b, c), (c, a)] { edges.add(index, u, v); }
    }
    let live = triangles.len() - dropped.len();
    let mut used: HashSet<usize> = HashSet::new();
    for t in &triangles { for &v in t { used.insert(v); } }
    let mut out = json::obj(vec![("deflection_mm", deflection_mm.into()), ("triangle_count", live.into()), ("vertex_count", used.len().into())]);
    if live == 0 {
        out.set("status", "fail".into());
        out.set("defect", json::obj(vec![("kind", "empty_mesh".into()), ("count", (raw.len() / 4).into())]));
        return Ok(out);
    }

    let mut sides = Table::new();
    let mut side_ids: Vec<Vec<i64>> = Vec::new();
    for edge in &edge_order {
        if let Some(polys) = edge_polygons.get(edge) {
            for nodes in polys {
                for i in 1..nodes.len() {
                    let (a, b) = (uf.find(nodes[i - 1]), uf.find(nodes[i]));
                    let key = if a < b { (a, b) } else { (b, a) };
                    let side = sides.entry(key.0 as u64, key.1 as u64, side_ids.len());
                    if side == side_ids.len() { side_ids.push(Vec::new()); }
                    side_ids[side].push(*edge);
                }
            }
        }
    }
    let defect = |kind: &str, at_edge: usize| {
        let (u, v) = edges.keys[at_edge];
        let (p, q) = (at(u), at(v));
        let ids = match sides.get(u as u64, v as u64) { Some(side) => sorted_ints(side_ids[side].iter().copied()), None => Vec::new() };
        json::obj(vec![
            ("kind", kind.into()), ("location", xyz4([(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0, (p[2] + q[2]) / 2.0])),
            ("triangle_count", edges.uses[at_edge].len().into()),
            ("face_ids", json::arr(sorted_ints(edges.uses[at_edge].iter().map(|u| faces[u.0])))),
            ("edge_ids", json::arr(ids)), ("endpoints", json::arr(vec![xyz4(p), xyz4(q)])),
        ])
    };
    let numbers = 0..edges.keys.len();
    let checks: [(&str, Vec<usize>); 3] = [
        ("non_manifold_edge", numbers.clone().filter(|&i| edges.uses[i].len() > 2).collect()),
        ("open_edge", numbers.clone().filter(|&i| edges.uses[i].len() == 1).collect()),
        ("inconsistent_winding", numbers.filter(|&i| edges.uses[i].len() == 2 && edges.uses[i][0].1 == edges.uses[i][1].1).collect()),
    ];
    for (kind, failures) in &checks {
        if failures.is_empty() { continue; }
        let defects: Vec<Json> = failures.iter().take(evidence_limit).map(|&i| defect(kind, i)).collect();
        let mut first = defect(kind, failures[0]);
        first.set("count", failures.len().into());
        out.set("status", "fail".into());
        out.set("defect", first);
        out.set("defects", Json::Arr(defects));
        out.set("evidence_truncated", (failures.len() > evidence_limit).into());
        return Ok(out);
    }
    if let Some((vertex, members)) = find_pinch(&triangles, &dropped, &edges) {
        let p = at(vertex);
        let mut ids: Vec<i64> = Vec::new();
        for id in &vertex_order {
            if let Some(nodes) = vertex_nodes.get(id) { if nodes.iter().any(|&n| uf.find(n) == vertex) { ids.push(*id); } }
        }
        ids.sort();
        out.set("status", "fail".into());
        out.set("defect", json::obj(vec![("kind", "pinch_vertex".into()), ("location", xyz4([round4(p[0]), round4(p[1]), round4(p[2])])),
            ("face_ids", json::arr(sorted_ints(members.iter().map(|&m| faces[m])))), ("vertex_ids", json::arr(ids))]));
        return Ok(out);
    }
    out.set("status", "pass".into());
    Ok(out)
}

/// `mesh_manifold_report`: the requested deflection, then 4, 16 and 32 times finer until one rung is clean.
pub fn report(shape: Shape, deflection_mm: f64, evidence_limit: usize, parallel: bool) -> Result<Json, String> {
    let mut last = Json::Null;
    for divisor in DEFLECTION_LADDER {
        let mut entry = once(shape, deflection_mm / divisor as f64, evidence_limit, parallel)?;
        entry.set("ladder_divisor", divisor.into());
        entry.set("requested_deflection_mm", pyfmt::round(deflection_mm, 6).into());
        if entry.get("status").and_then(|s| s.str()) == Some("pass") { return Ok(entry); }
        let ceiling = entry.get("defect").and_then(|d| d.get("kind")).and_then(|k| k.str()) == Some("triangle_ceiling");
        last = entry;
        if ceiling { break; }
    }
    Ok(last)
}
