//! `grime.py --apply`: the grime pass. BFBC2's own weapon textures carry painted grit - dirt, scratches, darkened
//! creases, worn edges - that the free models' clean maps lack. Only the custom assets are weathered (the user's
//! cosmetic ruling, `CUSTOM_LABELS`): the M1897 and Type 38 + Type 30 free models, our rifle grenades and the Shin
//! Gunto repaint, all of the weapon class. The tool's own output is kept beside the weathered map as
//! `<name>.res.orig`, with the pass's record `<name>.res.grime.json`.
//!
//! Measures ([`measure`]), on the painted texels (luminance over 12) at the level whose longer side is at most 1024:
//! fine contrast, the mean |Laplacian| of luminance; local variation, the median standard deviation of 8 x 8 blocks.
//! The class target is the median of DICE's textures of the class ([`WEAPON_REFS`]). A map needs grime under 75 % of
//! the target's fine contrast; it is weathered ([`weather`]: DICE's `Dt_Dirt_002`, `BrushedMetal` and the Vietnam
//! accessories' `Scratches_01_M` tiled across it, creases darkened from the `_S` map's occlusion) at the strength a
//! bisection finds ([`tune`]), at most 2.2, then encoded with the darkening budget enforced after DXT1
//! ([`encode_limited`]).
//!
//! Every value is NumPy's: a picture times a 3-vector in OpenBLAS `dgemv`'s order (`fma(a2, w2, fma(a0, w0, a1 *
//! w1))`), a whole-array mean as one pairwise sum of the values in memory order (a boolean selection, an `(n, 3)`
//! copy), an 8 x 8 block's sum over axes (1, 3) as its rows' pairwise sums added in order, `cumsum` in order, and
//! every element-wise step in the Python's own order. The map survey (Wake Island's textures), the non-custom items
//! (`restore_owned`: nothing to undo in a fresh build) and the before / after sheet are not ported.

#![allow(
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::needless_range_loop,
    clippy::float_cmp,
    clippy::too_many_arguments,
    clippy::doc_markdown,
    clippy::suboptimal_flops,
    clippy::unreadable_literal,
    clippy::manual_midpoint,
    reason = "the Python reference's names, indexes (checked by its shapes) and float arithmetic in its own order, \
              kept for review against it"
)]

use x360_frostbite::picture::pairwise_sum;
use x360_frostbite::shader::pyrepr::float_repr;
use x360_frostbite::texcheck;
use x360_frostbite::texwrite;

use super::fail;
use crate::Bf1943Error;

/// A read of the game copy that must succeed (`Ctx::stock`).
pub type Stock<'a> = dyn Fn(&str) -> Result<Vec<u8>, Bf1943Error> + 'a;

/// DICE's weapon textures (the weapon class's target: their medians).
pub const WEAPON_REFS: [&str; 8] = [
    "objects/weapons/handheld/beach/m1garand/textures/us_garand_cm",
    "objects/weapons/handheld/beach/m1911a1/textures/us_m1911a1_pistol_cm",
    "objects/weapons/handheld/beach/jap_type5/textures/jap_type5_d",
    "objects/weapons/handheld/beach/jap_nambu_pistol/textures/pistol_d",
    "objects/weapons/handheld/beach/m18/textures/us_m18_cm",
    "objects/weapons/handheld/beach/expack/textures/us_explosive_tnt_d",
    "objects/weapons/handheld/vietnam/common/accesories_d",
    "objects/weapons/handheld/vietnam/nam_shg_870/870mcs_d",
];

/// The weathering's sources: grain, scratches, broad patches.
pub const SOURCES: [&str; 3] = [
    "textures/_general/dt_dirt_002",
    "textures/metal/brushedmetal",
    "objects/weapons/handheld/vietnam/common/scratches_01_m",
];

const NEEDS: f64 = 0.75;
/// The pass's strongest weathering.
pub const MAX_STRENGTH: f64 = 2.2;
const MAX_DARKEN: f64 = 0.15;
const LUMA: [f64; 3] = [0.299, 0.587, 0.114];
const LINEAR: [f64; 3] = [0.2126, 0.7152, 0.0722];

