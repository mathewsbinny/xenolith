//! `bfbc2-model-tools/shapes.py`'s NumPy work in Rust (round PR1b-2-rest2): the matrix products of `Geo.moved`, the
//! per-vertex tangent frames of `Geo.tangents` and the triangle winding tests of `_facing`, `outward` and
//! `fix_winding`. Project OPFOR's WW2 weapon tools build their parts with them, so the values are the NumPy
//! reference's, bit for bit: the products as OpenBLAS computes them on the machine that recorded the WW2 oracle
//! (spec rule XWW2-MOD-1), the rest NumPy's own elementwise operations in its order.
//!
//! | NumPy | here |
//! |---|---|
//! | `(n, 3) @ (3, 3)` for n >= 2 (`dgemm`) | each element `fma(a2, b2, fma(a1, b1, a0 b0))` |
//! | `(1, 3) @ (3, 3)` (`dgemv`) | `fma(a2, b2, fma(a0, b0, a1 b1))` |
//! | `a @ b` of two 3-vectors (`ddot`) | [`ddot`] |
//! | `np.linalg.norm(x, axis=1)`, `np.sum(x, axis=1)` of 3 columns | `((0 + x0) + x1) + x2` (NumPy's pairwise sum under 8 elements) |
//!
//! The solids' builders (`lathe`, `extrude`, `_triangulate`) are plain Python floats (no BLAS), ported as they are.
//! Moved from the suite's `bc2-convert` (round BF43-P4F) for the WW2 weapon parts' producers.

#![allow(
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::doc_markdown,
    clippy::indexing_slicing,
    clippy::cast_precision_loss,
    clippy::needless_range_loop,
    clippy::single_match_else,
    reason = "the NumPy reference's names (a, b, c, n, p, q, t, u, v, pos / ppos) kept for review against it; rows \n              indexed by their own ranges, vertex indexes checked on entry, bones as NumPy's float rows"
)]

/// OpenBLAS' `ddot` for fewer than 16 elements (its kernel's scalar tail, compiled with fused multiply-adds): the
/// first product, then each next one fused onto the sum; the sum starts at +0, so a zero result is +0 (the `+ 0.0`).
#[must_use]
pub fn ddot(a: &[f64], b: &[f64]) -> f64 {
    let mut it = a.iter().zip(b);
    let Some((x, y)) = it.next() else { return 0.0 };
    let mut s = x * y;
    for (x, y) in it {
        s = x.mul_add(*y, s);
    }
    s + 0.0
}

type V3 = [f64; 3];

