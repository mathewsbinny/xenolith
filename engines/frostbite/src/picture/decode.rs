//! Pictures read as Pillow reads them (`Image.open(...).convert('RGB')`, Pillow 12 with libjpeg-turbo 3): the glTF
//! models' embedded maps that Project OPFOR's WW2 tools decode (round BF43-P4H).
//!
//! - [`png`]: 8-bit greyscale, RGB, RGBA and palette PNGs, not interlaced (zlib through `flate2`; the five row
//!   filters) - a lossless format, so any correct decoder gives Pillow's pixels.
//! - [`jpeg`]: baseline (and extended sequential) Huffman JPEGs of 8-bit samples, every component at full resolution
//!   (4:4:4) or greyscale - the decode libjpeg-turbo makes by default, step for step: the dequantised coefficients
//!   through `jpeg_idct_islow` (`jidctint.c`: 13-bit constants, two passes, its post-IDCT range table) and YCbCr to
//!   RGB through `jdcolor.c`'s fixed-point tables (16 fraction bits). libjpeg-turbo's SIMD paths are bit-exact with
//!   that C, so these are Pillow's pixels on any machine. Subsampled chroma (fancy upsampling) and progressive files
//!   are refused, not guessed.

#![allow(
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::needless_range_loop,
    clippy::unreadable_literal,
    clippy::too_many_lines,
    reason = "libjpeg's names, constants and integer arithmetic as `jidctint.c` / `jdcolor.c` have them; every index \
              checked against the stream's or the picture's length first"
)]

use super::Pic;

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?])))
}

// ------------------------------------------------------------------------------------------------ PNG

