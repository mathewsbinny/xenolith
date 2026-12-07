//! BF1943's loading and match-selector pictures in BFBC2's style (`ww2_loading.py`, producers P3; the pixels were
//! the suite's `bc2_convert::pictures::loading` since its round OR4, moved here).
//!
//! BFBC2's loader movie (`Menu/loading_mp`) loads `Awards/images/loadingScreens/<level>` from the on-demand awards
//! bundle; DICE's are a PC `ITexture` in the on-demand wrapper, DXT1 (format 0, flags 1), 1280 x 720, one level,
//! 460,956 bytes. Each WW2 level's picture is BF1943's own `levels/<lv>/ui/load_image_*` (an Xbox B8G8R8A8 texture,
//! [`x360_frostbite::texture::convert`]), its height scaled to 720 with Pillow's Lanczos filter and cut to 1280 at
//! the centre. The main menu's match selector shows `Awards/images/Levels/<level>`: DICE's are DXT5 (format 2, flags
//! 1), 512 x 256, one level, the map opaque in the top-left 295 x 196 and white at alpha 0 elsewhere (131,228 bytes);
//! ours is the loading picture cut at the centre to 295:196 and scaled (Lanczos) into that corner. Both are read back
//! against DICE's form ([`check`], [`level_check`]). Group `loading-pictures`.

#![allow(
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    clippy::chunks_exact_to_as_chunks,
    clippy::indexing_slicing,
    reason = "the picture sizes are DICE's constants and a converted texture's (far below 2^52); a pixel's channels are indexed \
              inside chunks of exactly that many; the reference's names (w, h, r, g, b) kept for review"
)]

use x360_frostbite::picture::resample::{Filter, crop, resize};
use x360_frostbite::picture::{Pic, psnr};
use x360_frostbite::{texcheck, texture, texwrite};

use super::{Made, MadeReport, MadeSources, pipe, read_entry};
use crate::Bf1943Error;

/// DICE's loading pictures: 1280 x 720.
pub const W: usize = 1280;
/// See [`W`].
pub const H: usize = 720;
/// DICE's wrapped size of a loading picture (DXT1, one level).
pub const SIZE: usize = 460_956;
/// The match selector's picture: 512 x 256 ...
pub const LW: usize = 512;
/// See [`LW`].
pub const LH: usize = 256;
/// ... the map in its top-left 295 x 196.
pub const PW: usize = 295;
/// See [`PW`].
pub const PH: usize = 196;
/// DICE's wrapped size of a map picture (DXT5, one level).
pub const LEVEL_SIZE: usize = 131_228;
/// The loading pictures' folder.
pub const FOLDER: &str = "Awards/images/loadingScreens";
/// The match selector's pictures' folder.
pub const LEVEL_FOLDER: &str = "Awards/images/Levels";
/// The installed WW2 levels and BF1943's loading picture of each (`ww2_levels.LEVELS`, the rebuild's order).
pub const LEVELS: [(&str, &str); 4] = [
    ("wake_island_s", "levels/wake_island_s/ui/load_image_wake"),
    ("guadal_canal", "levels/guadal_canal/ui/load_image_guadal"),
    ("iwo_jima_s", "levels/iwo_jima_s/ui/load_image_iwo"),
    ("coral_sea", "levels/coral_sea/ui/load_image_coral"),
];

const HEADER: usize = texture::HEADER;
const BGRA8: u32 = 9;