/// `points @ m` (rows of 3 by a 3 x 3 matrix) as NumPy's OpenBLAS computes it on the reference machine (added to
/// the zeroed output: a zero is +0).
#[must_use]
pub fn matmul(points: &[V3], m: &[V3; 3]) -> Vec<V3> {
    if points.len() == 1 {
        let a = points.first().copied().unwrap_or_default();
        return vec![std::array::from_fn(|j| {
            a[2].mul_add(m[2][j], a[0].mul_add(m[0][j], a[1] * m[1][j])) + 0.0
        })];
    }
    points
        .iter()
        .map(|a| std::array::from_fn(|j| a[2].mul_add(m[2][j], a[1].mul_add(m[1][j], a[0] * m[0][j])) + 0.0))
        .collect()
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `np.cross`.
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// `np.sum(x * y, axis=1)` of one row: NumPy's sum of three, in order, from +0 (so three -0 products sum to +0).
fn sum3(a: V3, b: V3) -> f64 {
    ((0.0 + a[0] * b[0]) + a[1] * b[1]) + a[2] * b[2]
}

/// `np.linalg.norm(x, axis=1)` of one row.
fn norm_row(a: V3) -> f64 {
    sum3(a, a).sqrt()
}

/// Why a mesh was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("index {0} is out of bounds for the {1} vertices")]
pub struct IndexError(pub i64, pub usize);

fn check(tris: &[[i64; 3]], n: usize) -> Result<Vec<[usize; 3]>, IndexError> {
    tris.iter()
        .map(|t| {
            let mut out = [0usize; 3];
            for (o, &w) in out.iter_mut().zip(t) {
                *o = usize::try_from(w).ok().filter(|&w| w < n).ok_or(IndexError(w, n))?;
            }
            Ok(out)
        })
        .collect()
}

/// `Geo.tangents()`: (tangent, binormal) per vertex.
///
/// # Errors
/// A triangle naming a vertex that is not there.
#[allow(
    clippy::indexing_slicing,
    reason = "vertex indexes checked on entry; rows of 3 indexed by 0..3"
)]
pub fn tangents(pos: &[V3], nrm: &[V3], uv: &[[f64; 2]], tris: &[[i64; 3]]) -> Result<(Vec<V3>, Vec<V3>), IndexError> {
    let n = pos.len();
    let tris = check(tris, n.min(nrm.len()).min(uv.len()))?;
    let mut t = vec![[0.0; 3]; n];
    let mut bv = vec![[0.0; 3]; n];
    for &[a, b, c] in &tris {
        let (e1, e2) = (sub(pos[b], pos[a]), sub(pos[c], pos[a]));
        let d1 = [uv[b][0] - uv[a][0], uv[b][1] - uv[a][1]];
        let d2 = [uv[c][0] - uv[a][0], uv[c][1] - uv[a][1]];
        let r = d1[0] * d2[1] - d2[0] * d1[1];
        if r.abs() < 1e-12 {
            continue;
        }
        let dt: V3 = std::array::from_fn(|k| (e1[k] * d2[1] - e2[k] * d1[1]) / r);
        let db: V3 = std::array::from_fn(|k| (e2[k] * d1[0] - e1[k] * d2[0]) / r);
        // t[[a, b, c]] += x: each vertex once, a repeated one too
        let mut seen: Vec<usize> = Vec::with_capacity(3);
        for w in [a, b, c] {
            if seen.contains(&w) {
                continue;
            }
            seen.push(w);
            for k in 0..3 {
                t[w][k] += dt[k];
                bv[w][k] += db[k];
            }
        }
    }
    let nn: Vec<V3> = nrm
        .iter()
        .take(n)
        .map(|v| {
            let l = norm_row(*v).max(1e-12);
            [v[0] / l, v[1] / l, v[2] / l]
        })
        .collect();
    let mut b = Vec::with_capacity(n);
    for (i, ti) in t.iter_mut().enumerate() {
        let ni = nn[i];
        let s = sum3(*ti, ni);
        *ti = std::array::from_fn(|k| ti[k] - ni[k] * s);
        if norm_row(*ti) < 1e-9 {
            // no usable texture gradient: any direction across the normal
            let alt = if ni[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            *ti = cross(ni, alt);
        }
        let l = norm_row(*ti);
        *ti = [ti[0] / l, ti[1] / l, ti[2] / l];
        let c = cross(ni, *ti);
        let mut bi = [-c[0], -c[1], -c[2]];
        if sum3(bi, bv[i]) < 0.0 {
            bi = [-bi[0], -bi[1], -bi[2]]; // mirrored texture: +v runs the other way
        }
        b.push(bi);
    }
    Ok((t, b))
}

/// What a triangle's geometric normal is compared with to decide its winding.
#[derive(Debug, Clone, Copy)]
pub enum Facing {
    /// `_facing(g, normal)`: one direction.
    Normal(V3),
    /// `outward(g, inside_point)`: away from a point (the triangle's middle minus it).
    Outward(V3),
    /// `fix_winding(g)`: the sum of its corners' normals.
    Normals,
}

/// The triangles to turn over (`t[::-1]`): those whose `np.cross(b - a, c - a) @ v < 0`.
///
/// # Errors
/// A triangle naming a vertex that is not there.
#[allow(clippy::indexing_slicing, reason = "vertex indexes checked on entry")]
pub fn turn_over(pos: &[V3], nrm: &[V3], tris: &[[i64; 3]], facing: Facing) -> Result<Vec<bool>, IndexError> {
    let n = match facing {
        Facing::Normals => pos.len().min(nrm.len()),
        _ => pos.len(),
    };
    let tris = check(tris, n)?;
    Ok(tris
        .iter()
        .map(|&[a, b, c]| {
            let (pa, pb, pc) = (pos[a], pos[b], pos[c]);
            let v: V3 = match facing {
                Facing::Normal(v) => v,
                Facing::Outward(p) => std::array::from_fn(|k| ((pa[k] + pb[k]) + pc[k]) / 3.0 - p[k]),
                Facing::Normals => std::array::from_fn(|k| (nrm[a][k] + nrm[b][k]) + nrm[c][k]),
            };
            ddot(&cross(sub(pb, pa), sub(pc, pa)), &v) < 0.0
        })
        .collect())
}

/// Simple solid geometry (`shapes.py`'s `Geo`, `PX2` port).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Geo {
    /// Vertex positions `(x, y, z)`.
    pub pos: Vec<V3>,
    /// Vertex normals.
    pub nrm: Vec<V3>,
    /// Texture coordinates `(u, v)`.
    pub uv: Vec<[f64; 2]>,
    /// Triangle vertex indices.
    pub tris: Vec<[i64; 3]>,
    /// Per-vertex skeleton bone index.
    pub bone: Vec<i64>,
}

