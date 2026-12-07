//! `gltf.py`'s reader (Project OPFOR's WW2 tools): a glTF 2.0 binary's triangle meshes in world space, every
//! node's transform applied. Images are not read (the producers use only the geometry).

#![allow(
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::cast_precision_loss,
    clippy::needless_range_loop,
    clippy::float_cmp,
    clippy::too_many_arguments,
    clippy::manual_midpoint,
    clippy::doc_markdown,
    clippy::map_unwrap_or,
    clippy::must_use_candidate,
    clippy::type_complexity,
    clippy::chunks_exact_to_as_chunks,
    clippy::items_after_statements,
    clippy::implicit_hasher,
    clippy::redundant_closure_for_method_calls,
    reason = "the Python reference's names, indexes (checked by its shapes) and float arithmetic (midpoints written out as it computes them), kept for review against it"
)]

use serde_json::Value;

use x360_frostbite::shapes::matmul as dgemm3;

use super::geo::{dgemm4, inv3};

/// One primitive: `{name, material, positions, normals, uvs, indices}`.
#[derive(Debug, Clone)]
pub struct Prim {
    /// `<mesh name>#<k>`.
    pub name: String,
    /// The material's index.
    pub material: Option<i64>,
    /// World positions.
    pub positions: Vec<[f64; 3]>,
    /// Normals (unit length), when the primitive has them.
    pub normals: Option<Vec<[f64; 3]>>,
    /// The first texture coordinates.
    pub uvs: Option<Vec<[f64; 2]>>,
    /// Triangles.
    pub indices: Vec<[i64; 3]>,
}

type M4 = [[f64; 4]; 4];

fn eye4() -> M4 {
    std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1.0 } else { 0.0 }))
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn matrix(node: &Value) -> M4 {
    if let Some(m) = node.get("matrix").and_then(Value::as_array) {
        // np.array(m).reshape(4, 4).T
        return std::array::from_fn(|i| std::array::from_fn(|j| m.get(j * 4 + i).map_or(0.0, num)));
    }
    let arr = |k: &str, d: &[f64]| -> Vec<f64> {
        node.get(k)
            .and_then(Value::as_array)
            .map_or_else(|| d.to_vec(), |a| a.iter().map(num).collect())
    };
    let t = arr("translation", &[0.0, 0.0, 0.0]);
    let q = arr("rotation", &[0.0, 0.0, 0.0, 1.0]);
    let s = arr("scale", &[1.0, 1.0, 1.0]);
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    let mut m = eye4();
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = r[i][j] * s[j];
        }
        m[i][3] = t[i];
    }
    m
}

fn accessor(doc: &Value, bin: &[u8], i: usize) -> Result<(usize, Vec<f64>), String> {
    let a = &doc["accessors"][i];
    let view = &doc["bufferViews"][a["bufferView"].as_u64().ok_or("accessor without a view")? as usize];
    let ct = a["componentType"].as_u64().ok_or("componentType")?;
    let width = match a["type"].as_str() {
        Some("SCALAR") => 1,
        Some("VEC2") => 2,
        Some("VEC3") => 3,
        Some("VEC4") => 4,
        Some("MAT4") => 16,
        _ => return Err("accessor type".into()),
    };
    let size = match ct {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        _ => return Err("componentType".into()),
    };
    let start = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize
        + a.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let stride = view
        .get("byteStride")
        .and_then(Value::as_u64)
        .filter(|&s| s != 0)
        .map_or(size * width, |s| s as usize);
    let n = a["count"].as_u64().ok_or("count")? as usize;
    let mut out = Vec::with_capacity(n * width);
    for r in 0..n {
        for c in 0..width {
            let at = start + r * stride + c * size;
            let b = bin.get(at..at + size).ok_or("accessor past the buffer")?;
            out.push(match ct {
                5120 => f64::from(b[0] as i8),
                5121 => f64::from(b[0]),
                5122 => f64::from(i16::from_le_bytes([b[0], b[1]])),
                5123 => f64::from(u16::from_le_bytes([b[0], b[1]])),
                5125 => f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                _ => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            });
        }
    }
    if a.get("normalized").and_then(Value::as_bool) == Some(true) && ct != 5126 {
        return Err("normalized accessors are not read".into());
    }
    Ok((width, out))
}