fn u32_at(b: &[u8], i: usize) -> u32 {
    b.get(4 * i..4 * i + 4)
        .and_then(|s| s.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// Python's `round` of a float (half to even) as a whole number.
fn py_round(v: f64) -> usize {
    v.round_ties_even() as usize
}

/// BF1943's loading picture (the Xbox resource's bytes) as a 1280 x 720 RGB picture at 16:9.
///
/// # Errors
/// The converted picture is not BGRA8, or narrower than 16:9; the texture does not convert.
pub fn picture(xbox: &[u8], name: &str) -> Result<Pic, String> {
    let pc = texture::convert(xbox).map_err(|e| format!("{name}: {e}"))?;
    let (fmt, w, h) = (u32_at(&pc, 2), u32_at(&pc, 4) as usize, u32_at(&pc, 5) as usize);
    if fmt != BGRA8 {
        return Err(format!("{name}: PC format {fmt}, expected 9 (B8G8R8A8)"));
    }
    let bgra = pc
        .get(HEADER..HEADER + w * h * 4)
        .ok_or_else(|| format!("{name}: {w} x {h} cut short"))?;
    let rgb: Vec<u8> = bgra
        .chunks_exact(4)
        .flat_map(|p| match p {
            [b, g, r, _] => [*r, *g, *b],
            _ => [0, 0, 0],
        })
        .collect();
    let img = Pic::of(w, h, 3, rgb).ok_or_else(|| format!("{name}: {w} x {h} cut short"))?;
    let sw = py_round(w as f64 * H as f64 / h as f64);
    if sw < W {
        return Err(format!("{name}: {w} x {h} is narrower than 16:9"));
    }
    let img = resize(&img, sw, H, Filter::Lanczos);
    let x0 = (sw - W) / 2;
    Ok(crop(&img, x0, 0, x0 + W, H))
}

/// The loading picture as DICE's match-selector picture (512 x 256 RGBA: the picture cut at the centre to 295:196
/// and scaled into the top-left 295 x 196, opaque; the rest white at alpha 0).
#[must_use]
pub fn level_picture(rgb: &Pic) -> Pic {
    let cw = py_round(H as f64 * PW as f64 / PH as f64);
    let x0 = (W - cw) / 2;
    let small = resize(&crop(rgb, x0, 0, x0 + cw, H), PW, PH, Filter::Lanczos);
    let mut out = Pic::new(LW, LH, 4);
    for (i, p) in out.px.chunks_exact_mut(4).enumerate() {
        let (y, x) = (i / LW, i % LW);
        let px = if y < PH && x < PW {
            let s = (y * PW + x) * 3;
            small
                .px
                .get(s..s + 3)
                .map_or([0, 0, 0, 255], |c| [c[0], c[1], c[2], 255])
        } else {
            [255, 255, 255, 0]
        };
        p.copy_from_slice(&px);
    }
    out
}

fn image(p: &Pic) -> texwrite::Image {
    texwrite::Image {
        h: p.h,
        w: p.w,
        ch: p.ch,
        px: p.px.clone(),
    }
}

/// The picture encoded in DICE's form: `enc` one level, `fmt` and flags 1.
fn resource(p: &Pic, enc: texwrite::Encoding, fmt: u32) -> Result<Vec<u8>, String> {
    let level = texwrite::Prepared::new(&image(p), enc)
        .ok_or("a picture the encoder does not take")?
        .encode();
    texwrite::resource(fmt, 1, p.w as u32, p.h as u32, &[&level]).ok_or_else(|| "more than 15 levels".into())
}

fn header(res: &[u8]) -> [u32; 7] {
    [
        u32_at(res, 0),
        u32_at(res, 1),
        u32_at(res, 2),
        u32_at(res, 3),
        u32_at(res, 4),
        u32_at(res, 5),
        u32_at(res, 7),
    ]
}

fn decode_rgb(res: &[u8], w: usize, h: usize, fmt: u32) -> Result<Vec<[i32; 3]>, String> {
    texcheck::decode(res.get(HEADER..).unwrap_or_default(), w as i64, h as i64, fmt)
        .map(|(_, _, px)| px)
        .ok_or_else(|| format!("decode: a {w} x {h} level of format {fmt} the decoder does not read"))
}

/// The written loading picture read back: DICE's header (version 3, DXT1, flags 1, 1280 x 720, one level) and
/// wrapped size, and at least 30 dB against the picture it was made from. Returns (the wrapped resource, the PSNR).
///
/// # Errors
/// Any of those not so.
pub fn check(res: &[u8], rgb: &Pic) -> Result<(Vec<u8>, f64), String> {
    let hd = header(res);
    if hd != [3, 0, 0, 1, W as u32, H as u32, 1] {
        return Err(format!("loading picture header {hd:?}, not DICE's"));
    }
    let wrapped = texwrite::wrapped(res, b"ITexture").ok_or("a resource of 4 GB or more cannot be wrapped")?;
    if wrapped.len() != SIZE {
        return Err(format!(
            "loading picture {} bytes wrapped, DICE's are {SIZE}",
            wrapped.len()
        ));
    }
    let back = decode_rgb(res, W, H, 0)?;
    let a: Vec<f64> = back.iter().flat_map(|p| p.map(f64::from)).collect();
    let b: Vec<f64> = rgb.px.iter().map(|&v| f64::from(v)).collect();
    let p = psnr(&a, &b);
    if p < 30.0 {
        return Err(format!(
            "loading picture: {p:.1} dB against its source after DXT1, expected 30+"
        ));
    }
    Ok((wrapped, p))
}

/// The written map picture read back: DICE's header (DXT5, flags 1, 512 x 256, one level) and wrapped size, its
/// visible part at least 28 dB against the source, the alpha opaque over the picture (250 or more) and clear outside
/// it (from 4 texels past it: the DXT5 blocks). Returns (the wrapped resource, the PSNR).
///
/// # Errors
/// Any of those not so.
pub fn level_check(res: &[u8], rgba: &Pic) -> Result<(Vec<u8>, f64), String> {
    let hd = header(res);
    if hd != [3, 0, 2, 1, LW as u32, LH as u32, 1] {
        return Err(format!("map picture header {hd:?}, not DICE's"));
    }
    let wrapped = texwrite::wrapped(res, b"ITexture").ok_or("a resource of 4 GB or more cannot be wrapped")?;
    if wrapped.len() != LEVEL_SIZE {
        return Err(format!(
            "map picture {} bytes wrapped, DICE's are {LEVEL_SIZE}",
            wrapped.len()
        ));
    }
    let back = decode_rgb(res, LW, LH, 2)?;
    let mut a = Vec::with_capacity(PW * PH * 3);
    let mut b = Vec::with_capacity(PW * PH * 3);
    for y in 0..PH {
        for x in 0..PW {
            a.extend(back.get(y * LW + x).map_or([0.0; 3], |p| p.map(f64::from)));
            let s = (y * LW + x) * 4;
            b.extend(
                rgba.px
                    .get(s..s + 3)
                    .unwrap_or(&[0, 0, 0])
                    .iter()
                    .map(|&v| f64::from(v)),
            );
        }
    }
    let p = psnr(&a, &b);
    let alpha: Vec<i32> = decode_rgb(res, LW, LH, 19)?.iter().map(|v| v[0]).collect();
    let at = |y: usize, x: usize| alpha.get(y * LW + x).copied().unwrap_or(0);
    let inside = (0..PH)
        .flat_map(|y| (0..PW).map(move |x| (y, x)))
        .map(|(y, x)| at(y, x))
        .min()
        .unwrap_or(0);
    let below = alpha
        .get((PH + 4) * LW..)
        .unwrap_or_default()
        .iter()
        .copied()
        .max()
        .unwrap_or(0);
    let right = (0..LH)
        .flat_map(|y| (PW + 4..LW).map(move |x| (y, x)))
        .map(|(y, x)| at(y, x))
        .max()
        .unwrap_or(0);
    if p < 28.0 || inside < 250 || below > 0 || right > 0 {
        return Err(format!(
            "map picture: {p:.1} dB, alpha {inside} inside, {} outside",
            below.max(right)
        ));
    }
    Ok((wrapped, p))
}

/// BF1943's loading picture of a level: the first of its own bundles holding it (the level's `ui/multiplayer`
/// bundle, else its level bundle).
fn load_image(src: &MadeSources, lv: &str, image: &str) -> Result<Vec<u8>, Bf1943Error> {
    let want = format!("{image}.res");
    let dir = src.xbla.join("levels").join(lv);
    for b in [
        dir.join("ui").join("multiplayer-00.fbrb"),
        dir.join("reduced-level-00.fbrb"),
    ] {
        if b.is_file()
            && let Some(n) = super::entry_name(&b, &want)?
        {
            return read_entry(&b, &n);
        }
    }
    Err(pipe(format!("{lv}: no {want} in its bundles")))
}

/// Makes every installed level's loading and match-selector picture.
///
/// # Errors
/// A source missing, a picture that does not convert, a read-back that fails DICE's form.
pub fn produce(src: &MadeSources, rep: &mut MadeReport, log: &mut dyn FnMut(&str)) -> Result<(), Bf1943Error> {
    let mut done = Vec::new();
    for (lv, image) in LEVELS {
        let rgb = picture(&load_image(src, lv, image)?, image).map_err(pipe)?;
        let res = resource(&rgb, texwrite::Encoding::Dxt1, 0).map_err(|e| pipe(format!("{lv}: {e}")))?;
        let (wrapped, p) = check(&res, &rgb).map_err(|e| pipe(format!("{lv}: {e}")))?;
        let rgba = level_picture(&rgb);
        let lres = resource(&rgba, texwrite::Encoding::Dxt5, 2).map_err(|e| pipe(format!("{lv}: {e}")))?;
        let (lwrapped, lp) = level_check(&lres, &rgba).map_err(|e| pipe(format!("{lv}: {e}")))?;
        rep.made
            .push(Made::new("loading-pictures", format!("{FOLDER}/{lv}.res"), wrapped));
        rep.made.push(Made::new(
            "loading-pictures",
            format!("{LEVEL_FOLDER}/{lv}.res"),
            lwrapped,
        ));
        done.push(format!("{lv} ({p:.1} dB; map picture {lp:.1} dB)"));
    }
    log(&format!("  loading and match-selector pictures: {}", done.join(", ")));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_map_picture_has_dices_shape() {
        let mut rgb = Pic::new(W, H, 3);
        for (i, v) in rgb.px.iter_mut().enumerate() {
            *v = (i % 251) as u8;
        }
        let m = level_picture(&rgb);
        assert_eq!((m.w, m.h, m.ch), (LW, LH, 4));
        assert_eq!(m.px.get(3), Some(&255));
        assert_eq!(
            m.px.get((PH * LW) * 4..(PH * LW) * 4 + 4),
            Some(&[255, 255, 255, 0][..])
        );
        assert_eq!(m.px.get(PW * 4..PW * 4 + 4), Some(&[255, 255, 255, 0][..]));
    }

    #[test]
    fn a_wrong_header_is_refused() {
        let res = vec![0u8; 200];
        let rgb = Pic::new(W, H, 3);
        assert!(check(&res, &rgb).is_err_and(|e| e.starts_with("loading picture header [0, 0, 0, 0, 0, 0, 0]")));
    }

    #[test]
    fn dices_forms_read_back() {
        let mut rgb = Pic::new(W, H, 3);
        for (i, v) in rgb.px.iter_mut().enumerate() {
            *v = ((i / 3) % 97) as u8;
        }
        let res = resource(&rgb, texwrite::Encoding::Dxt1, 0).unwrap_or_default();
        assert!(check(&res, &rgb).is_ok_and(|(w, _)| w.len() == SIZE));
        let rgba = level_picture(&rgb);
        let lres = resource(&rgba, texwrite::Encoding::Dxt5, 2).unwrap_or_default();
        assert!(level_check(&lres, &rgba).is_ok_and(|(w, _)| w.len() == LEVEL_SIZE));
    }
}
