//! written_mesh.py: reads back an STL, OBJ or GLB that was just written, and checks it. It never repairs.
use base::json::{self, Json};
use base::{paths, pyfmt};
use geom_validation::mesh::{find_pinch, Edges, Table, UnionFind};
use geom_validation::worker;
use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_TRIANGLES: usize = 1_000_000;
const MAX_VERTICES: usize = 3 * MAX_TRIANGLES;

unsafe extern "C" {
    fn memchr(data: *const u8, byte: i32, length: usize) -> *const u8;
    fn strtod(text: *const u8, end: *mut *const u8) -> f64;
}

/// The three numbers of a plain `vertex x y z` line, read by the C library. None leaves the line to the slow path,
/// which words the errors. The line must be followed by a newline in its file.
fn vertex(line: &[u8]) -> Option<[f64; 3]> {
    if !line.starts_with(b"vertex ") { return None; }
    let mut out = [0.0; 3];
    let mut at = 7;
    for k in 0..3 {
        while at < line.len() && line[at] == b' ' { at += 1; }
        if at >= line.len() { return None; }
        let start = unsafe { line.as_ptr().add(at) };
        let mut end = start;
        out[k] = unsafe { strtod(start, &mut end) };
        let used = end as usize - start as usize;
        at += used;
        if used == 0 || at > line.len() || (at < line.len() && line[at] != b' ') { return None; }
    }
    if at == line.len() { Some(out) } else { None }
}

/// Lines of a text mesh, without the empty ones and without the blanks around them.
fn lines_of(data: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0;
    while start < data.len() {
        let found = unsafe { memchr(data.as_ptr().add(start), 10, data.len() - start) };
        let end = if found.is_null() { data.len() } else { found as usize - data.as_ptr() as usize };
        let line = trimmed(&data[start..end]);
        if !line.is_empty() { lines.push(line); }
        start = end + 1;
    }
    lines
}
/// The pieces of `data` between bytes that `cut` accepts, without the empty ones. The library's string splitting is
/// too slow for a text mesh of some megabytes.
fn pieces(data: &[u8], cut: fn(u8) -> bool) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    let size = data.len();
    let mut i = 0;
    while i < size {
        if cut(data[i]) { if i > start { out.push(&data[start..i]); } start = i + 1; }
        i += 1;
    }
    if size > start { out.push(&data[start..size]); }
    out
}
fn blank(b: u8) -> bool { b == b' ' || (b >= 9 && b <= 13) }
fn trimmed(line: &[u8]) -> &[u8] {
    let (mut from, mut to) = (0, line.len());
    while from < to && blank(line[from]) { from += 1; }
    while to > from && blank(line[to - 1]) { to -= 1; }
    &line[from..to]
}
fn shown(word: &[u8]) -> String { String::from_utf8_lossy(word).to_string() }