impl Geo {
    /// Concatenates another solid onto `self`, shifting its triangle indices.
    pub fn extend(&mut self, other: &Self) {
        let base = self.pos.len() as i64;
        self.pos.extend_from_slice(&other.pos);
        self.nrm.extend_from_slice(&other.nrm);
        self.uv.extend_from_slice(&other.uv);
        self.tris
            .extend(other.tris.iter().map(|&[a, b, c]| [a + base, b + base, c + base]));
        self.bone.extend_from_slice(&other.bone);
    }
}

fn lerp(a: f64, b: f64, f: f64) -> f64 {
    a + (b - a) * f
}

/// Surface of revolution around the line parallel to `+z` through `center` (`shapes.py::lathe`, `PX2`).
///
/// # Errors
/// Returns an error if `wraps == 0` or `segments % wraps != 0`.
pub fn lathe(
    profile: &[[f64; 2]],
    center: [f64; 2],
    rect: [f64; 4],
    segments: usize,
    wraps: usize,
    start: f64,
    closed: bool,
) -> Result<Geo, String> {
    if wraps == 0 || segments == 0 || !segments.is_multiple_of(wraps) {
        return Err(format!(
            "lathe: wraps must be a whole number dividing segments ({wraps}, {segments})"
        ));
    }
    let per = segments / wraps;
    let mut prof: Vec<[f64; 2]> = profile.to_vec();
    if closed && let Some(&first) = profile.first() {
        prof.push(first);
    }
    if prof.len() < 2 {
        return Ok(Geo::default());
    }
    let mut seg_len = vec![0.0f64];
    for w in prof.windows(2) {
        let prev = *seg_len.last().unwrap_or(&0.0);
        seg_len.push(prev + (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]));
    }
    let total = match *seg_len.last().unwrap_or(&0.0) {
        t if t != 0.0 => t,
        _ => 1.0,
    };
    let [u0, v0, u1, v1] = rect;
    let [cx, cy] = center;
    let mut g = Geo::default();
    for k in 0..prof.len() - 1 {
        let [za, ra] = prof[k];
        let [zb, rb] = prof[k + 1];
        let (dz, dr) = (zb - za, rb - ra);
        let ln = match dz.hypot(dr) {
            l if l != 0.0 => l,
            _ => 1.0,
        };
        let (nz, nr) = (-dr / ln, dz / ln);
        for w in 0..wraps {
            let base = g.pos.len() as i64;
            for j in 0..=per {
                let a = start + 2.0 * std::f64::consts::PI * ((w * per + j) as f64) / (segments as f64);
                let (sa, ca) = a.sin_cos();
                for (z, r, sl) in [(za, ra, seg_len[k]), (zb, rb, seg_len[k + 1])] {
                    g.pos.push([cx + r * ca, cy + r * sa, z]);
                    g.nrm.push([nr * ca, nr * sa, nz]);
                    g.uv.push([lerp(u0, u1, j as f64 / per as f64), lerp(v0, v1, sl / total)]);
                    g.bone.push(0);
                }
            }
            for j in 0..per as i64 {
                let (a, b) = (base + 2 * j, base + 2 * j + 1);
                let (c, d) = (base + 2 * (j + 1), base + 2 * (j + 1) + 1);
                g.tris.push([a, c, b]);
                g.tris.push([b, c, d]);
            }
        }
    }
    Ok(g)
}

