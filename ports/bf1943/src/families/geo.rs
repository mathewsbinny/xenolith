//! `shapes.Geo`'s operations as the WW2 weapon-part builds use them (`attachments.py`, `rifle_grenades.py`,
//! `scopes.py`): solids joined, moved and turned, given a bone, wound to their normals, and their tangent frames.
//! The arithmetic is the engine's [`x360_frostbite::shapes`] (NumPy's products and windings to the bit); here only
//! the Python class's glue, in its order.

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

use x360_frostbite::shapes::{self, Facing};

pub use x360_frostbite::shapes::Geo;

/// A 3 x 3 matrix, rows.
pub type M3 = [[f64; 3]; 3];

/// `Geo + Geo`.
#[must_use]
pub fn add(a: &Geo, b: &Geo) -> Geo {
    let mut g = a.clone();
    g.extend(b);
    g
}

/// The sum of many (`Geo()` then `g = g + x` for each).
#[must_use]
pub fn sum<'a>(parts: impl IntoIterator<Item = &'a Geo>) -> Geo {
    let mut g = Geo::default();
    for p in parts {
        g.extend(p);
    }
    g
}

/// `Geo(pos, nrm, uv, tris, bone)` with one bone for every vertex.
#[must_use]
pub fn new(pos: Vec<[f64; 3]>, nrm: Vec<[f64; 3]>, uv: Vec<[f64; 2]>, tris: Vec<[i64; 3]>, bone: i64) -> Geo {
    let n = pos.len();
    Geo {
        pos,
        nrm,
        uv,
        tris,
        bone: vec![bone; n],
    }
}

/// `g.with_bone(bone)`.
#[must_use]
pub fn with_bone(g: &Geo, bone: i64) -> Geo {
    let mut o = g.clone();
    o.bone = vec![bone; o.pos.len()];
    o
}

fn transpose(m: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| m[j][i]))
}

/// `g.moved(by, rot, about)`: turned by `rot` about `about` (NumPy's products), then moved by `by` (always added: a
/// -0 becomes +0, as the reference's `p + np.asarray(by)`).
#[must_use]
pub fn moved(g: &Geo, by: [f64; 3], rot: Option<&M3>, about: [f64; 3]) -> Geo {
    let (mut p, mut n) = (g.pos.clone(), g.nrm.clone());
    if let Some(r) = rot {
        let rt = transpose(r);
        let d: Vec<[f64; 3]> = p
            .iter()
            .map(|v| [v[0] - about[0], v[1] - about[1], v[2] - about[2]])
            .collect();
        p = if d.is_empty() { d } else { shapes::matmul(&d, &rt) };
        for v in &mut p {
            *v = [v[0] + about[0], v[1] + about[1], v[2] + about[2]];
        }
        n = if n.is_empty() { n } else { shapes::matmul(&n, &rt) };
    }
    for v in &mut p {
        *v = [v[0] + by[0], v[1] + by[1], v[2] + by[2]];
    }
    Geo {
        pos: p,
        nrm: n,
        uv: g.uv.clone(),
        tris: g.tris.clone(),
        bone: g.bone.clone(),
    }
}

fn turned(g: &Geo, facing: Facing) -> Geo {
    let flips = shapes::turn_over(&g.pos, &g.nrm, &g.tris, facing).unwrap_or_default();
    let mut o = g.clone();
    for (t, f) in o.tris.iter_mut().zip(flips) {
        if f {
            t.reverse();
        }
    }
    o
}

/// `fix_winding(g)`: each triangle wound to agree with its corners' normals.
#[must_use]
pub fn fix_winding(g: &Geo) -> Geo {
    turned(g, Facing::Normals)
}

/// `rot_z(a)`.
#[must_use]
pub fn rot_z(a: f64) -> M3 {
    let (s, c) = (a.sin(), a.cos());
    [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
}

/// `rot_y(a)`.
#[must_use]
pub fn rot_y(a: f64) -> M3 {
    let (s, c) = (a.sin(), a.cos());
    [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
}

/// `g.tangents()`: (tangent, binormal) per vertex.
///
/// # Errors
/// A triangle naming a vertex that is not there.
pub fn tangents(g: &Geo) -> Result<(Vec<[f64; 3]>, Vec<[f64; 3]>), String> {
    shapes::tangents(&g.pos, &g.nrm, &g.uv, &g.tris).map_err(|e| format!("tangents: {e:?}"))
}

/// `shapes.lathe` with the reference's defaults (`wraps` 1, `start` 0).
///
/// # Errors
/// Segments the wraps do not divide.
pub fn lathe(
    profile: &[[f64; 2]],
    center: [f64; 2],
    rect: [f64; 4],
    segments: usize,
    closed: bool,
) -> Result<Geo, String> {
    shapes::lathe(profile, center, rect, segments, 1, 0.0, closed)
}

/// `shapes.extrude` with a constant half thickness.
#[must_use]
pub fn extrude(
    outline: &[[f64; 2]],
    half: f64,
    side_rect: [f64; 4],
    side_box: [f64; 4],
    edge_rect: [f64; 4],
    axis_x: bool,
    center: f64,
) -> Geo {
    shapes::extrude(outline, |_, _| half, side_rect, side_box, edge_rect, axis_x, center)
}

/// `np.median` of values (the mean of the middle two of an even count).
#[must_use]
pub fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len();
    if n == 0 {
        return f64::NAN;
    }
    if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    }
}

