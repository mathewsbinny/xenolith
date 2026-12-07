//! The rifle grenade's pieces: `anims.py` (the Garand rifle grenade animations moved to the Type 5's grenade seat).

use super::{Ctx, Out, anims, fail};
use crate::Bf1943Error;

/// `attachments.REST_7` rounded to 4 places as `anims.py`'s `SEAT`: `jntWpn_7`'s offset from `jntWpn_1` with a grenade
/// loaded (the Type 5's).
pub const SEAT: [f64; 3] = [0.0, 0.0973, 1.4162];
const SET: &str = "animations/weapons/handheld/m1garand_rgl";

/// `anims.py`'s `MOVES`: animation -> how its grenade-bone track moves.
#[must_use]
pub fn moves() -> Vec<(String, &'static str)> {
    let mut m = Vec::new();
    for a in ["1p_altdeploy", "1p_lower", "1p_undeploy"] {
        m.push((format!("{SET}/1p/{a}"), "rest"));
    }
    for a in [
        "crouchaltdeploy",
        "crouchdeploy",
        "crouchundeploy",
        "standaltdeploy",
        "standdeploy",
        "standundeploy",
    ] {
        m.push((format!("{SET}/3p/{a}"), "rest"));
    }
    m.push((format!("{SET}/1p/1p_fire"), "travel"));
    m.push((format!("{SET}/1p/1p_zoomfire"), "travel"));
    m.push((format!("{SET}/3p/crouchreload"), "ramp"));
    m
}

/// `anims.py main()`: the moved animations, under their own names.
///
/// # Errors
/// A stock animation missing, or the shift refused.
pub fn build_anims(ctx: &Ctx<'_>) -> Result<Out, Bf1943Error> {
    let mut out = Out::default();
    for (name, how) in moves() {
        let b = ctx.stock(&format!("{name}.res"))?;
        let data = if how == "travel" {
            let first = anims::tracks(&b, &name, true)?
                .into_iter()
                .filter(|t| t.name == "jntWpn_7")
                .filter_map(|t| t.position.first().map(|k| k.1.clone()))
                .next_back();
            let Some(first) = first else {
                return fail(format!("{name}: no jntWpn_7 track to keep the launch from"));
            };
            let mut d = [0.0; 3];
            for ((x, s), f) in d
                .iter_mut()
                .zip(SEAT)
                .zip(first.iter().copied().chain(std::iter::repeat(0.0)))
            {
                let v = s - f;
                *x = format!("{v:.6}").parse().unwrap_or(v);
            }
            anims::shift(&b, "jntWpn_7", None, Some(d), false, &name)?
        } else {
            anims::shift(&b, "jntWpn_7", Some(SEAT), None, how == "ramp", &name)?
        };
        out.write(&format!("{name}.res"), data);
        out.say(format!("{} ({how})", name.splitn(5, '/').last().unwrap_or(&name)));
    }
    Ok(out)
}