fn paeth(a: i32, b: i32, c: i32) -> i32 {
    let p = a + b - c;
    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// A PNG as an RGB picture (`convert('RGB')`: alpha dropped, grey and palette expanded).
///
/// # Errors
/// Not a PNG, interlaced, a bit depth other than 8, a damaged stream.
pub fn png(b: &[u8]) -> Result<Pic, String> {
    use std::io::Read as _;
    if b.get(..8) != Some(&b"\x89PNG\r\n\x1a\n"[..]) {
        return Err("not a PNG".into());
    }
    let (mut at, mut w, mut h, mut kind, mut z) = (8usize, 0usize, 0usize, 0u8, Vec::new());
    let mut plte: Vec<u8> = Vec::new();
    while at + 8 <= b.len() {
        let n = u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize;
        let tag = &b[at + 4..at + 8];
        let body = b.get(at + 8..at + 8 + n).ok_or("PNG: a chunk past the end")?;
        match tag {
            b"IHDR" => {
                if body.len() < 13 {
                    return Err("PNG: short header".into());
                }
                w = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
                h = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
                kind = body[9];
                if body[8] != 8 || body[12] != 0 {
                    return Err(format!("PNG: bit depth {} / interlace {} not read", body[8], body[12]));
                }
            }
            b"PLTE" => plte = body.to_vec(),
            b"IDAT" => z.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        at += 12 + n;
    }
    let ch = match kind {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Err(format!("PNG: colour type {kind}")),
    };
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(&z[..])
        .read_to_end(&mut raw)
        .map_err(|e| format!("PNG: {e}"))?;
    let row = w * ch;
    if raw.len() < h * (row + 1) {
        return Err("PNG: short image data".into());
    }
    let mut px = vec![0u8; h * row];
    for y in 0..h {
        let f = raw[y * (row + 1)];
        let src = &raw[y * (row + 1) + 1..(y + 1) * (row + 1)];
        for x in 0..row {
            let a = if x >= ch { i32::from(px[y * row + x - ch]) } else { 0 };
            let bb = if y > 0 { i32::from(px[(y - 1) * row + x]) } else { 0 };
            let c = if y > 0 && x >= ch {
                i32::from(px[(y - 1) * row + x - ch])
            } else {
                0
            };
            let pred = match f {
                0 => 0,
                1 => a,
                2 => bb,
                3 => (a + bb) / 2,
                4 => paeth(a, bb, c),
                _ => return Err(format!("PNG: row filter {f}")),
            };
            px[y * row + x] = (i32::from(src[x]) + pred) as u8;
        }
    }
    let mut out = Vec::with_capacity(w * h * 3);
    for p in px.chunks_exact(ch) {
        match kind {
            0 | 4 => out.extend_from_slice(&[p[0], p[0], p[0]]),
            3 => {
                let i = usize::from(p[0]) * 3;
                out.extend_from_slice(plte.get(i..i + 3).ok_or("PNG: palette index past the palette")?);
            }
            _ => out.extend_from_slice(&p[..3]),
        }
    }
    Ok(Pic { w, h, ch: 3, px: out })
}

// ------------------------------------------------------------------------------------------------ JPEG

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54,
    47, 55, 62, 63,
];

#[derive(Clone, Default)]
struct Huff {
    /// (code length, code) -> symbol, as canonical tables: per length the first code, count and offset.
    mincode: [i32; 17],
    maxcode: [i32; 18],
    valptr: [i32; 17],
    vals: Vec<u8>,
}

impl Huff {
    fn new(counts: &[u8], vals: &[u8]) -> Self {
        let mut h = Self {
            vals: vals.to_vec(),
            ..Self::default()
        };
        let (mut code, mut k) = (0i32, 0i32);
        for l in 1..=16 {
            let n = i32::from(counts[l - 1]);
            h.valptr[l] = k;
            h.mincode[l] = code;
            code += n;
            k += n;
            h.maxcode[l] = if n > 0 { code - 1 } else { -1 };
            code <<= 1;
        }
        h.maxcode[17] = i32::MAX;
        h
    }
}

struct Bits<'a> {
    b: &'a [u8],
    at: usize,
    acc: u32,
    n: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> u32 {
        if self.n == 0 {
            let mut v = 0u32;
            if let Some(&c) = self.b.get(self.at) {
                if c == 0xFF {
                    // a marker: zeros from here (libjpeg's fill), the position kept
                    if self.b.get(self.at + 1) == Some(&0) {
                        self.at += 2;
                        v = 0xFF;
                    }
                } else {
                    self.at += 1;
                    v = u32::from(c);
                }
            }
            self.acc = v;
            self.n = 8;
        }
        self.n -= 1;
        (self.acc >> self.n) & 1
    }

    fn bits(&mut self, k: u32) -> i32 {
        let mut v = 0i32;
        for _ in 0..k {
            v = (v << 1) | self.bit() as i32;
        }
        v
    }

    fn decode(&mut self, h: &Huff) -> Result<u8, String> {
        let mut code = self.bit() as i32;
        let mut l = 1usize;
        while l <= 16 && code > h.maxcode[l] {
            code = (code << 1) | self.bit() as i32;
            l += 1;
        }
        if l > 16 {
            return Err("JPEG: a bad Huffman code".into());
        }
        h.vals
            .get((h.valptr[l] + code - h.mincode[l]) as usize)
            .copied()
            .ok_or_else(|| "JPEG: a bad Huffman code".into())
    }

    /// The next restart marker: the bit buffer dropped, the marker skipped.
    fn restart(&mut self) {
        self.n = 0;
        while self.at + 1 < self.b.len() && !(self.b[self.at] == 0xFF && (0xD0..=0xD7).contains(&self.b[self.at + 1])) {
            self.at += 1;
        }
        self.at = (self.at + 2).min(self.b.len());
    }
}

fn extend(v: i32, s: u32) -> i32 {
    if s == 0 {
        0
    } else if v < (1 << (s - 1)) {
        v - (1 << s) + 1
    } else {
        v
    }
}

const CONST_BITS: i32 = 13;
const PASS1_BITS: i32 = 2;
const FIX_0_298631336: i64 = 2446;
const FIX_0_390180644: i64 = 3196;
const FIX_0_541196100: i64 = 4433;
const FIX_0_765366865: i64 = 6270;
const FIX_0_899976223: i64 = 7373;
const FIX_1_175875602: i64 = 9633;
const FIX_1_501321110: i64 = 12299;
const FIX_1_847759065: i64 = 15137;
const FIX_1_961570560: i64 = 16069;
const FIX_2_053119869: i64 = 16819;
const FIX_2_562915447: i64 = 20995;
const FIX_3_072711026: i64 = 25172;