/// A float picture, `h` rows of `w` texels of `c` channels (NumPy's `(h, w, c)` C order).
#[derive(Debug, Clone, PartialEq)]
pub struct Img {
    /// Rows.
    pub h: usize,
    /// Columns.
    pub w: usize,
    /// Channels.
    pub c: usize,
    /// The values.
    pub v: Vec<f64>,
}

impl Img {
    /// A black picture.
    #[must_use]
    pub fn new(h: usize, w: usize, c: usize) -> Self {
        Self {
            h,
            w,
            c,
            v: vec![0.0; h * w * c],
        }
    }

    /// Channel `k` of texel (y, x).
    #[must_use]
    pub fn at(&self, y: usize, x: usize, k: usize) -> f64 {
        self.v[(y * self.w + x) * self.c + k]
    }

    fn px(&self, i: usize) -> [f64; 3] {
        let o = i * self.c;
        [self.v[o], self.v[o + 1], self.v[o + 2]]
    }
}

/// A decoded texture: its header (eight u32), level 0's colour and its alpha when any texel is transparent.
#[derive(Debug, Clone)]
pub struct Decoded {
    /// The ITexture header.
    pub header: [u32; 8],
    /// Level 0, RGB, as floats.
    pub rgb: Img,
    /// DXT5's alpha, or DXT1's 1-bit alpha when a texel is transparent.
    pub alpha: Option<Vec<i64>>,
}

/// `header(b)`: the ITexture header's offset (0, or the first `03 00 00 00` from byte 32) and its eight values.
fn header(b: &[u8]) -> Option<(usize, [u32; 8])> {
    let o = if b.get(..4) == Some(&[3, 0, 0, 0][..]) {
        0
    } else {
        32 + b.get(32..)?.windows(4).position(|w| w == [3, 0, 0, 0])?
    };
    let mut h = [0u32; 8];
    for (k, v) in h.iter_mut().enumerate() {
        let p = o + 4 * k;
        *v = u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?);
    }
    Some((o, h))
}

/// `decode(b)`.
///
/// # Errors
/// A texture the decoder does not read.
pub fn decode(b: &[u8]) -> Result<Decoded, Bf1943Error> {
    let Some((o, h)) = header(b) else {
        return fail("grime: not a texture");
    };
    let lvl = b.get(o + texwrite::HEADER..).unwrap_or(&[]);
    let (w, hh) = (h[4] as usize, h[5] as usize);
    let Some((rows, cols, px)) = texcheck::decode(lvl, w as i64, hh as i64, h[2]) else {
        return fail(format!("grime: a {w} x {hh} level of format {} not decoded", h[2]));
    };
    let (oh, ow) = (hh.min(rows), w.min(cols));
    let mut rgb = Img::new(oh, ow, 3);
    for y in 0..oh {
        for x in 0..ow {
            let p = px[y * cols + x];
            for k in 0..3 {
                rgb.v[(y * ow + x) * 3 + k] = f64::from(p[k]);
            }
        }
    }
    let alpha = match h[2] {
        2 => texwrite::alpha5(lvl, w, hh),
        0 => texwrite::alpha1(lvl, w, hh).filter(|a| a.contains(&0)),
        _ => None,
    };
    Ok(Decoded { header: h, rgb, alpha })
}

/// `a @ w` for an RGB texel, as OpenBLAS `dgemv` computes it on the oracle machine.
#[must_use]
pub fn dot3(a: [f64; 3], w: [f64; 3]) -> f64 {
    a[2].mul_add(w[2], a[0].mul_add(w[0], a[1] * w[1]))
}

/// NumPy's sum of a whole contiguous run (the identity 0 plus its pairwise sum).
fn sum(a: &[f64]) -> f64 {
    0.0 + pairwise_sum(a)
}

fn mean(a: &[f64]) -> f64 {
    sum(a) / a.len() as f64
}