/// Ear-clipping triangulation of a simple 2D polygon (`shapes.py::_triangulate`, `PX2`).
#[must_use]
pub fn triangulate(poly: &[[f64; 2]]) -> Vec<[usize; 3]> {
    let n = poly.len();
    if n < 3 {
        return Vec::new();
    }
    let mut idx: Vec<usize> = (0..n).collect();
    let area: f64 = (0..n)
        .map(|i| {
            let next = (i + 1) % n;
            poly[i][0] * poly[next][1] - poly[next][0] * poly[i][1]
        })
        .sum();
    if area < 0.0 {
        idx.reverse();
    }
    let cross2 = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut out = Vec::with_capacity(n.saturating_sub(2));
    for _ in 0..10_000 {
        if idx.len() <= 3 {
            break;
        }
        let mut clipped = false;
        let len = idx.len();
        for k in 0..len {
            let i = idx[(k + len - 1) % len];
            let j = idx[k];
            let l = idx[(k + 1) % len];
            if cross2(poly[i], poly[j], poly[l]) <= 1e-15 {
                continue;
            }
            let inside = idx.iter().any(|&m| {
                m != i
                    && m != j
                    && m != l
                    && cross2(poly[i], poly[j], poly[m]) >= 0.0
                    && cross2(poly[j], poly[l], poly[m]) >= 0.0
                    && cross2(poly[l], poly[i], poly[m]) >= 0.0
            });
            if inside {
                continue;
            }
            out.push([i, j, l]);
            idx.remove(k);
            clipped = true;
            break;
        }
        if !clipped {
            break;
        }
    }
    if idx.len() == 3 {
        out.push([idx[0], idx[1], idx[2]]);
    }
    out
}