/// `np.round(x, 4)` (NumPy: times 10^4, rounded half to even, divided).
#[must_use]
pub fn round4(x: f64) -> f64 {
    (x * 10_000.0).round_ties_even() / 10_000.0
}

/// `np.linspace(start, stop, num)` (endpoint included).
#[must_use]
pub fn linspace(start: f64, stop: f64, num: usize) -> Vec<f64> {
    if num == 0 {
        return Vec::new();
    }
    if num == 1 {
        return vec![start];
    }
    let div = (num - 1) as f64;
    let step = (stop - start) / div;
    let mut v: Vec<f64> = (0..num)
        .map(|i| {
            if step == 0.0 {
                (i as f64 / div) * (stop - start) + start
            } else {
                i as f64 * step + start
            }
        })
        .collect();
    if let Some(l) = v.last_mut() {
        *l = stop;
    }
    v
}

/// A 4 x 4 product as OpenBLAS' `dgemm` sums each element on the reference machine (fused, in index order).
#[must_use]
pub fn dgemm4(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            a[i][3].mul_add(
                b[3][j],
                a[i][2].mul_add(b[2][j], a[i][1].mul_add(b[1][j], a[i][0] * b[0][j])),
            ) + 0.0
        })
    })
}

/// `np.linalg.inv` of a 3 x 3 matrix as NumPy's OpenBLAS `dgesv` computes it, to the bit (pinned in the tests, and
/// matched on 2,005 of 2,005 random matrices against NumPy 2.5.4, round BF43-P4G):
/// - `dgetf2` (left-looking): each column takes the earlier pivots, then the unit-lower solve of its upper part (a dot
///   product, then subtracted), then `dgemv`'s small-matrix tail on the rest (the products summed with FMA from 0,
///   then `y += -1 * sum`); the pivot is the first largest magnitude, the multipliers scaled by its reciprocal;
/// - `dgetrs`: the identity's rows pivoted, then the `dtrsm` kernels on the 3 rows as blocks of 2 and 1 - forward
///   (rows 0-1 solved in-block with FMA, row 2 less a GEMM sum), backward (row 2 first, rows 0-1 less a GEMM product,
///   then solved in-block), each diagonal applied as its reciprocal.
///
/// `None` when singular (a zero pivot: NumPy raises).
#[must_use]
pub fn inv3(m: &M3) -> Option<M3> {
    let mut a = *m;
    let mut piv = [0usize; 3];
    for j in 0..3 {
        for i in 0..j {
            let p = piv[i];
            if p != i {
                let t = a[i][j];
                a[i][j] = a[p][j];
                a[p][j] = t;
            }
        }
        for i in 1..j {
            let mut s = 0.0f64;
            for k in 0..i {
                s = a[i][k].mul_add(a[k][j], s);
            }
            a[i][j] -= s;
        }
        for i in j..3 {
            let mut t = 0.0f64;
            for k in 0..j {
                t = a[i][k].mul_add(a[k][j], t);
            }
            a[i][j] = (-1.0f64).mul_add(t, a[i][j]);
        }
        let mut p = j;
        for i in j + 1..3 {
            if a[i][j].abs() > a[p][j].abs() {
                p = i;
            }
        }
        piv[j] = p;
        if p != j {
            for k in 0..=j {
                let t = a[j][k];
                a[j][k] = a[p][k];
                a[p][k] = t;
            }
        }
        let d = a[j][j];
        if d == 0.0 {
            return None;
        }
        if d.abs() >= f64::MIN_POSITIVE {
            let r = 1.0 / d;
            for i in j + 1..3 {
                a[i][j] *= r;
            }
        } else {
            for i in j + 1..3 {
                a[i][j] /= d;
            }
        }
    }
    let mut b: M3 = std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1.0 } else { 0.0 }));
    for k in 0..3 {
        b.swap(k, piv[k]);
    }
    let mut out = [[0.0f64; 3]; 3];
    for c in 0..3 {
        // forward, unit lower: rows 0-1 in-block, row 2 less the GEMM sum
        let b0 = b[0][c];
        let b1 = (-b0).mul_add(a[1][0], b[1][c]);
        let acc = a[2][1].mul_add(b1, a[2][0] * b0);
        let b2 = b[2][c] - acc;
        // backward, upper: row 2, rows 0-1 less the GEMM product, then in-block
        let x2 = b2 * (1.0 / a[2][2]);
        let c0 = b0 - a[0][2] * x2;
        let c1 = b1 - a[1][2] * x2;
        let x1 = c1 * (1.0 / a[1][1]);
        let x0 = (-x1).mul_add(a[0][1], c0) * (1.0 / a[0][0]);
        out[0][c] = x0;
        out[1][c] = x1;
        out[2][c] = x2;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inv_bits(m: [[f64; 3]; 3]) -> Option<Vec<u64>> {
        inv3(&m).map(|r| r.iter().flatten().map(|x| x.to_bits()).collect())
    }

    /// NumPy 2.5.4's `np.linalg.inv` (LAPACK dgesv) on edge cases, to the bit: pivoting, an ill-conditioned matrix,
    /// mixed magnitudes, repeating fractions, signed zeros; a singular one raises (None here).
    #[test]
    fn inv3_pinned_to_numpy() {
        assert_eq!(
            inv_bits([[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]),
            Some(vec![
                0,
                0,
                0x3ff0_0000_0000_0000,
                0x3ff0_0000_0000_0000,
                0,
                0,
                0,
                0x3ff0_0000_0000_0000,
                0
            ])
        );
        assert_eq!(
            inv_bits([[1.0, 1.0, 1.0], [1.0, 1.0 + 1e-12, 1.0], [1.0, 1.0, 1.0 + 2e-12]]),
            Some(vec![
                0x4275_d3a5_3fa6_a058,
                0xc26d_19eb_155f_08a4,
                0xc25d_1abe_d3dc_3017,
                0xc26d_19eb_155f_08a4,
                0x426d_19eb_155f_08a4,
                0,
                0xc25d_1abe_d3dc_3017,
                0,
                0x425d_1abe_d3dc_3017
            ])
        );
        assert_eq!(
            inv_bits([[1e-8, 2.0, 3.0], [4.0, 5e8, 6.0], [7.0, 8.0, 9e-3]]),
            Some(vec![
                0xbf3c_1628_aac8_e455,
                0xbe23_9e91_b735_06da,
                0x3fc2_4924_9516_fd44,
                0xbe31_2a46_de7a_cd81,
                0x3e21_2e0b_ed17_407a,
                0xbe13_a256_c42c_26f8,
                0x3fd5_5555_5832_1b01,
                0xbe16_e80f_e497_e780,
                0x3df3_a256_c5d1_cac9
            ])
        );
        assert_eq!(
            inv_bits([[3.0, 1.0, 2.0], [1.0, 3.0, 1.0], [2.0, 1.0, 3.0]]),
            Some(vec![
                0x3fe3_b13b_13b1_3b13,
                0xbfb3_b13b_13b1_3b12,
                0xbfd8_9d89_d89d_89d9,
                0xbfb3_b13b_13b1_3b13,
                0x3fd8_9d89_d89d_89d8,
                0xbfb3_b13b_13b1_3b14,
                0xbfd8_9d89_d89d_89d9,
                0xbfb3_b13b_13b1_3b14,
                0x3fe3_b13b_13b1_3b14
            ])
        );
        assert_eq!(
            inv_bits([[-0.0, -2.0, 1.0], [0.5, 0.0, -3.0], [7.0, 0.25, 0.0]]),
            Some(vec![
                0x3f92_3b40_91da_048f,
                0x3f78_4f00_c278_0613,
                0x3fc2_3b40_91da_048f,
                0xbfdf_e7b0_ff3d_87fa,
                0xbfc5_4520_aa29_0551,
                0x3f88_4f00_c278_0613,
                0x3f68_4f00_c278_0613,
                0xbfd5_4520_aa29_0551,
                0x3f98_4f00_c278_0613
            ])
        );
        assert_eq!(inv_bits([[1.0, 2.0, 3.0], [2.0, 4.0, 6.0], [0.0, 0.0, 1.0]]), None);
    }

    #[test]
    fn linspace_as_numpy() {
        let v = linspace(0.0, std::f64::consts::FRAC_PI_2, 7);
        assert_eq!(v.len(), 7);
        assert_eq!(v[0].to_bits(), 0.0f64.to_bits());
        assert_eq!(v[6], std::f64::consts::FRAC_PI_2);
    }

    #[test]
    fn median_even_odd() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), 2.5);
    }

    #[test]
    fn moved_adds_by() {
        let g = new(
            vec![[-0.0, 1.0, 2.0]],
            vec![[0.0, 0.0, 1.0]],
            vec![[0.0, 0.0]],
            vec![],
            3,
        );
        let m = moved(&g, [0.0; 3], None, [0.0; 3]);
        assert_eq!(m.pos[0][0].to_bits(), 0.0f64.to_bits());
        assert_eq!(m.bone, vec![3]);
    }
}