fn descale(x: i64, n: i32) -> i64 {
    (x + (1 << (n - 1))) >> n
}

/// libjpeg's post-IDCT range limit: the value + 128 clamped to 0 - 255, the input taken as a signed 10-bit number.
fn limit(x: i64) -> u8 {
    let m = (x & 1023) as i32;
    let s = if m >= 512 { m - 1024 } else { m };
    (s + 128).clamp(0, 255) as u8
}

/// `jpeg_idct_islow`: dequantised coefficients (natural order) -> 64 samples.
fn idct_islow(c: &[i32; 64], q: &[u16; 64], out: &mut [u8; 64]) {
    let mut ws = [0i64; 64];
    for col in 0..8 {
        let at = |r: usize| i64::from(c[r * 8 + col]) * i64::from(q[r * 8 + col]);
        if (1..8).all(|r| c[r * 8 + col] == 0) {
            let dc = at(0) << PASS1_BITS;
            for r in 0..8 {
                ws[r * 8 + col] = dc;
            }
            continue;
        }
        let z2 = at(2);
        let z3 = at(6);
        let z1 = (z2 + z3) * FIX_0_541196100;
        let tmp2 = z1 + z3 * (-FIX_1_847759065);
        let tmp3 = z1 + z2 * FIX_0_765366865;
        let z2 = at(0);
        let z3 = at(4);
        let tmp0 = (z2 + z3) << CONST_BITS;
        let tmp1 = (z2 - z3) << CONST_BITS;
        let (tmp10, tmp13, tmp11, tmp12) = (tmp0 + tmp3, tmp0 - tmp3, tmp1 + tmp2, tmp1 - tmp2);
        let (mut t0, mut t1, mut t2, mut t3) = (at(7), at(5), at(3), at(1));
        let z1 = t0 + t3;
        let z2 = t1 + t2;
        let z3 = t0 + t2;
        let z4 = t1 + t3;
        let z5 = (z3 + z4) * FIX_1_175875602;
        t0 *= FIX_0_298631336;
        t1 *= FIX_2_053119869;
        t2 *= FIX_3_072711026;
        t3 *= FIX_1_501321110;
        let z1 = z1 * (-FIX_0_899976223);
        let z2 = z2 * (-FIX_2_562915447);
        let z3 = z3 * (-FIX_1_961570560) + z5;
        let z4 = z4 * (-FIX_0_390180644) + z5;
        t0 += z1 + z3;
        t1 += z2 + z4;
        t2 += z2 + z3;
        t3 += z1 + z4;
        let n = CONST_BITS - PASS1_BITS;
        ws[col] = descale(tmp10 + t3, n);
        ws[7 * 8 + col] = descale(tmp10 - t3, n);
        ws[8 + col] = descale(tmp11 + t2, n);
        ws[6 * 8 + col] = descale(tmp11 - t2, n);
        ws[2 * 8 + col] = descale(tmp12 + t1, n);
        ws[5 * 8 + col] = descale(tmp12 - t1, n);
        ws[3 * 8 + col] = descale(tmp13 + t0, n);
        ws[4 * 8 + col] = descale(tmp13 - t0, n);
    }
    for row in 0..8 {
        let w = &ws[row * 8..row * 8 + 8];
        let o = &mut out[row * 8..row * 8 + 8];
        if w[1..].iter().all(|&v| v == 0) {
            let v = limit(descale(w[0], PASS1_BITS + 3));
            o.fill(v);
            continue;
        }
        let z2 = w[2];
        let z3 = w[6];
        let z1 = (z2 + z3) * FIX_0_541196100;
        let tmp2 = z1 + z3 * (-FIX_1_847759065);
        let tmp3 = z1 + z2 * FIX_0_765366865;
        let tmp0 = (w[0] + w[4]) << CONST_BITS;
        let tmp1 = (w[0] - w[4]) << CONST_BITS;
        let (tmp10, tmp13, tmp11, tmp12) = (tmp0 + tmp3, tmp0 - tmp3, tmp1 + tmp2, tmp1 - tmp2);
        let (mut t0, mut t1, mut t2, mut t3) = (w[7], w[5], w[3], w[1]);
        let z1 = t0 + t3;
        let z2 = t1 + t2;
        let z3 = t0 + t2;
        let z4 = t1 + t3;
        let z5 = (z3 + z4) * FIX_1_175875602;
        t0 *= FIX_0_298631336;
        t1 *= FIX_2_053119869;
        t2 *= FIX_3_072711026;
        t3 *= FIX_1_501321110;
        let z1 = z1 * (-FIX_0_899976223);
        let z2 = z2 * (-FIX_2_562915447);
        let z3 = z3 * (-FIX_1_961570560) + z5;
        let z4 = z4 * (-FIX_0_390180644) + z5;
        t0 += z1 + z3;
        t1 += z2 + z4;
        t2 += z2 + z3;
        t3 += z1 + z4;
        let n = CONST_BITS + PASS1_BITS + 3;
        o[0] = limit(descale(tmp10 + t3, n));
        o[7] = limit(descale(tmp10 - t3, n));
        o[1] = limit(descale(tmp11 + t2, n));
        o[6] = limit(descale(tmp11 - t2, n));
        o[2] = limit(descale(tmp12 + t1, n));
        o[5] = limit(descale(tmp12 - t1, n));
        o[3] = limit(descale(tmp13 + t0, n));
        o[4] = limit(descale(tmp13 - t0, n));
    }
}