/// Extruded slab along `'x'` or `'z'` (`shapes.py::extrude`, `PX2`).
#[must_use]
pub fn extrude<F: Fn(f64, f64) -> f64>(
    outline: &[[f64; 2]],
    half: F,
    side_rect: [f64; 4],
    side_box: [f64; 4],
    edge_rect: [f64; 4],
    axis_x: bool,
    center: f64,
) -> Geo {
    let [u0, v0, u1, v1] = side_rect;
    let [a0, b0, a1, b1] = side_box;
    let tri = triangulate(outline);
    let place = |a: f64, b: f64, s: f64| -> V3 { if axis_x { [center + s, b, a] } else { [a, b, center + s] } };
    let face_uv =
        |a: f64, b: f64| -> [f64; 2] { [lerp(u0, u1, (a - a0) / (a1 - a0)), lerp(v0, v1, (b - b0) / (b1 - b0))] };
    let nax: V3 = if axis_x { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
    let frame_dot: f64 = if axis_x { -1.0 } else { 1.0 };
    let mut g = Geo::default();
    for sgn in [1.0f64, -1.0] {
        let pos: Vec<V3> = outline.iter().map(|&[a, b]| place(a, b, sgn * half(a, b))).collect();
        let uv: Vec<[f64; 2]> = outline.iter().map(|&[a, b]| face_uv(a, b)).collect();
        let nrm: Vec<V3> = vec![[sgn * nax[0], sgn * nax[1], sgn * nax[2]]; pos.len()];
        let keep = (sgn > 0.0) == (frame_dot > 0.0);
        let tris: Vec<[i64; 3]> = tri
            .iter()
            .map(|&[i, j, k]| {
                if keep {
                    [i as i64, j as i64, k as i64]
                } else {
                    [k as i64, j as i64, i as i64]
                }
            })
            .collect();
        let bone = vec![0; pos.len()];
        g.extend(&Geo {
            pos,
            nrm,
            uv,
            tris,
            bone,
        });
    }
    let n = outline.len();
    let mut per = vec![0.0f64];
    for k in 0..n {
        let (a, b) = (outline[k], outline[(k + 1) % n]);
        let prev = *per.last().unwrap_or(&0.0);
        per.push(prev + (b[0] - a[0]).hypot(b[1] - a[1]));
    }
    let total = match *per.last().unwrap_or(&0.0) {
        t if t != 0.0 => t,
        _ => 1.0,
    };
    let [eu0, ev0, eu1, ev1] = edge_rect;
    let ccw: f64 = (0..n)
        .map(|k| outline[k][0] * outline[(k + 1) % n][1] - outline[(k + 1) % n][0] * outline[k][1])
        .sum();
    for k in 0..n {
        let ([pa, pb], [qa, qb]) = (outline[k], outline[(k + 1) % n]);
        let (da, db) = (qa - pa, qb - pb);
        let ln = match da.hypot(db) {
            l if l != 0.0 => l,
            _ => 1.0,
        };
        let (oa, ob) = if ccw > 0.0 {
            (db / ln, -da / ln)
        } else {
            (-db / ln, da / ln)
        };
        let nv = if axis_x { [0.0, ob, oa] } else { [oa, ob, 0.0] };
        let quad = vec![
            place(pa, pb, half(pa, pb)),
            place(qa, qb, half(qa, qb)),
            place(qa, qb, -half(qa, qb)),
            place(pa, pb, -half(pa, pb)),
        ];
        let uv = vec![
            [lerp(eu0, eu1, per[k] / total), ev0],
            [lerp(eu0, eu1, per[k + 1] / total), ev0],
            [lerp(eu0, eu1, per[k + 1] / total), ev1],
            [lerp(eu0, eu1, per[k] / total), ev1],
        ];
        let mut tris = vec![[0, 1, 2], [0, 2, 3]];
        if let Ok(flips) = turn_over(&quad, &[], &tris, Facing::Normal(nv)) {
            for (t, flip) in tris.iter_mut().zip(flips) {
                if flip {
                    t.reverse();
                }
            }
        }
        g.extend(&Geo {
            pos: quad,
            nrm: vec![nv; 4],
            uv,
            tris,
            bone: vec![0; 4],
        });
    }
    g
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn products_and_windings() {
        let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        assert_eq!(matmul(&[[1.0, 2.0, 3.0]], &id), vec![[1.0, 2.0, 3.0]]);
        assert_eq!(matmul(&[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]], &id).len(), 2);
        let pos = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let up = turn_over(&pos, &[], &[[0, 1, 2]], Facing::Normal([0.0, 0.0, 1.0])).unwrap();
        let down = turn_over(&pos, &[], &[[0, 1, 2]], Facing::Normal([0.0, 0.0, -1.0])).unwrap();
        assert_eq!((up, down), (vec![false], vec![true]));
        assert!(turn_over(&pos, &[], &[[0, 1, 3]], Facing::Normals).is_err());
    }

    #[test]
    fn px2_lathe_triangulate_and_extrude() {
        let cyl = lathe(
            &[[0.0, 1.0], [2.0, 1.0]],
            [0.0, 0.0],
            [0.0, 0.0, 1.0, 1.0],
            8,
            1,
            0.0,
            false,
        )
        .unwrap();
        assert_eq!(cyl.pos.len(), 18);
        assert_eq!(cyl.tris.len(), 16);
        let sq = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        assert_eq!(triangulate(&sq).len(), 2);
        let slab = extrude(
            &sq,
            |_, _| 0.5,
            [0.0, 0.0, 1.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            true,
            0.0,
        );
        // 2 faces (2 tris each) + 4 rim quads (2 tris each) = 12 tris
        assert_eq!(slab.tris.len(), 12);
    }
}