/// `np.median` of a 1-D array.
fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (0.0 + v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// `at_1024(img)`: halved (the 2 x 2 means) while the longer side is over 1024.
fn at_1024(img: &Img) -> Img {
    let mut cur = img.clone();
    while cur.h.max(cur.w) > 1024 {
        let (h, w, c) = (cur.h / 2, cur.w / 2, cur.c);
        let mut n = Img::new(h, w, c);
        for y in 0..h {
            for x in 0..w {
                for k in 0..c {
                    n.v[(y * w + x) * c + k] = (cur.at(2 * y, 2 * x, k)
                        + cur.at(2 * y + 1, 2 * x, k)
                        + cur.at(2 * y, 2 * x + 1, k)
                        + cur.at(2 * y + 1, 2 * x + 1, k))
                        / 4.0;
                }
            }
        }
        cur = n;
    }
    cur
}

/// `measure(img)`: (fine contrast, local variation).
#[must_use]
pub fn measure(img: &Img) -> (f64, f64) {
    const K: usize = 8;
    let a = at_1024(img);
    let (gh, gw) = (a.h, a.w);
    let g: Vec<f64> = (0..gh * gw).map(|i| dot3(a.px(i), LUMA)).collect();
    let at = |y: usize, x: usize| g[y * gw + x];
    let mut lap = Vec::new();
    for y in 1..gh.saturating_sub(1) {
        for x in 1..gw.saturating_sub(1) {
            let c = at(y, x);
            if c > 12.0 {
                lap.push((4.0 * c - at(y - 1, x) - at(y + 1, x) - at(y, x - 1) - at(y, x + 1)).abs());
            }
        }
    }
    let fine = if lap.is_empty() { 0.0 } else { mean(&lap) };
    let (bh, bw) = (gh / K, gw / K);
    let mut stds = Vec::new();
    for by in 0..bh {
        for bx in 0..bw {
            let row = |r: usize| &g[(by * K + r) * gw + bx * K..(by * K + r) * gw + bx * K + K];
            if !(0..K).all(|r| row(r).iter().all(|&v| v > 12.0)) {
                continue;
            }
            let mut s = 0.0;
            for r in 0..K {
                s += pairwise_sum(row(r));
            }
            let m = s / 64.0;
            let mut s2 = 0.0;
            for r in 0..K {
                let d: Vec<f64> = row(r)
                    .iter()
                    .map(|&v| {
                        let d = v - m;
                        d * d
                    })
                    .collect();
                s2 += pairwise_sum(&d);
            }
            stds.push((s2 / 64.0).sqrt());
        }
    }
    let local = if stds.is_empty() { 0.0 } else { median(stds) };
    (fine, local)
}

/// The weapon class's target (the medians of [`WEAPON_REFS`]' measures).
///
/// # Errors
/// A reference texture missing from the game copy, or not decoded.
pub fn weapon_target(read: &Stock<'_>) -> Result<(f64, f64), Bf1943Error> {
    let mut f = Vec::new();
    let mut l = Vec::new();
    for n in WEAPON_REFS {
        let m = measure(&decode(&read(&format!("{n}.res"))?)?.rgb);
        f.push(m.0);
        l.push(m.1);
    }
    Ok((median(f), median(l)))
}

/// `tiled(src, (h, w), fine=2)`: halved (the 2 x 2 means), then repeated across `h` x `w`.
fn tiled(src: &Img, h: usize, w: usize) -> Img {
    let (sh, sw, c) = (src.h / 2, src.w / 2, src.c);
    let mut d = Img::new(sh, sw, c);
    for y in 0..sh {
        for x in 0..sw {
            for k in 0..c {
                d.v[(y * sw + x) * c + k] = (0.0
                    + src.at(2 * y, 2 * x, k)
                    + src.at(2 * y, 2 * x + 1, k)
                    + src.at(2 * y + 1, 2 * x, k)
                    + src.at(2 * y + 1, 2 * x + 1, k))
                    / 4.0;
            }
        }
    }
    let mut out = Img::new(h, w, c);
    for y in 0..h {
        for x in 0..w {
            for k in 0..c {
                out.v[(y * w + x) * c + k] = d.at(y % sh, x % sw, k);
            }
        }
    }
    out
}

/// `blur(a, r)`: a box blur of radius `r` (edge-padded, through the cumulative sums).
pub(super) fn blur(a: &Img, r: usize) -> Img {
    let k = 2 * r + 1;
    let (ph, pw, c) = (a.h + 2 * r, a.w + 2 * r, a.c);
    // the padded sums, with a zero row and column in front
    let (ch, cw) = (ph + 1, pw + 1);
    let mut cs = vec![0.0f64; ch * cw * c];
    for y in 0..ph {
        let sy = y.saturating_sub(r).min(a.h - 1);
        for x in 0..pw {
            let sx = x.saturating_sub(r).min(a.w - 1);
            for q in 0..c {
                let up = if y > 0 { cs[(y * cw + x + 1) * c + q] } else { 0.0 };
                cs[((y + 1) * cw + x + 1) * c + q] = if y > 0 { up + a.at(sy, sx, q) } else { a.at(sy, sx, q) };
            }
        }
    }
    for y in 0..ph {
        for x in 1..pw {
            for q in 0..c {
                let left = cs[((y + 1) * cw + x) * c + q];
                cs[((y + 1) * cw + x + 1) * c + q] += left;
            }
        }
    }
    let at = |y: usize, x: usize, q: usize| cs[(y * cw + x) * c + q];
    let kk = (k * k) as f64;
    let mut out = Img::new(a.h, a.w, c);
    for y in 0..a.h {
        for x in 0..a.w {
            for q in 0..c {
                out.v[(y * a.w + x) * c + q] =
                    (at(y + k, x + k, q) - at(y, x + k, q) - at(y + k, x, q) + at(y, x, q)) / kk;
            }
        }
    }
    out
}

/// `curvature(nrm)`: + on convex edges, - in creases.
fn curvature(nrm: &Img) -> Img {
    let (h, w) = (nrm.h, nrm.w);
    let n = |y: usize, x: usize, k: usize| nrm.at(y, x, k) / 127.5 - 1.0;
    let mut div = Img::new(h, w, 1);
    if w > 2 {
        for y in 0..h {
            for x in 1..w - 1 {
                div.v[y * w + x] += (n(y, x + 1, 0) - n(y, x - 1, 0)) / 2.0;
            }
        }
    }
    if h > 2 {
        for y in 1..h - 1 {
            for x in 0..w {
                div.v[y * w + x] -= (n(y + 1, x, 1) - n(y - 1, x, 1)) / 2.0;
            }
        }
    }
    let mut b = blur(&div, 1);
    for v in &mut b.v {
        *v = (*v * 4.0).clamp(-1.0, 1.0);
    }
    b
}

fn clip(x: f64, lo: f64, hi: f64) -> f64 {
    x.max(lo).min(hi)
}

/// The weathering's layers for one map size (they do not depend on the strength).
pub struct Layers {
    dirt: Vec<f64>,
    scratch: Vec<f64>,
    patches: Vec<f64>,
}

/// The decoded sources ([`SOURCES`]): dirt, scratch, patches.
pub struct Sources(pub [Img; 3]);

impl Sources {
    /// Read from the game copy.
    ///
    /// # Errors
    /// A source missing or not decoded.
    pub fn read(read: &Stock<'_>) -> Result<Self, Bf1943Error> {
        let get = |n: &str| -> Result<Img, Bf1943Error> { Ok(decode(&read(&format!("{n}.res"))?)?.rgb) };
        Ok(Self([get(SOURCES[0])?, get(SOURCES[1])?, get(SOURCES[2])?]))
    }

    /// The layers across an `h` x `w` map.
    #[must_use]
    pub fn layers(&self, h: usize, w: usize) -> Layers {
        let t = tiled(&self.0[0], h, w);
        let dirt = (0..h * w).map(|i| dot3(t.px(i), LUMA) / 128.0 - 1.0).collect();
        let t = tiled(&self.0[1], h, w);
        let scratch = (0..h * w).map(|i| dot3(t.px(i), LUMA) / 255.0).collect();
        let t = tiled(&self.0[2], h, w);
        let mut p = Img::new(h, w, 1);
        for i in 0..h * w {
            p.v[i] = t.v[i * 3] / 255.0;
        }
        let patches = blur(&p, 6).v;
        Layers { dirt, scratch, patches }
    }
}

/// `metal_mask(img, spec)`.
fn metal_mask(img: &Img, spec: Option<&Img>) -> Vec<f64> {
    let n = img.h * img.w;
    if let Some(s) = spec {
        return (0..n).map(|i| clip((s.v[i * s.c] - 40.0) / 120.0, 0.0, 1.0)).collect();
    }
    (0..n)
        .map(|i| {
            let p = img.px(i);
            let (mx, mn) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
            let sat = (mx - mn) / mx.max(1.0);
            clip(1.0 - (sat - 0.12) / 0.2, 0.0, 1.0)
        })
        .collect()
}

/// `img.mean(-1)` per texel.
fn texel_mean(img: &Img, i: usize) -> f64 {
    let mut s = 0.0;
    for k in 0..img.c {
        s += img.v[i * img.c + k];
    }
    s / img.c as f64
}

/// `weather(img, game, strength, nrm, spec, patch_w)`: the weathered map (floats 0 - 255).
#[must_use]
pub fn weather(img: &Img, lay: &Layers, a: f64, nrm: Option<&Img>, spec: Option<&Img>, patch_w: f64) -> Img {
    let (h, w, c) = (img.h, img.w, img.c);
    let n = h * w;
    let metal = metal_mask(img, spec);
    let curv = if spec.is_none() { nrm.map(curvature) } else { None };
    let relief = if spec.is_none() && nrm.is_none() {
        let mut g = Img::new(h, w, 1);
        for i in 0..n {
            g.v[i] = texel_mean(img, i);
        }
        let b = blur(&g, 4);
        Some((g, b))
    } else {
        None
    };
    let dust = [105.0 * 0.16, 92.0 * 0.16, 74.0 * 0.16];
    let (a19, a18, apw, a45, a25, a40) = (a * 1.9, a * 18.0, a * patch_w, a * 0.45, a * 0.25, a * 40.0);
    let mut out = Img::new(h, w, c);
    for i in 0..n {
        let d = lay.dirt[i];
        let f = a19 * d * if d > 0.0 { 0.3 } else { 1.0 };
        let sm = a18 * (lay.scratch[i] * metal[i]);
        let pw = clip(apw * (lay.patches[i] - 0.45) / 0.55, 0.0, 0.6);
        for k in 0..c {
            let x = img.v[i * c + k];
            let mut o = x * (1.0 + f);
            o += sm * clip(1.1 - o / 255.0, 0.15, 1.0);
            let dusty = o * 0.72 + dust[k.min(2)];
            o = o * (1.0 - pw) + dusty * pw;
            if let Some(s) = spec {
                let ao = s.v[i * s.c + 1] / 255.0;
                o *= 1.0 - a45 * (1.0 - ao);
            } else if let Some(cv) = &curv {
                let cc = cv.v[i];
                o *= 1.0 + a25 * cc.min(0.0);
                o += a40 * cc.max(0.0) * metal[i];
            } else if let Some((g, b)) = &relief {
                o *= 1.0 - a25 * clip((b.v[i] - g.v[i]) / 40.0, 0.0, 1.0);
            }
            out.v[i * c + k] = o;
        }
    }
    let painted: Vec<bool> = (0..n).map(|i| texel_mean(img, i) > 12.0).collect();
    if painted.iter().any(|&p| p) {
        let mut was_v = Vec::new();
        let mut now_v = Vec::new();
        for i in (0..n).filter(|&i| painted[i]) {
            was_v.extend_from_slice(&img.v[i * c..i * c + c]);
            now_v.extend_from_slice(&out.v[i * c..i * c + c]);
        }
        let (was, now) = (mean(&was_v), mean(&now_v));
        if now < was * (1.0 - MAX_DARKEN) {
            let s = was * (1.0 - MAX_DARKEN) / now.max(1e-6);
            for v in &mut out.v {
                *v *= s;
            }
        }
    }
    for i in 0..n {
        for k in 0..c {
            let j = i * c + k;
            out.v[j] = if painted[i] {
                clip(out.v[j], 0.0, 255.0)
            } else {
                img.v[j]
            };
        }
    }
    out
}

/// `tune(img, game, target, nrm, spec, cap, patch_w)`: the strength at which the fine contrast meets the target
/// (14 bisections, at most `cap`), and the weathered map.
#[must_use]
pub fn tune(
    img: &Img,
    lay: &Layers,
    target: f64,
    nrm: Option<&Img>,
    spec: Option<&Img>,
    cap: f64,
    patch_w: f64,
) -> (f64, Img) {
    let (mut lo, mut hi) = (0.0f64, cap);
    let top = weather(img, lay, hi, nrm, spec, patch_w);
    if measure(&top).0 < target {
        return (hi, top);
    }
    for _ in 0..14 {
        let mid = (lo + hi) / 2.0;
        if measure(&weather(img, lay, mid, nrm, spec, patch_w)).0 < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (hi, weather(img, lay, hi, nrm, spec, patch_w))
}

/// `luminance(rgb)` of `encode_limited`: the linear (sRGB-decoded when the header's flag 1 says so) luminance.
fn luminance(img: &Img, srgb: bool) -> Vec<f64> {
    let lin = |v: f64| {
        let r = v / 255.0;
        if !srgb {
            r
        } else if r <= 0.04045 {
            r / 12.92
        } else {
            ((r + 0.055) / 1.055).powf(2.4)
        }
    };
    (0..img.h * img.w)
        .map(|i| {
            let p = img.px(i);
            dot3([lin(p[0]), lin(p[1]), lin(p[2])], LINEAR)
        })
        .collect()
}

/// `encode_limited(original, img, out, alpha, 'color')`: the weathered map as DXT1 with the darkening budget checked
/// on the decoded result, blended back towards the original (1, .8, .6, .4, .2) until it holds, else the original.
///
/// # Errors
/// A map with alpha (not ported), or a texture the encoder or decoder refuses.
pub fn encode_limited(original: &[u8], hdr: [u32; 8], img: &Img, out: &Img) -> Result<Vec<u8>, Bf1943Error> {
    let srgb = hdr[3] & 1 == 1;
    let n = img.h * img.w;
    let painted: Vec<bool> = (0..n).map(|i| texel_mean(img, i) > 12.0).collect();
    let any = painted.iter().any(|&p| p);
    let sel = |l: Vec<f64>| -> Vec<f64> {
        l.into_iter()
            .zip(&painted)
            .filter(|(_, p)| **p)
            .map(|(v, _)| v)
            .collect()
    };
    let minimum = if any {
        mean(&sel(luminance(img, srgb))) * (1.0 - MAX_DARKEN)
    } else {
        0.0
    };
    for blend in [1.0, 0.8, 0.6, 0.4, 0.2] {
        let px: Vec<u8> = img
            .v
            .iter()
            .zip(&out.v)
            .map(|(&i, &o)| clip((i + blend * (o - i)).round_ties_even(), 0.0, 255.0) as u8)
            .collect();
        let pic = x360_frostbite::picture::Pic {
            w: img.w,
            h: img.h,
            ch: 3,
            px,
        };
        let Some(enc) = super::type38::texture(&pic, false) else {
            return fail("grime: texwrite refused the weathered map");
        };
        if header(&enc).map(|h| h.1) != Some(hdr) {
            return fail("grime: weathering changed the texture header");
        }
        let dec = decode(&enc)?.rgb;
        if !any || mean(&sel(luminance(&dec, srgb))) >= minimum {
            return Ok(enc);
        }
    }
    Ok(original.to_vec())
}

/// A custom item's maps: its label, the colour map (the tool's own output), and its normal and specular maps.
pub struct Item<'a> {
    /// `ITEMS`' label.
    pub label: &'a str,
    /// The colour map.
    pub d: &'a [u8],
    /// The normal map, if any.
    pub n: Option<&'a [u8]>,
    /// The specular map (red: metal, green: occlusion), if any.
    pub s: Option<&'a [u8]>,
}

/// `TONE`: (strength cap, patches' weight, areas kept closer to the original (u0, v0, u1, v1, keep)).
fn tone(label: &str) -> (f64, f64, &'static [([f64; 4], f64)]) {
    match label {
        "M1897 (free model)" => (1.4, 0.08, &[]),
        "Shin Gunto repaint" => (0.5, 0.05, &[]),
        "Type 38 + Type 30 (free models)" => (MAX_STRENGTH, 0.35, &[([0.0, 0.875, 0.25, 1.0], 0.3)]),
        _ => (MAX_STRENGTH, 0.35, &[]),
    }
}

/// `SHADER_GRIT`: the target lowered where the shader layers DICE's grit itself.
fn shader_grit(label: &str) -> f64 {
    if label == "Rifle grenades (ours)" { 0.7 } else { 1.0 }
}

/// The pass's result for one map: the weathered texture and its record (`<name>.res.grime.json`), or `None` when
/// it needs no grime.
#[derive(Debug, Clone)]
pub struct Weathered {
    /// The weathered texture.
    pub data: Vec<u8>,
    /// Its record.
    pub record: Vec<u8>,
    /// The strength found.
    pub strength: f64,
}

fn pair(v: (f64, f64)) -> String {
    format!("[\n  {},\n  {}\n ]", float_repr(v.0), float_repr(v.1))
}

/// `weather_file(..., apply=True, stylize=True)` on a fresh build (no earlier record): the weathered map and its
/// record, or `None` when the map's fine contrast is already 75 % of the target.
///
/// # Errors
/// A map not decoded, with alpha, or refused by the encoder.
pub fn weather_item(item: &Item<'_>, src: &Sources, targets: (f64, f64)) -> Result<Option<Weathered>, Bf1943Error> {
    let dec = decode(item.d)?;
    if dec.alpha.is_some() {
        return fail(format!("grime: {}: a map with alpha (not ported)", item.label));
    }
    let img = &dec.rgb;
    let before = measure(img);
    let (tf, tv) = (targets.0 * shader_grit(item.label), targets.1);
    if before.0 >= NEEDS * tf {
        return Ok(None);
    }
    let aux = |b: Option<&[u8]>| -> Result<Option<Img>, Bf1943Error> {
        match b {
            Some(b) => {
                let r = decode(b)?.rgb;
                Ok((r.h == img.h && r.w == img.w).then_some(r))
            }
            None => Ok(None),
        }
    };
    let (nrm, spec) = (aux(item.n)?, aux(item.s)?);
    let (cap, patches, keep) = tone(item.label);
    let lay = src.layers(img.h, img.w);
    let (strength, mut out) = tune(img, &lay, tf, nrm.as_ref(), spec.as_ref(), cap, patches);
    for &([u0, v0, u1, v1], k) in keep {
        let (hh, ww) = (img.h as f64, img.w as f64);
        let (y0, y1, x0, x1) = (
            (v0 * hh) as usize,
            (v1 * hh) as usize,
            (u0 * ww) as usize,
            (u1 * ww) as usize,
        );
        for y in y0..y1.min(img.h) {
            for x in x0..x1.min(img.w) {
                for q in 0..img.c {
                    let j = (y * img.w + x) * img.c + q;
                    let base = img.v[j];
                    out.v[j] = base + k * (out.v[j] - base);
                }
            }
        }
    }
    let enc = encode_limited(item.d, dec.header, img, &out)?;
    let after = measure(&decode(&enc)?.rgb);
    let sha = sha1_smol::Sha1::from(&enc).digest().to_string();
    let record = format!(
        "{{\n \"strength\": {},\n \"before\": {},\n \"after\": {},\n \"target\": {},\n \"weathered\": \"{sha}\",\n \"earlier\": []\n}}",
        float_repr(strength),
        pair(before),
        pair(after),
        pair((tf, tv)),
    );
    Ok(Some(Weathered {
        data: enc,
        record: record.into_bytes(),
        strength,
    }))
}

/// The Type 38's maps in the `type38` root (`ITEMS`' "Type 38 + Type 30 (free models)").
pub const TYPE38: &str = "Objects/Weapons/Handheld/Beach/Jap_Type38/Type38_";

/// `grime.py --apply` on the `type38` root as `type38.py` wrote it: `Type38_D.res` weathered in place, the tool's
/// own map kept as `Type38_D.res.orig` and the record as `Type38_D.res.grime.json` (nothing changes when the map
/// needs no grime). Returns the strength, if weathered.
///
/// # Errors
/// A map missing from the root, a reference or source missing from the game copy, or a map not decoded.
pub fn apply_type38(read: &Stock<'_>, out: &mut super::Out) -> Result<Option<f64>, Bf1943Error> {
    let get = |k: &str| -> Result<Vec<u8>, Bf1943Error> {
        out.get(&format!("{TYPE38}{k}.res"))
            .cloned()
            .map_or_else(|| fail(format!("grime: the type38 root has no {TYPE38}{k}.res")), Ok)
    };
    let (d, n, s) = (get("D")?, get("N")?, get("S")?);
    let targets = weapon_target(read)?;
    let src = Sources::read(read)?;
    let item = Item {
        label: "Type 38 + Type 30 (free models)",
        d: &d,
        n: Some(&n),
        s: Some(&s),
    };
    let Some(w) = weather_item(&item, &src, targets)? else {
        return Ok(None);
    };
    out.write(&format!("{TYPE38}D.res.orig"), d);
    out.write(&format!("{TYPE38}D.res.grime.json"), w.record);
    out.write(&format!("{TYPE38}D.res"), w.data);
    out.say(format!("grime: Type38_D weathered (strength {:.2})", w.strength));
    Ok(Some(w.strength))
}

/// `weather_file(..., apply=True, stylize=True)` on one custom item of a root `out` as its tool wrote it (`grime.py
/// --apply` on a fresh build): `<d>.orig` written (the tool's own map), then `<d>` weathered with its record
/// `<d>.grime.json` beside it, or left as it is when the map needs no grime. `n` / `s`: the item's normal and
/// specular maps in the root, if any. Returns the strength, if weathered.
///
/// # Errors
/// A map missing from the root, a reference or source missing from the game copy, or a map not decoded.
pub fn apply_item(
    read: &Stock<'_>,
    label: &str,
    d: &str,
    n: Option<&str>,
    s: Option<&str>,
    out: &mut super::Out,
) -> Result<Option<f64>, Bf1943Error> {
    let get = |k: &str| -> Result<Vec<u8>, Bf1943Error> {
        out.get(k)
            .cloned()
            .map_or_else(|| fail(format!("grime: {label}: the root has no {k}")), Ok)
    };
    let dd = get(d)?;
    let nn = n.map(get).transpose()?;
    let ss = s.map(get).transpose()?;
    let targets = weapon_target(read)?;
    let src = Sources::read(read)?;
    let item = Item {
        label,
        d: &dd,
        n: nn.as_deref(),
        s: ss.as_deref(),
    };
    let w = weather_item(&item, &src, targets)?;
    out.write(&format!("{d}.orig"), dd);
    let Some(w) = w else {
        out.say(format!("grime: {label}: fine (no grime needed)"));
        return Ok(None);
    };
    out.write(&format!("{d}.grime.json"), w.record);
    out.write(d, w.data);
    out.say(format!("grime: {label}: weathered (strength {:.2})", w.strength));
    Ok(Some(w.strength))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_matches_the_cumulative_sums() {
        let mut a = Img::new(3, 4, 1);
        for (i, v) in a.v.iter_mut().enumerate() {
            *v = i as f64;
        }
        let b = blur(&a, 1);
        // the centre texel (1, 1): the mean of rows 0-2, columns 0-2
        assert_eq!(b.v[5], (0.0 + 1.0 + 2.0 + 4.0 + 5.0 + 6.0 + 8.0 + 9.0 + 10.0) / 9.0);
        // a corner: edge-padded
        assert_eq!(b.v[0], (0.0 * 4.0 + 1.0 * 2.0 + 4.0 * 2.0 + 5.0) / 9.0);
    }

    #[test]
    fn median_of_even_and_odd() {
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(vec![4.0, 1.0, 3.0, 2.0]), 2.5);
    }

    #[test]
    fn dot3_in_dgemv_order() {
        assert_eq!(dot3([200.0, 13.0, 77.0], LUMA).to_bits(), 0x4053_0d60_4189_374c);
    }
}