/// `jdcolor.c`'s YCbCr -> RGB tables (SCALEBITS 16).
struct Ycc {
    cr_r: [i32; 256],
    cb_b: [i32; 256],
    cr_g: [i64; 256],
    cb_g: [i64; 256],
}

fn fix(x: f64) -> i64 {
    (x * 65536.0 + 0.5) as i64
}

impl Ycc {
    fn new() -> Self {
        let mut t = Self {
            cr_r: [0; 256],
            cb_b: [0; 256],
            cr_g: [0; 256],
            cb_g: [0; 256],
        };
        let half = 1i64 << 15;
        for i in 0..256 {
            let x = i as i64 - 128;
            t.cr_r[i] = ((fix(1.40200) * x + half) >> 16) as i32;
            t.cb_b[i] = ((fix(1.77200) * x + half) >> 16) as i32;
            t.cr_g[i] = -fix(0.71414) * x;
            t.cb_g[i] = -fix(0.34414) * x + half;
        }
        t
    }
}

fn clamp8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// A baseline / extended sequential JPEG as Pillow's `convert('RGB')` gives it.
///
/// # Errors
/// Not a JPEG, progressive or arithmetic coded, subsampled chroma, a damaged stream.
pub fn jpeg(b: &[u8]) -> Result<Pic, String> {
    if b.get(..2) != Some(&[0xFF, 0xD8][..]) {
        return Err("not a JPEG".into());
    }
    let mut qt = [[0u16; 64]; 4];
    let mut dc: Vec<Huff> = vec![Huff::default(); 4];
    let mut ac: Vec<Huff> = vec![Huff::default(); 4];
    let (mut w, mut h) = (0usize, 0usize);
    // (id, h, v, quant table)
    let mut comps: Vec<(u8, u8, u8, usize)> = Vec::new();
    let mut restart = 0usize;
    let mut adobe: Option<u8> = None;
    let mut at = 2usize;
    loop {
        while b.get(at) == Some(&0xFF) && b.get(at + 1) == Some(&0xFF) {
            at += 1;
        }
        let (Some(&ff), Some(&m)) = (b.get(at), b.get(at + 1)) else {
            return Err("JPEG: no scan".into());
        };
        if ff != 0xFF {
            return Err("JPEG: a marker expected".into());
        }
        let len = be16(b, at + 2).ok_or("JPEG: short")?;
        let seg = b.get(at + 4..at + 2 + len).ok_or("JPEG: a segment past the end")?;
        match m {
            0xDB => {
                let mut k = 0;
                while k < seg.len() {
                    let (pq, tq) = (seg[k] >> 4, usize::from(seg[k] & 15) & 3);
                    k += 1;
                    for i in 0..64 {
                        let v = if pq == 0 {
                            u16::from(*seg.get(k + i).ok_or("JPEG: short table")?)
                        } else {
                            u16::try_from(be16(seg, k + 2 * i).ok_or("JPEG: short table")?).unwrap_or(0)
                        };
                        qt[tq][ZIGZAG[i]] = v;
                    }
                    k += if pq == 0 { 64 } else { 128 };
                }
            }
            0xC4 => {
                let mut k = 0;
                while k + 17 <= seg.len() {
                    let (tc, th) = (seg[k] >> 4, usize::from(seg[k] & 15) & 3);
                    let counts = &seg[k + 1..k + 17];
                    let n: usize = counts.iter().map(|&c| usize::from(c)).sum();
                    let vals = seg.get(k + 17..k + 17 + n).ok_or("JPEG: short table")?;
                    let t = Huff::new(counts, vals);
                    if tc == 0 {
                        dc[th] = t;
                    } else {
                        ac[th] = t;
                    }
                    k += 17 + n;
                }
            }
            0xC0 | 0xC1 => {
                if seg.first() != Some(&8) {
                    return Err("JPEG: not 8-bit samples".into());
                }
                h = be16(seg, 1).ok_or("JPEG: short")?;
                w = be16(seg, 3).ok_or("JPEG: short")?;
                let n = usize::from(*seg.get(5).ok_or("JPEG: short")?);
                for i in 0..n {
                    let c = seg.get(6 + 3 * i..9 + 3 * i).ok_or("JPEG: short")?;
                    comps.push((c[0], c[1] >> 4, c[1] & 15, usize::from(c[2] & 3)));
                }
                if comps.iter().any(|c| c.1 != comps[0].1 || c.2 != comps[0].2) {
                    return Err("JPEG: subsampled chroma is not read".into());
                }
            }
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(format!("JPEG: SOF{} is not read", m - 0xC0));
            }
            0xDD => restart = be16(seg, 0).ok_or("JPEG: short")?,
            0xEE => {
                if seg.starts_with(b"Adobe") {
                    adobe = seg.get(11).copied();
                }
            }
            0xDA => {
                let ns = usize::from(*seg.first().ok_or("JPEG: short")?);
                if ns != comps.len() {
                    return Err("JPEG: a scan of some components only (progressive?) is not read".into());
                }
                let mut tabs = Vec::new();
                for i in 0..ns {
                    let id = seg[1 + 2 * i];
                    let t = seg[2 + 2 * i];
                    let ci = comps
                        .iter()
                        .position(|c| c.0 == id)
                        .ok_or("JPEG: a scan of an unknown component")?;
                    tabs.push((ci, usize::from(t >> 4) & 3, usize::from(t & 15) & 3));
                }
                return scan(b, at + 2 + len, w, h, &comps, &tabs, &qt, &dc, &ac, restart, adobe);
            }
            0xD9 => return Err("JPEG: no scan".into()),
            _ => {}
        }
        at += 2 + len;
    }
}

