//! NumPy's `np.random.default_rng(seed)` as the WW2 tools draw from it (`shingunto.py`'s repaint grain,
//! `rifle_grenades.py`'s paint wear): `SeedSequence(seed)` into `PCG64` (XSL-RR 128/64), `random()` (53 bits) and
//! `normal(loc, scale)` by NumPy's 256-layer ziggurat (`random_standard_normal`, its tables in [`zig`]).

#![allow(
    clippy::unreadable_literal,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    reason = "NumPy's constants and its C, step for step"
)]

mod zig;

const MULT: u128 = 0x2360_ED05_1FC6_5DA4_4385_DF64_9FCC_F645;
const INIT_A: u32 = 0x43b0_d7e5;
const MULT_A: u32 = 0x931e_8875;
const INIT_B: u32 = 0x8b51_f9dd;
const MULT_B: u32 = 0x58f3_8ded;
const MIX_MULT_L: u32 = 0xca01_f9dd;
const MIX_MULT_R: u32 = 0x4973_f715;
const XSHIFT: u32 = 16;
const POOL: usize = 4;
const NOR_R: f64 = 3.654_152_885_361_009;
const NOR_INV_R: f64 = 0.273_661_237_329_758_3;

/// `np.random.default_rng(seed)`.
#[derive(Debug, Clone)]
pub struct Rng {
    state: u128,
    inc: u128,
}

fn hashmix(value: u32, hc: &mut u32) -> u32 {
    let mut v = value ^ *hc;
    *hc = hc.wrapping_mul(MULT_A);
    v = v.wrapping_mul(*hc);
    v ^ (v >> XSHIFT)
}

fn mix(x: u32, y: u32) -> u32 {
    let r = MIX_MULT_L.wrapping_mul(x).wrapping_sub(MIX_MULT_R.wrapping_mul(y));
    r ^ (r >> XSHIFT)
}

impl Rng {
    /// `default_rng(seed)` for a seed below 2^32.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        // SeedSequence(seed): its pool from the entropy [seed]
        let mut pool = [0u32; POOL];
        let mut hc = INIT_A;
        for (i, p) in pool.iter_mut().enumerate() {
            *p = hashmix(if i == 0 { seed } else { 0 }, &mut hc);
        }
        for src in 0..POOL {
            for dst in 0..POOL {
                if src != dst {
                    let h = hashmix(pool[src], &mut hc);
                    pool[dst] = mix(pool[dst], h);
                }
            }
        }
        // generate_state(4, uint64)
        let mut words = [0u32; 8];
        let mut hb = INIT_B;
        for (i, w) in words.iter_mut().enumerate() {
            let mut d = pool[i % POOL] ^ hb;
            hb = hb.wrapping_mul(MULT_B);
            d = d.wrapping_mul(hb);
            *w = d ^ (d >> XSHIFT);
        }
        let q = |k: usize| u64::from(words[2 * k]) | (u64::from(words[2 * k + 1]) << 32);
        let seed128 = (u128::from(q(0)) << 64) | u128::from(q(1));
        let inc128 = (u128::from(q(2)) << 64) | u128::from(q(3));
        let mut r = Self {
            state: 0,
            inc: (inc128 << 1) | 1,
        };
        r.step();
        r.state = r.state.wrapping_add(seed128);
        r.step();
        r
    }

    fn step(&mut self) {
        self.state = self.state.wrapping_mul(MULT).wrapping_add(self.inc);
    }

    /// The next 64 bits (`random_raw`).
    pub fn next_u64(&mut self) -> u64 {
        self.step();
        let hi = (self.state >> 64) as u64;
        let lo = self.state as u64;
        let rot = (self.state >> 122) as u32;
        (hi ^ lo).rotate_right(rot)
    }

    /// `random()`: a double in [0, 1).
    pub fn random(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }

    /// `standard_normal()` (NumPy's ziggurat).
    pub fn standard_normal(&mut self) -> f64 {
        loop {
            let mut r = self.next_u64();
            let idx = (r & 0xff) as usize;
            r >>= 8;
            let sign = r & 1;
            let rabs = (r >> 1) & 0x000f_ffff_ffff_ffff;
            let mut x = rabs as f64 * zig::WI[idx];
            if sign & 1 == 1 {
                x = -x;
            }
            if rabs < zig::KI[idx] {
                return x;
            }
            if idx == 0 {
                loop {
                    let xx = -NOR_INV_R * (-self.random()).ln_1p();
                    let yy = -(-self.random()).ln_1p();
                    if yy + yy > xx * xx {
                        return if (rabs >> 8) & 1 == 1 {
                            -(NOR_R + xx)
                        } else {
                            NOR_R + xx
                        };
                    }
                }
            }
            if (zig::FI[idx - 1] - zig::FI[idx]) * self.random() + zig::FI[idx] < (-0.5 * x * x).exp() {
                return x;
            }
        }
    }

    /// `normal(loc, scale)`: `loc + scale * standard_normal()`.
    pub fn normal(&mut self, loc: f64, scale: f64) -> f64 {
        loc + scale * self.standard_normal()
    }

    /// `normal(loc, scale, n)`.
    pub fn normals(&mut self, loc: f64, scale: f64, n: usize) -> Vec<f64> {
        (0..n).map(|_| self.normal(loc, scale)).collect()
    }

    /// `random(n)`.
    pub fn randoms(&mut self, n: usize) -> Vec<f64> {
        (0..n).map(|_| self.random()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_words_are_numpys() {
        let mut r = Rng::new(1945);
        assert_eq!(r.next_u64(), 0xe1a5_8509_e8c7_a835);
        assert_eq!(r.next_u64(), 0xac82_825a_021c_e48c);
        let mut r = Rng::new(1897);
        assert_eq!(r.next_u64(), 0x192c_e415_ab5c_5af3);
    }

    #[test]
    fn normals_and_randoms_are_numpys() {
        for (seed, want, first) in [
            (
                1945,
                "5745801aa9ce4d23675eac081ed3890da4d850be",
                0x3faa_a479_7b5d_e220_u64,
            ),
            (
                1897,
                "ff339e230978b23bb55510abd7c7039e5d72d1d0",
                0x4001_90cb_b03f_3045_u64,
            ),
        ] {
            let mut r = Rng::new(seed);
            let a = r.normals(0.0, 1.0, 200_000);
            let bytes: Vec<u8> = a.iter().flat_map(|v| v.to_le_bytes()).collect();
            assert_eq!(sha1_smol::Sha1::from(&bytes).digest().to_string(), want);
            assert_eq!(a[0].to_bits(), first);
        }
    }
}