/// Why a mesh wasn't read or checked: unknown (a limit or an unsupported feature) or definitely broken.
enum Bad { Unsupported(String), Invalid(&'static str, String) }
fn unsupported(why: &str) -> Bad { Bad::Unsupported(why.to_string()) }
fn invalid(why: &str) -> Bad { Bad::Invalid("ValueError", why.to_string()) }
fn key_error(key: &str) -> Bad { Bad::Invalid("KeyError", format!("'{}'", key)) }

struct Mesh { vertices: Vec<[f64; 3]>, faces: Vec<[i64; 3]> }

fn soup(vertices: Vec<[f64; 3]>) -> Mesh {
    let faces = (0..vertices.len() / 3).map(|i| { let at = i as i64 * 3; [at, at + 1, at + 2] }).collect();
    Mesh { vertices, faces }
}

fn u32_at(data: &[u8], at: usize) -> u32 { u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) }
fn f32_at(data: &[u8], at: usize) -> f64 { f32::from_bits(u32_at(data, at)) as f64 }

fn float(token: &[u8]) -> Result<f64, Bad> {
    std::str::from_utf8(token).ok().and_then(|t| t.parse::<f64>().ok()).ok_or_else(|| invalid(&format!("could not convert string to float: '{}'", shown(token))))
}

fn stl(data: &[u8]) -> Result<Vec<Mesh>, Bad> {
    if data.len() >= 84 {
        let count = u32_at(data, 80) as usize;
        if data.len() == 84 + count * 50 {
            if count > MAX_TRIANGLES { return Err(unsupported("Triangle limit exceeded.")); }
            let mut vertices = Vec::new();
            for record in 0..count {
                for corner in 0..3 {
                    let at = 84 + record * 50 + 12 + corner * 12;
                    vertices.push([f32_at(data, at), f32_at(data, at + 4), f32_at(data, at + 8)]);
                }
            }
            return Ok(vec![soup(vertices)]);
        }
    }
    let mut at = 0;
    while at < data.len() && data[at] < 128 { at += 1; }
    if at < data.len() {
        return Err(Bad::Invalid("UnicodeDecodeError", format!("'ascii' codec can't decode byte 0x{:02x} in position {}: ordinal not in range(128)", data[at], at)));
    }
    let lines = lines_of(data);
    if lines.is_empty() || !lines[0].starts_with(b"solid") || !lines[lines.len() - 1].starts_with(b"endsolid") { return Err(invalid("Incomplete STL header, triangle records, or footer.")); }
    let mut vertices = Vec::new();
    let mut i = 1;
    while i + 1 < lines.len() {
        let facet = &lines[i..(i + 7).min(lines.len())];
        if facet.len() != 7 || !facet[0].starts_with(b"facet normal ") || facet[1] != b"outer loop" || facet[5] != b"endloop" || facet[6] != b"endfacet" {
            return Err(invalid("Malformed ASCII STL facet."));
        }
        for line in &facet[2..5] {
            // The footer follows every facet line, so `strtod` stays inside the file.
            if let Some(point) = vertex(line) { vertices.push(point); continue; }
            let tokens = pieces(line, blank);
            if tokens.len() != 4 || tokens[0] != b"vertex" { return Err(invalid("Malformed ASCII STL vertex.")); }
            vertices.push([float(tokens[1])?, float(tokens[2])?, float(tokens[3])?]);
        }
        if vertices.len() > MAX_VERTICES { return Err(unsupported("Triangle limit exceeded.")); }
        i += 7;
    }
    if i + 1 != lines.len() { return Err(invalid("Incomplete ASCII STL facet.")); }
    Ok(vec![soup(vertices)])
}

fn obj(data: &[u8]) -> Result<Vec<Mesh>, Bad> {
    std::str::from_utf8(data).map_err(|e| Bad::Invalid("UnicodeDecodeError", format!("'utf-8' codec can't decode byte in position {}", e.valid_up_to())))?;
    let mut mesh = Mesh { vertices: Vec::new(), faces: Vec::new() };
    for line in lines_of(data) {
        let mut size = 0;
        while size < line.len() && line[size] != b'#' { size += 1; }
        let fields = pieces(&line[..size], blank);
        if fields.is_empty() { continue; }
        if fields[0] == b"v" {
            if fields.len() != 4 { return Err(unsupported("Only XYZ OBJ vertices are supported.")); }
            mesh.vertices.push([float(fields[1])?, float(fields[2])?, float(fields[3])?]);
        } else if fields[0] == b"f" {
            if fields.len() != 4 { return Err(unsupported("Only triangle OBJ faces are supported.")); }
            let mut indices = [0i64; 3];
            for i in 0..3 {
                let mut size = 0;
                while size < fields[i + 1].len() && fields[i + 1][size] != b'/' { size += 1; }
                let word = shown(&fields[i + 1][..size]);
                indices[i] = word.parse::<i64>().map_err(|_| invalid(&format!("invalid literal for int() with base 10: '{}'", word)))?;
            }
            if indices.iter().any(|&i| i == 0) { return Err(invalid("OBJ vertex index zero is invalid.")); }
            let count = mesh.vertices.len() as i64;
            let at = |i: i64| if i > 0 { i - 1 } else { count + i };
            mesh.faces.push([at(indices[0]), at(indices[1]), at(indices[2])]);
        } else if ["l", "p", "curv", "surf"].iter().any(|k| fields[0] == k.as_bytes()) {
            return Err(unsupported("Non-triangle OBJ geometry is not supported."));
        }
        if mesh.vertices.len() > MAX_VERTICES || mesh.faces.len() > MAX_TRIANGLES { return Err(unsupported("Mesh size limit exceeded.")); }
    }
    Ok(vec![mesh])
}

type Matrix = [[f64; 4]; 4];

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let mut out = [[0.0; 4]; 4];
    for r in 0..4 { for c in 0..4 { for k in 0..4 { out[r][c] += a[r][k] * b[k][c]; } } }
    out
}