#[allow(clippy::too_many_arguments, reason = "the decoder's state, read once")]
fn scan(
    b: &[u8],
    start: usize,
    w: usize,
    h: usize,
    comps: &[(u8, u8, u8, usize)],
    tabs: &[(usize, usize, usize)],
    qt: &[[u16; 64]; 4],
    dc: &[Huff],
    ac: &[Huff],
    restart: usize,
    adobe: Option<u8>,
) -> Result<Pic, String> {
    let nc = comps.len();
    let (hs, vs) = (usize::from(comps[0].1.max(1)), usize::from(comps[0].2.max(1)));
    // a greyscale scan is not interleaved: its MCU is one block whatever the factors say
    let (bw, bh) = if nc == 1 { (1, 1) } else { (hs, vs) };
    let mcux = w.div_ceil(8 * bw);
    let mcuy = h.div_ceil(8 * bh);
    let (pw, ph) = (mcux * 8 * bw, mcuy * 8 * bh);
    let mut planes = vec![vec![0u8; pw * ph]; nc];
    let mut bits = Bits {
        b,
        at: start,
        acc: 0,
        n: 0,
    };
    let mut pred = vec![0i32; nc];
    let mut todo = restart;
    for my in 0..mcuy {
        for mx in 0..mcux {
            if restart > 0 {
                if todo == 0 {
                    bits.restart();
                    pred.fill(0);
                    todo = restart;
                }
                todo -= 1;
            }
            for &(ci, td, ta) in tabs {
                for by in 0..bh {
                    for bx in 0..bw {
                        let mut coef = [0i32; 64];
                        let s = u32::from(bits.decode(&dc[td])?);
                        let diff = extend(bits.bits(s), s);
                        pred[ci] += diff;
                        coef[0] = pred[ci];
                        let mut k = 1;
                        while k < 64 {
                            let rs = bits.decode(&ac[ta])?;
                            let (r, s) = (usize::from(rs >> 4), u32::from(rs & 15));
                            if s == 0 {
                                if r == 15 {
                                    k += 16;
                                    continue;
                                }
                                break;
                            }
                            k += r;
                            if k > 63 {
                                return Err("JPEG: a coefficient past the block".into());
                            }
                            coef[ZIGZAG[k]] = extend(bits.bits(s), s);
                            k += 1;
                        }
                        let mut out = [0u8; 64];
                        idct_islow(&coef, &qt[comps[ci].3], &mut out);
                        let (x0, y0) = ((mx * bw + bx) * 8, (my * bh + by) * 8);
                        for r in 0..8 {
                            planes[ci][(y0 + r) * pw + x0..(y0 + r) * pw + x0 + 8]
                                .copy_from_slice(&out[r * 8..r * 8 + 8]);
                        }
                    }
                }
            }
        }
    }
    let mut px = Vec::with_capacity(w * h * 3);
    let t = Ycc::new();
    let ycc = nc == 3 && adobe != Some(0);
    for y in 0..h {
        for x in 0..w {
            let at = y * pw + x;
            if nc == 1 {
                let v = planes[0][at];
                px.extend_from_slice(&[v, v, v]);
            } else if ycc {
                let (yy, cb, cr) = (
                    i32::from(planes[0][at]),
                    usize::from(planes[1][at]),
                    usize::from(planes[2][at]),
                );
                let g = ((t.cb_g[cb] + t.cr_g[cr]) >> 16) as i32;
                px.extend_from_slice(&[clamp8(yy + t.cr_r[cr]), clamp8(yy + g), clamp8(yy + t.cb_b[cb])]);
            } else if nc == 3 {
                px.extend_from_slice(&[planes[0][at], planes[1][at], planes[2][at]]);
            } else {
                return Err(format!("JPEG: {nc} components are not read"));
            }
        }
    }
    Ok(Pic { w, h, ch: 3, px })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idct_of_a_flat_block_is_flat() {
        let mut c = [0i32; 64];
        c[0] = 16;
        let mut q = [1u16; 64];
        q[0] = 8;
        let mut out = [0u8; 64];
        idct_islow(&c, &q, &mut out);
        // DC 128 -> 128 / 8 = 16 above the centre
        assert!(out.iter().all(|&v| v == 144));
    }

    #[test]
    fn range_limit_wraps_as_libjpeg() {
        assert_eq!(limit(0), 128);
        assert_eq!(limit(200), 255);
        assert_eq!(limit(-200), 0);
        assert_eq!(limit(-128), 0);
        assert_eq!(limit(127), 255);
    }

    #[test]
    fn colour_tables_as_jdcolor() {
        let t = Ycc::new();
        assert_eq!(t.cr_r[255], 178);
        assert_eq!(t.cb_b[0], -227);
    }
}