/// `gltf.load(path)` without the images.
///
/// # Errors
/// Not a glTF 2.0 binary, or an accessor it cannot read.
pub fn load(b: &[u8]) -> Result<Vec<Prim>, String> {
    if b.len() < 12 || &b[0..4] != b"glTF" || u32::from_le_bytes([b[4], b[5], b[6], b[7]]) != 2 {
        return Err("not a glTF 2.0 binary".into());
    }
    let (mut o, mut doc, mut bin): (usize, Option<Value>, &[u8]) = (12, None, &[]);
    while o + 8 <= b.len() {
        let n = u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize;
        let chunk = b.get(o + 8..o + 8 + n).ok_or("chunk past the end")?;
        match &b[o + 4..o + 8] {
            b"JSON" => doc = Some(serde_json::from_slice(chunk).map_err(|e| e.to_string())?),
            b"BIN\0" => bin = chunk,
            _ => {}
        }
        o += 8 + n;
    }
    let doc = doc.ok_or("no JSON chunk")?;
    let mut out = Vec::new();
    let scene = &doc["scenes"][doc.get("scene").and_then(Value::as_u64).unwrap_or(0) as usize];
    let mut stack: Vec<(usize, M4)> = Vec::new();
    for i in scene["nodes"].as_array().into_iter().flatten().rev() {
        stack.push((i.as_u64().unwrap_or(0) as usize, eye4()));
    }
    // depth first, children in order (the reference's recursion)
    while let Some((i, parent)) = stack.pop() {
        let node = &doc["nodes"][i];
        let m = dgemm4(&parent, &matrix(node));
        if let Some(mi) = node.get("mesh").and_then(Value::as_u64) {
            let mesh = &doc["meshes"][mi as usize];
            let mname = mesh.get("name").and_then(Value::as_str).unwrap_or("mesh");
            for (k, pr) in mesh["primitives"].as_array().into_iter().flatten().enumerate() {
                if pr.get("mode").and_then(Value::as_u64).unwrap_or(4) != 4 {
                    continue;
                }
                let at = &pr["attributes"];
                let get = |k: &str| at.get(k).and_then(Value::as_u64).map(|v| v as usize);
                let (_, p) = accessor(&doc, bin, get("POSITION").ok_or("no POSITION")?)?;
                let pts: Vec<[f64; 3]> = p.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
                let m3: [[f64; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|c| m[r][c]));
                let m3t: [[f64; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|c| m3[c][r]));
                let positions: Vec<[f64; 3]> = dgemm3(&pts, &m3t)
                    .into_iter()
                    .map(|v| [v[0] + m[0][3], v[1] + m[1][3], v[2] + m[2][3]])
                    .collect();
                let normals = match get("NORMAL") {
                    Some(ni) => {
                        let (_, nv) = accessor(&doc, bin, ni)?;
                        let rows: Vec<[f64; 3]> = nv.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
                        let inv = inv3(&m3).ok_or("a singular node matrix")?;
                        let mut n = dgemm3(&rows, &inv);
                        for v in &mut n {
                            let l = ((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).sqrt();
                            let d = if l.is_nan() { l } else { l.max(1e-9) };
                            *v = [v[0] / d, v[1] / d, v[2] / d];
                        }
                        Some(n)
                    }
                    None => None,
                };
                let uvs = match get("TEXCOORD_0") {
                    Some(ti) => Some(
                        accessor(&doc, bin, ti)?
                            .1
                            .chunks_exact(2)
                            .map(|c| [c[0], c[1]])
                            .collect(),
                    ),
                    None => None,
                };
                let ii = pr["indices"].as_u64().ok_or("no indices")? as usize;
                let indices: Vec<[i64; 3]> = accessor(&doc, bin, ii)?
                    .1
                    .chunks_exact(3)
                    .map(|c| [c[0] as i64, c[1] as i64, c[2] as i64])
                    .collect();
                out.push(Prim {
                    name: format!("{mname}#{k}"),
                    material: pr.get("material").and_then(Value::as_i64),
                    positions,
                    normals,
                    uvs,
                    indices,
                });
            }
        }
        for c in node
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .rev()
        {
            stack.push((c.as_u64().unwrap_or(0) as usize, m));
        }
    }
    Ok(out)
}