fn need<'a>(value: &'a Json, key: &str) -> Result<&'a Json, Bad> { value.get(key).ok_or_else(|| key_error(key)) }

fn indexed<'a>(items: &'a Json, index: &Json) -> Result<&'a Json, Bad> {
    match index.int() { Some(i) if i >= 0 && (i as usize) < items.items().len() => Ok(&items.items()[i as usize]), _ => Err(invalid("GLB index out of bounds.")) }
}

fn numbers(node: &Json, key: &str, fallback: &[f64]) -> Vec<f64> {
    node.get(key).map(|v| v.items().iter().map(|x| x.num().unwrap_or(f64::NAN)).collect()).unwrap_or(fallback.to_vec())
}

fn transform(node: &Json) -> Result<Matrix, Bad> {
    let mut matrix = [[0.0; 4]; 4];
    if node.get("matrix").is_some() {
        let m = numbers(node, "matrix", &[]);
        if m.len() != 16 { return Err(invalid("cannot reshape array into shape (4,4)")); }
        for r in 0..4 { for c in 0..4 { matrix[r][c] = m[c * 4 + r]; } }
    } else {
        let q = numbers(node, "rotation", &[0.0, 0.0, 0.0, 1.0]);
        let s = numbers(node, "scale", &[1.0, 1.0, 1.0]);
        let t = numbers(node, "translation", &[0.0, 0.0, 0.0]);
        if q.len() != 4 || s.len() != 3 || t.len() != 3 { return Err(invalid("Invalid GLB affine transform.")); }
        let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
        let length = x * x + y * y + z * z + w * w;
        // `math.isclose(length, 1, abs_tol=1e-5)`.
        if !((length - 1.0).abs() <= (1e-9 * length.abs().max(1.0)).max(1e-5)) { return Err(invalid("Invalid GLB rotation quaternion.")); }
        let rotation = [
            [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
            [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
            [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
        ];
        for r in 0..3 { for c in 0..3 { matrix[r][c] = rotation[r][c] * s[c]; } matrix[r][3] = t[r]; }
        matrix[3][3] = 1.0;
    }
    if matrix.iter().any(|row| row.iter().any(|v| !v.is_finite())) || matrix[3] != [0.0, 0.0, 0.0, 1.0] { return Err(invalid("Invalid GLB affine transform.")); }
    Ok(matrix)
}

/// The rows of an accessor: positions as three floats, or indices in the first place.
fn accessor(doc: &Json, binary: &[u8], index: &Json, position: bool) -> Result<Vec<[f64; 3]>, Bad> {
    let acc = indexed(need(doc, "accessors")?, index)?;
    if acc.get("sparse").is_some() || acc.get("normalized").map(|v| v.truthy()).unwrap_or(false) { return Err(unsupported("Sparse/normalized accessors are unsupported.")); }
    let kind = need(acc, "type")?.str().unwrap_or("");
    let component = need(acc, "componentType")?.int().unwrap_or(0);
    let size: i64 = match (position, component) { (true, 5126) => 4, (false, 5121) => 1, (false, 5123) => 2, (false, 5125) => 4, _ => 0 };
    if kind != (if position { "VEC3" } else { "SCALAR" }) || size == 0 { return Err(unsupported("Unsupported position or index accessor.")); }
    let count = match need(acc, "count")?.int() { Some(c) if c >= 0 && c as usize <= MAX_VERTICES => c, _ => return Err(unsupported("Accessor size limit exceeded.")) };
    let view = indexed(need(doc, "bufferViews")?, need(acc, "bufferView")?)?;
    if view.get("buffer").map(|b| b.num() != Some(0.0)).unwrap_or(false) { return Err(invalid("Invalid GLB buffer reference.")); }
    let width: i64 = if position { 3 } else { 1 };
    let field = |row: &Json, key: &str, fallback: i64| row.get(key).and_then(|v| v.int()).unwrap_or(fallback);
    let stride = field(view, "byteStride", size * width);
    let start = field(view, "byteOffset", 0);
    let local = field(acc, "byteOffset", 0);
    let length = need(view, "byteLength")?.int().unwrap_or(0);
    let end = if count > 0 { (count - 1).saturating_mul(stride).saturating_add(local).saturating_add(size * width) } else { local };
    if start < 0 || local < 0 || stride < size * width || end > length || start.saturating_add(length) > binary.len() as i64 { return Err(invalid("GLB accessor exceeds its buffer view.")); }
    let mut rows = Vec::new();
    for i in 0..count {
        let at = (start + local + i * stride) as usize;
        let mut row = [0.0; 3];
        for k in 0..width as usize {
            let from = at + k * size as usize;
            row[k] = match component {
                5126 => f32_at(binary, from),
                5121 => binary[from] as f64,
                5123 => u16::from_le_bytes([binary[from], binary[from + 1]]) as f64,
                _ => u32_at(binary, from) as f64,
            };
        }
        rows.push(row);
    }
    Ok(rows)
}

struct Scene<'a> { doc: &'a Json, binary: &'a [u8], meshes: Vec<Mesh>, triangles: usize, vertices: usize, seen: HashSet<i64> }

impl<'a> Scene<'a> {
    fn visit(&mut self, index: &Json, parent: &Matrix) -> Result<(), Bad> {
        if self.seen.len() >= 4096 { return Err(unsupported("Scene node limit exceeded.")); }
        let id = index.int().unwrap_or(-1);
        if self.seen.contains(&id) { return Err(invalid("Repeated/cyclic GLB scene node.")); }
        self.seen.insert(id);
        let node = indexed(need(self.doc, "nodes")?, index)?;
        let world = multiply(parent, &transform(node)?);
        if let Some(mesh) = node.get("mesh") {
            let mut out = Mesh { vertices: Vec::new(), faces: Vec::new() };
            for primitive in need(indexed(need(self.doc, "meshes")?, mesh)?, "primitives")?.items() {
                let set = |key: &str| primitive.get(key).map(|v| v.truthy()).unwrap_or(false);
                if primitive.get("mode").map(|m| m.num() != Some(4.0)).unwrap_or(false) || set("targets") || set("extensions") {
                    return Err(unsupported("Only uncompressed triangle GLB primitives are supported."));
                }
                let positions = accessor(self.doc, self.binary, need(need(primitive, "attributes")?, "POSITION")?, true)?;
                self.vertices += positions.len();
                if self.vertices > MAX_VERTICES { return Err(unsupported("Scene vertex limit exceeded.")); }
                let indices: Vec<i64> = match primitive.get("indices") {
                    Some(i) => accessor(self.doc, self.binary, i, false)?.iter().map(|r| r[0] as i64).collect(),
                    None => (0..positions.len() as i64).collect(),
                };
                if indices.len() % 3 != 0 || indices.iter().any(|&i| i >= positions.len() as i64) { return Err(invalid("Invalid GLB triangle indices.")); }
                self.triangles += indices.len() / 3;
                if self.triangles > MAX_TRIANGLES { return Err(unsupported("Triangle limit exceeded.")); }
                let w = &world;
                let det = w[0][0] * (w[1][1] * w[2][2] - w[1][2] * w[2][1]) - w[0][1] * (w[1][0] * w[2][2] - w[1][2] * w[2][0]) + w[0][2] * (w[1][0] * w[2][1] - w[1][1] * w[2][0]);
                let offset = out.vertices.len() as i64;
                let mut t = 0;
                while t < indices.len() {
                    // A mirrored transform flips glTF's front face.
                    let (b, c) = if det < 0.0 { (indices[t + 2], indices[t + 1]) } else { (indices[t + 1], indices[t + 2]) };
                    out.faces.push([indices[t] + offset, b + offset, c + offset]);
                    t += 3;
                }
                for p in &positions {
                    let mut moved = [0.0; 3];
                    for r in 0..3 { moved[r] = p[0] * w[r][0] + p[1] * w[r][1] + p[2] * w[r][2] + w[r][3]; }
                    out.vertices.push(moved);
                }
                if out.vertices.len() > MAX_VERTICES { return Err(unsupported("Vertex limit exceeded.")); }
            }
            self.meshes.push(out);
        }
        if let Some(children) = node.get("children") { for child in children.items() { self.visit(child, &world)?; } }
        Ok(())
    }
}

fn glb(data: &[u8]) -> Result<Vec<Mesh>, Bad> {
    if data.len() < 20 || &data[..4] != b"glTF" || u32_at(data, 4) != 2 || u32_at(data, 8) as usize != data.len() { return Err(invalid("Invalid or truncated GLB header.")); }
    let mut chunks: Vec<(&[u8], &[u8])> = Vec::new();
    let mut offset = 12;
    while offset < data.len() {
        if offset + 8 > data.len() { return Err(Bad::Invalid("error", "unpack_from requires a buffer of at least 8 bytes".to_string())); }
        let size = u32_at(data, offset) as usize;
        let kind = &data[offset + 4..offset + 8];
        offset += 8;
        if size % 4 != 0 || offset + size > data.len() || chunks.iter().any(|c| c.0 == kind) { return Err(invalid("Invalid GLB chunk bounds.")); }
        chunks.push((kind, &data[offset..offset + size]));
        offset += size;
    }
    let chunk = |name: &[u8]| chunks.iter().find(|c| c.0 == name).map(|c| c.1);
    let header = chunk(b"JSON").ok_or_else(|| Bad::Invalid("KeyError", "b'JSON'".to_string()))?;
    let doc = json::parse(&String::from_utf8_lossy(header)).map_err(|e| Bad::Invalid("JSONDecodeError", e))?;
    let binary = chunk(b"BIN\0").unwrap_or(&[]);
    let set = |key: &str| doc.get(key).map(|v| v.truthy()).unwrap_or(false);
    if set("extensionsRequired") || set("animations") || set("skins") { return Err(unsupported("Only static, uncompressed GLB triangles are supported.")); }
    let buffers = doc.get("buffers").map(|b| b.items().to_vec()).unwrap_or_default();
    if buffers.len() != 1 || buffers[0].get("uri").is_some() { return Err(unsupported("Only an embedded GLB buffer is supported; external files are not read.")); }
    let length = need(&buffers[0], "byteLength")?.int().unwrap_or(-1);
    if length < 0 || length as usize > binary.len() { return Err(invalid("Invalid GLB buffer length.")); }
    let zero = Json::Int(0);
    let scene = indexed(need(&doc, "scenes")?, doc.get("scene").unwrap_or(&zero))?;
    let mut identity = [[0.0; 4]; 4];
    for i in 0..4 { identity[i][i] = 1.0; }
    let mut walk = Scene { doc: &doc, binary: &binary[..length as usize], meshes: Vec::new(), triangles: 0, vertices: 0, seen: HashSet::new() };
    if let Some(nodes) = scene.get("nodes") { for index in nodes.items() { walk.visit(index, &identity)?; } }
    Ok(walk.meshes)
}

fn check(meshes: &[Mesh]) -> Result<Json, Bad> {
    let mut ids = Table::new();
    let mut nodes = Table::new();
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut triangles: Vec<[usize; 3]> = Vec::new();
    let (mut degenerate, mut duplicate) = (0i64, 0i64);
    for (mesh_id, mesh) in meshes.iter().enumerate() {
        if mesh.vertices.iter().any(|v| v.iter().any(|c| !c.is_finite())) { return Err(invalid("Mesh contains non-finite or malformed coordinates.")); }
        let mut seen: HashSet<[usize; 3]> = HashSet::new();
        for face in &mesh.faces {
            if face.iter().any(|&i| i < 0 || i >= mesh.vertices.len() as i64) { return Err(invalid("Triangle vertex index out of bounds.")); }
            let corners = [mesh.vertices[face[0] as usize], mesh.vertices[face[1] as usize], mesh.vertices[face[2] as usize]];
            let mut keys = [0usize; 3];
            for k in 0..3 {
                let bits = |v: f64| (v + 0.0).to_bits();
                // Two numbers make the key: the node's x and y folded with its z and mesh.
                let xy = ids.entry(bits(corners[k][0]), bits(corners[k][1]), ids.values.len());
                keys[k] = nodes.entry(((mesh_id as u64) << 40) | xy as u64, bits(corners[k][2]), points.len());
                if keys[k] == points.len() { points.push(corners[k]); }
            }
            let [a, b, c] = corners;
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cross = [ab[1] * ac[2] - ab[2] * ac[1], ab[2] * ac[0] - ab[0] * ac[2], ab[0] * ac[1] - ab[1] * ac[0]];
            if cross.iter().any(|v| !v.is_finite()) { return Err(unsupported("Triangle geometry exceeds the numeric validation range.")); }
            let mut signature = keys;
            signature.sort();
            if signature[0] == signature[1] || signature[1] == signature[2] || cross.iter().all(|&v| v == 0.0) { degenerate += 1; }
            // A set of corners, so two equal corners count once.
            if signature[0] == signature[1] { signature[1] = signature[2]; }
            if signature[1] == signature[2] { signature[2] = usize::MAX; }
            if seen.contains(&signature) { duplicate += 1; }
            seen.insert(signature);
            triangles.push(keys);
        }
    }
    let mut edges = Edges::new();
    let mut components = UnionFind::new();
    for (i, &[a, b, c]) in triangles.iter().enumerate() {
        for (u, v) in [(a, b), (b, c), (c, a)] { let first = edges.add(i, u, v); components.union(i, first); }
    }
    let open = edges.uses.iter().filter(|u| u.len() == 1).count();
    let many = edges.uses.iter().filter(|u| u.len() > 2).count();
    let winding = edges.uses.iter().filter(|u| u.len() == 2 && u[0].1 == u[1].1).count();
    // Duplicate and degenerate triangles are defects of the written bytes, even if a reader would heal them.
    let pinch = if degenerate > 0 || many > 0 { None } else { find_pinch(&triangles, &HashSet::new(), &edges) };
    let watertight = !triangles.is_empty() && open == 0 && many == 0;
    let manifold = watertight && winding == 0 && pinch.is_none() && degenerate == 0 && duplicate == 0;
    let mut parts: HashSet<usize> = HashSet::new();
    for i in 0..triangles.len() { parts.insert(components.find(i)); }
    let count = parts.len();
    Ok(json::obj(vec![
        ("status", if manifold { "pass" } else { "fail" }.into()), ("triangle_count", triangles.len().into()), ("vertex_count", points.len().into()),
        ("watertight", watertight.into()), ("manifold", manifold.into()), ("winding_consistent", (winding == 0).into()), ("component_count", count.into()),
        ("closed_component_count", if manifold { count.into() } else { Json::Null }), ("open_edge_count", open.into()), ("non_manifold_edge_count", many.into()),
        ("inconsistent_winding_edge_count", winding.into()), ("degenerate_triangle_count", degenerate.into()), ("duplicate_triangle_count", duplicate.into()),
        ("pinch_vertex", match pinch { Some((v, _)) => json::arr(points[v].to_vec()), None => Json::Null }),
    ]))
}

fn initial(path: &str) -> Json {
    json::obj(vec![("checked_file", path.into()), ("status", "error".into()), ("is_valid", Json::Null), ("sha256", Json::Null), ("triangle_count", Json::Null),
        ("watertight", Json::Null), ("manifold", Json::Null), ("first_failure", Json::Null), ("undetermined_layer", Json::Null), ("layers", json::obj(vec![])),
        ("welding", "exact stored coordinates within each GLB node; global for STL/OBJ".into()),
        ("scope", "Closed, consistently wound manifold surface; no self-intersection, dimension, material, or printability checks. No mesh repair is performed.".into())])
}

fn set_layer(report: &mut Json, name: &str, entry: Json) { if let Some(layers) = report.get_mut("layers") { layers.set(name, entry); } }

fn save(report: &Json, output: &Path) {
    let temporary = output.with_extension("tmp");
    if std::fs::write(&temporary, report.dumps()).is_ok() { let _ = std::fs::rename(&temporary, output); }
}

fn read_and_check(path: &str, output: &Path, report: &mut Json, stage: &mut &'static str) -> Result<(), Bad> {
    let io = |e: std::io::Error| Bad::Unsupported(e.to_string());
    let mut data = Vec::new();
    std::fs::File::open(path).map_err(io)?.take(MAX_BYTES as u64 + 1).read_to_end(&mut data).map_err(io)?;
    if data.len() > MAX_BYTES { return Err(Bad::Unsupported(format!("File exceeds {} byte validation limit.", MAX_BYTES))); }
    report.set("sha256", geom_base::sha256(&data).into());
    let extension = Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let meshes = match extension.as_str() {
        "stl" => stl(&data)?, "obj" => obj(&data)?, "glb" => glb(&data)?,
        _ => return Err(unsupported("Unsupported written mesh format.")),
    };
    report.set("triangle_count", meshes.iter().map(|m| m.faces.len()).sum::<usize>().into());
    set_layer(report, "file_parse", json::obj(vec![("status", "pass".into())]));
    save(report, output);
    *stage = "mesh_manifold";
    let mesh = check(&meshes)?;
    set_layer(report, "mesh_manifold", mesh.clone());
    for key in ["triangle_count", "watertight", "manifold", "status"] { report.set(key, mesh.get(key).cloned().unwrap_or(Json::Null)); }
    let good = mesh.get("status").and_then(|s| s.str()) == Some("pass");
    report.set("is_valid", good.into());
    report.set("first_failure", if good { Json::Null } else { "mesh_manifold".into() });
    let count = |key: &str| geom_base::int(&mesh, key);
    let mut issues: Vec<String> = [("open_edge_count", "open edge(s)"), ("non_manifold_edge_count", "edge(s) shared by more than two triangles"),
        ("inconsistent_winding_edge_count", "edge(s) with inconsistent winding"), ("degenerate_triangle_count", "degenerate triangle(s)"),
        ("duplicate_triangle_count", "duplicate triangle(s)")].iter().filter(|(k, _)| count(k) != 0).map(|(k, label)| format!("{} {}", count(k), label)).collect();
    if let Some(pinch) = mesh.get("pinch_vertex").filter(|p| !p.is_null()) { issues.push(format!("a pinched vertex at {}", geom_base::py_repr(pinch))); }
    if count("triangle_count") == 0 { issues.push("no surface triangles".to_string()); }
    let message = if good { "Written mesh is a closed, consistently wound manifold surface.".to_string() }
        else { format!("Written mesh failed the closed-manifold check: {}. The file was retained, but should not be handed off as a validated mesh.", issues.join("; ")) };
    report.set("message", message.into());
    Ok(())
}

/// `_validate`: the report, saved to `output` after each finished layer.
fn validate(path: &str, output: &Path) {
    let mut report = initial(path);
    let mut stage = "file_parse";
    match read_and_check(path, output, &mut report, &mut stage) {
        Ok(()) => {}
        Err(Bad::Unsupported(why)) => {
            report.set("status", "error".into()); report.set("is_valid", Json::Null); report.set("undetermined_layer", stage.into()); report.set("message", why.as_str().into());
            set_layer(&mut report, stage, json::obj(vec![("status", "error".into()), ("message", why.into())]));
        }
        Err(Bad::Invalid(kind, why)) => {
            let message = format!("Invalid written mesh: {}: {}", kind, why);
            report.set("status", "fail".into()); report.set("is_valid", false.into()); report.set("first_failure", stage.into()); report.set("message", message.as_str().into());
            set_layer(&mut report, stage, json::obj(vec![("status", "fail".into()), ("message", message.into())]));
        }
    }
    save(&report, output);
}

/// `validate_written_mesh`: the check in a forked copy under a time limit (30 seconds when `timeout_s` is None).
pub fn validate_written_mesh(path: &str, timeout_s: Option<f64>) -> Json {
    let started = Instant::now();
    let budget = timeout_s.unwrap_or(30.0);
    let mut state: Option<(&str, String)> = None;
    let mut found = None;
    match worker::scratch("agentcad-written-mesh-") {
        Ok(temp) => {
            let output = temp.join("report.json");
            let full = paths::text(&paths::resolve(Path::new(path)));
            let child = worker::split();
            if child == 0 { validate(&full, &output); worker::leave(0); }
            if child < 0 { state = Some(("error", "Could not start written-mesh worker: fork failed".to_string())); }
            else {
                match worker::wait(child, Some(budget), None) {
                    None => state = Some(("timeout", format!("Written-mesh validation exceeded {}s; validity is unknown.", pyfmt::general(budget)))),
                    Some(0) => {}
                    Some(code) => state = Some(("error", format!("Written-mesh worker exited {}.", code))),
                }
            }
            found = project::read_json(&output).ok();
            let _ = std::fs::remove_dir_all(&temp);
        }
        Err(e) => state = Some(("error", format!("Could not start written-mesh worker: {}", e))),
    }
    let mut report = match found {
        Some(r) => r,
        None => { if state.is_none() { state = Some(("error", "Written-mesh worker returned no readable report.".to_string())); } initial(path) }
    };
    if let Some((status, detail)) = state {
        let parsed = report.get("layers").and_then(|l| l.get("file_parse")).and_then(|f| f.get("status")).and_then(|s| s.str()) == Some("pass");
        let layer = if parsed { "mesh_manifold" } else { "file_parse" };
        report.set("status", status.into()); report.set("is_valid", Json::Null); report.set("first_failure", Json::Null);
        report.set("undetermined_layer", layer.into()); report.set("message", detail.as_str().into());
        set_layer(&mut report, layer, json::obj(vec![("status", status.into()), ("message", detail.into())]));
    }
    report.set("checked_file", path.into());
    report.set("budget_s", match timeout_s { Some(t) => t.into(), None => Json::Int(30) });
    report.set("duration_ms", (pyfmt::round(started.elapsed().as_secs_f64() * 1000.0, 0) as i64).into());
    report
}
