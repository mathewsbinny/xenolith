//! BF1943's music waves in BFBC2: the loading loop (`ww2_loading.py`), the main-menu music and the pause menu's
//! (`ww2_menu_music.py`), the levels' radio music (`wake_level.port_sounds` over the levels' `sound/beach_music`).
//!
//! A BF1943 `Audio.WaveAsset` partition in BFBC2's schema ([`wave_asset_pc`]): the fields in the order of DICE's
//! own PC `WaveAsset` (the stock `Nam_InGame_Menu_Wave`, read as the template), BF1943's value where it has the
//! field, the template's where it does not (`MemoryReportGroup`, `RemixToQuad`), the two BF1943 fields BFBC2 lacks
//! (`SampleRate`, `ResampleQuality`) dropped; the `Classification` reference null, as the suite's port resolver
//! leaves it (the classification partitions are in no PC bundle), except for the menu music, which takes Vietnam's
//! menu wave's (`set_classification`); `IsStreaming` false, the audio being converted into memory
//! (`soundport::not_streaming`). The partition is written fresh (`dbx.write`: the string table in first-use order),
//! as the rebuild's port wrote it.
//!
//! The wave resource: EA-XMA to EA-XAS in memory ([`x360_frostbite::wavport::convert`], BF1943 source, word 14
//! zero), a streamed wave's audio taken from its `_waveDataSns_<segment>` entries in `streaming_sounds-00.fbrb`.
//!
//! The pause menu: `ww2_common`'s level bundle carries Vietnam's pause-menu music (`NAM_InGame_Menu_01`, a
//! `SoundTemplate` on `NAM_Ambient_Menu_Abstract_Wave`); its WW2 copy plays BF1943's menu music (BF1943 has no pause
//! track of its own): the one wave reference re-pointed, imported as DbxEdit's `import --like` does. Vietnam-derived:
//! behind [`super::MadeOptions::vietnam_donor`]. Without it (BF1943 Vanilla) the pause menu is silent, as BF1943's
//! (its in-match bundles hold no music wave): `NAM_SoundStates`' `Menu` state gets DICE's null `BypassSound`
//! ([`silent_menu_state`]).

use std::path::Path;

use x360_frostbite::{dbx, dbxedit, fbrb, wavport};

use super::{Made, MadeOptions, MadeReport, MadeSources, Refused, align, pipe, read_entries, read_entry, stock};
use crate::Bf1943Error;

/// DICE's PC wave the fields are ordered and filled by, and the menu music's classification donor (stock).
pub const TEMPLATE: &str = "Sound/Music/Vietnam/Menu_and_Loading/Nam_InGame_Menu_Wave.dbx";
/// The stock bundle holding [`TEMPLATE`].
pub const TEMPLATE_BUNDLE: &str = "menu/main/mainmenu-00.fbrb";
/// The partition type.
pub const WAVE_TYPE: &str = "Audio.WaveAsset";
/// BF1943's fields BFBC2's `WaveAsset` does not have.
pub const DROPPED: [&str; 2] = ["SampleRate", "ResampleQuality"];
/// BF1943's main-menu music.
pub const MENU_WAVE: &str = "sound/beach_music/bmus_menu_001_wave";
/// BF1943's loading loop (every level's `ui/multiplayer` bundle holds it; Coral Sea's is read).
pub const LOADING_WAVE: &str = "sound/beach_music/bmus_jploadingloop_wave";
/// The levels whose radios play BF1943's radio music (Coral Sea has none).
pub const RADIO_LEVELS: [&str; 3] = ["guadal_canal", "iwo_jima_s", "wake_island_s"];
/// The radio waves.
pub const RADIO_WAVES: [&str; 11] = [
    "sound/beach_music/bmus_radioamerican_wave",
    "sound/beach_music/bmus_radiobf_wave",
    "sound/beach_music/bmus_radiochangechannel_01_wave",
    "sound/beach_music/bmus_radiochangechannel_02_wave",
    "sound/beach_music/bmus_radiochangechannel_03_wave",
    "sound/beach_music/bmus_radiochangechannel_04_wave",
    "sound/beach_music/bmus_radiochangechannel_05_wave",
    "sound/beach_music/bmus_radiochangechannel_06_wave",
    "sound/beach_music/bmus_radiochangechannel_07_wave",
    "sound/beach_music/bmus_radiochangechannel_08_wave",
    "sound/beach_music/bmus_radiojapan_wave",
];
/// The radios' sound templates: whole BF1943 `SoundTemplate` graphs (audio connections rebuilt, fills), the suite's
/// general partition port (`dbxport` / `soundport`), which xenolith does not have yet.
pub const RADIO_TEMPLATES: [&str; 2] = ["sound/beach_music/bmus_radiojp", "sound/beach_music/bmus_radious"];
/// Vietnam's pause-menu music (stock `nam_common` level bundle).
pub const PAUSE: &str = "Sound/Music/Vietnam/Menu_and_Loading/NAM_InGame_Menu_01.dbx";
/// The wave [`PAUSE`] plays in the stock game.
pub const PAUSE_WAVE: &str = "sound/music/vietnam/menu_and_loading/nam_ambient_menu_abstract_wave/";

/// BF1943's wave partition in BFBC2's schema (see the module text), its `Classification` null.
///
/// # Errors
/// As [`align::asset_pc`]; a `Classification` that is no reference or an `IsStreaming` that is no scalar.
pub fn wave_asset_pc(source: &[u8], template: &[u8]) -> Result<Vec<u8>, String> {
    align::asset_pc(source, template, WAVE_TYPE, &DROPPED, &mut |out, n, e| match n {
        "Classification" => align::set_ref(out, e, "null"),
        "IsStreaming" => align::set_bool(e, false),
        _ => Ok(()),
    })
}

/// A ported wave's null `Classification` set to `donor_ref` (`set_classification`): its XML edited and imported as
/// DbxEdit's `import --like <the ported wave>` does, so the string table is the ported file's with the new string
/// added.
///
/// # Errors
/// Not exactly one null `Classification`, an import that guesses, a read-back without the reference.
pub fn set_classification(ported: &[u8], donor_ref: &str) -> Result<Vec<u8>, String> {
    let x = dbx::to_xml(ported).map_err(|e| e.to_string())?;
    let null = "<field ref=\"null\" name=\"Classification\" />";
    if x.matches(null).count() != 1 {
        return Err("expected one null Classification".into());
    }
    let y = x.replace(null, &format!("<field ref=\"{donor_ref}\" name=\"Classification\" />"));
    let (bin, r) = dbxedit::reimport(&y, ported).map_err(|e| e.to_string())?;
    if !r.guesses.is_empty() {
        return Err(format!("types guessed: {:?}", r.guesses));
    }
    let back = dbx::to_xml(&bin).map_err(|e| e.to_string())?;
    if !back.contains(&format!("ref=\"{donor_ref}\" name=\"Classification\"")) {
        return Err("Classification read back otherwise".into());
    }
    Ok(bin)
}

/// The reference a partition's `Classification` field holds (the menu music's donor).
fn classification_of(data: &[u8]) -> Result<String, String> {
    let f = dbx::parse(data).map_err(|e| e.to_string())?;
    let i = align::instance_of(&f, WAVE_TYPE).ok_or("no WaveAsset")?;
    let c = f.child(i, "Classification").ok_or("no Classification")?;
    f.attr(c, "ref")
        .filter(|r| *r != "null")
        .map(str::to_owned)
        .ok_or_else(|| "a null Classification".into())
}

/// The streamed segments of `wave` (a partition name ending `_wave`) from the streaming bundle: `_waveDataSns_<i>`.
fn sns_streams(sns: &Path, wave: &str) -> Result<[Option<Vec<u8>>; 3], Bf1943Error> {
    let mut out: [Option<Vec<u8>>; 3] = [None, None, None];
    let Some(stem) = wave.strip_suffix("_wave") else {
        return Ok(out);
    };
    let h = fbrb::entries_path(sns).map_err(|e| pipe(format!("{}: {e}", sns.display())))?;
    let mut names = Vec::new();
    for i in 0..3 {
        let k = format!("{stem}_wavedatasns_{i}.res");
        if h.entries
            .iter()
            .any(|e| !e.is_deleted() && e.name.eq_ignore_ascii_case(&k))
        {
            names.push((i, k));
        }
    }
    if names.is_empty() {
        return Ok(out);
    }
    let keys: Vec<&str> = names.iter().map(|(_, k)| k.as_str()).collect();
    for ((i, _), d) in names.iter().zip(read_entries(sns, &keys)?) {
        if let Some(slot) = out.get_mut(*i) {
            *slot = Some(d);
        }
    }
    Ok(out)
}

/// The wave resource `<wave>.res` of the Xbox bundle, converted (streamed segments from `sns`).
fn wave_res(bundle: &Path, sns: &Path, wave: &str) -> Result<(String, Vec<u8>), Bf1943Error> {
    let name = super::entry_name(bundle, &format!("{wave}.res"))?
        .ok_or_else(|| pipe(format!("{}: no {wave}.res", bundle.display())))?;
    let raw = read_entry(bundle, &name)?;
    let streams = sns_streams(sns, wave)?;
    let refs = [streams[0].as_deref(), streams[1].as_deref(), streams[2].as_deref()];
    let pc = wavport::convert(&raw, "bf1943", &refs, 0).ok_or_else(|| pipe(format!("{name}: does not convert")))?;
    Ok((name, pc))
}

fn push_unique(rep: &mut MadeReport, m: Made) {
    if !rep
        .made
        .iter()
        .any(|o| o.name.eq_ignore_ascii_case(&m.name) && o.data == m.data)
    {
        rep.made.push(m);
    }
}

/// One wave: its partition ([`wave_asset_pc`], then [`set_classification`] when a donor reference is given) and its
/// resource.
fn wave(
    group: &'static str,
    bundle: &Path,
    sns: &Path,
    wave: &str,
    template: &[u8],
    classification: Option<&str>,
    rep: &mut MadeReport,
) -> Result<(), Bf1943Error> {
    let dname = super::entry_name(bundle, &format!("{wave}.dbx"))?
        .ok_or_else(|| pipe(format!("{}: no {wave}.dbx", bundle.display())))?;
    let mut d = wave_asset_pc(&read_entry(bundle, &dname)?, template).map_err(|e| pipe(format!("{dname}: {e}")))?;
    if let Some(c) = classification {
        d = set_classification(&d, c).map_err(|e| pipe(format!("{dname}: {e}")))?;
    }
    push_unique(rep, Made::new(group, dname, d));
    let (rname, r) = wave_res(bundle, sns, wave)?;
    push_unique(rep, Made::new(group, rname, r));
    Ok(())
}

/// Vietnam's pause-menu music re-pointed at BF1943's menu wave (`menu_wave_ref`: `<partition>/<instance guid>`).
///
/// # Errors
/// Not exactly one reference to Vietnam's menu wave, another Vietnam music reference left, an import that guesses.
pub fn pause_menu(stock_pause: &[u8], menu_wave_ref: &str) -> Result<Vec<u8>, String> {
    let x = dbx::to_xml(stock_pause).map_err(|e| e.to_string())?;
    let pat = format!("ref=\"{PAUSE_WAVE}");
    let hits: Vec<usize> = x.match_indices(&pat).map(|(i, _)| i).collect();
    let [at] = hits.as_slice() else {
        return Err(format!("{} wave references (expected one)", hits.len()));
    };
    let end = at
        + 5
        + x.get(at + 5..)
            .and_then(|r| r.find('"'))
            .ok_or("unterminated reference")?;
    let mut y = x.clone();
    y.replace_range(at..=&end, &format!("ref=\"{menu_wave_ref}\""));
    if y.contains("ref=\"sound/music/vietnam/") {
        return Err("another Vietnam music reference".into());
    }
    let (bin, r) = dbxedit::reimport(&y, stock_pause).map_err(|e| e.to_string())?;
    if !r.guesses.is_empty() {
        return Err(format!("types guessed: {:?}", r.guesses));
    }
    Ok(bin)
}

/// Vietnam's sound states (stock `nam_common` level bundle; `ww2_common`'s copy as it is in the BF1943+ set).
pub const SOUND_STATES: &str = "Sound/NAM_SoundStates.dbx";

/// The sound states with the `Menu` state's `BypassSound` null (DICE's `Default` state has it so): the in-match
/// pause menu plays no music, as BF1943's pause menu.
///
/// # Errors
/// Not exactly one `Menu` state naming the pause music, an import that guesses.
pub fn silent_menu_state(stock_states: &[u8]) -> Result<Vec<u8>, String> {
    let x = dbx::to_xml(stock_states).map_err(|e| e.to_string())?;
    let pat = format!("ref=\"{}/", PAUSE.trim_end_matches(".dbx").to_ascii_lowercase());
    let hits: Vec<usize> = x.match_indices(&pat).map(|(i, _)| i).collect();
    let [at] = hits.as_slice() else {
        return Err(format!("{} pause-music references (expected one)", hits.len()));
    };
    let tail = x.get(*at..).ok_or("reference")?;
    let len = tail
        .get(5..)
        .and_then(|r| r.find('"'))
        .ok_or("unterminated reference")?
        + 6;
    if !tail.get(len..).is_some_and(|r| r.starts_with(" name=\"BypassSound\"")) {
        return Err("the pause music is not a BypassSound".into());
    }
    let mut y = x.clone();
    y.replace_range(*at..*at + len, "ref=\"null\"");
    let (bin, r) = dbxedit::reimport(&y, stock_states).map_err(|e| e.to_string())?;
    if !r.guesses.is_empty() {
        return Err(format!("types guessed: {:?}", r.guesses));
    }
    Ok(bin)
}

/// Makes the music waves.
///
/// # Errors
/// A source bundle or partition missing or changed, a wave that does not convert.
pub fn produce(
    src: &MadeSources,
    opts: MadeOptions,
    rep: &mut MadeReport,
    log: &mut dyn FnMut(&str),
) -> Result<(), Bf1943Error> {
    let template = read_entry(&stock(src, TEMPLATE_BUNDLE), TEMPLATE)?;
    let sns = src.xbla.join("streaming_sounds-00.fbrb");
    let n0 = rep.made.len();
    // the loading loop (each level's loader bundle)
    let ui = src
        .xbla
        .join("levels")
        .join("coral_sea")
        .join("ui")
        .join("multiplayer-00.fbrb");
    wave("loading-music", &ui, &sns, LOADING_WAVE, &template, None, rep)?;
    // the main-menu music, its Classification as Vietnam's menu wave's (ww2_common's level bundle)
    let cls = classification_of(&template).map_err(|e| pipe(format!("{TEMPLATE}: {e}")))?;
    let mm = src.xbla.join("menu").join("main").join("mainmenu-00.fbrb");
    wave("menu-music", &mm, &sns, MENU_WAVE, &template, Some(&cls), rep)?;
    // the radios
    for lv in RADIO_LEVELS {
        let b = src.xbla.join("levels").join(lv).join("reduced-level-00.fbrb");
        for w in RADIO_WAVES {
            wave("stings", &b, &sns, w, &template, None, rep)?;
        }
    }
    for t in RADIO_TEMPLATES {
        rep.refused.push(Refused {
            group: "stings",
            name: format!("{t}.dbx"),
            reason: "a BF1943 SoundTemplate graph: needs the suite's general partition port (dbxport + soundport: \
                     audio connections rebuilt, DICE's sound fills), not in xenolith yet (P4)"
                .into(),
        });
    }
    // the pause menu (Vietnam's partition, BF1943's wave)
    if opts.vietnam_donor {
        let mw = rep
            .made
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(&format!("{MENU_WAVE}.dbx")))
            .ok_or_else(|| pipe("the menu wave was not made"))?;
        let f = dbx::parse(&mw.data).map_err(|e| pipe(e.to_string()))?;
        let pi = f
            .partition()
            .and_then(|p| f.attr(p, "primaryInstance"))
            .ok_or_else(|| pipe("menu wave: no primary instance"))?;
        let r = format!("{MENU_WAVE}/{}", pi.to_ascii_lowercase());
        let nam = stock(src, "levels/nam_common/level-00.fbrb");
        let pause = read_entry(&nam, PAUSE)?;
        let d = pause_menu(&pause, &r).map_err(|e| pipe(format!("{PAUSE}: {e}")))?;
        rep.made.push(Made::new("menu-music", PAUSE, d));
    } else {
        // BF1943 Vanilla: the pause menu silent, as BF1943's is (no music wave in its in-match bundles; the user's
        // ruling 2026-12-06): Vietnam's Menu sound state plays no bypass sound, as DICE's Default state
        let nam = stock(src, "levels/nam_common/level-00.fbrb");
        let states = read_entry(&nam, SOUND_STATES)?;
        let d = silent_menu_state(&states).map_err(|e| pipe(format!("{SOUND_STATES}: {e}")))?;
        rep.made.push(Made::new("menu-music", SOUND_STATES, d));
    }
    log(&format!("  waves: {} entries made", rep.made.len() - n0));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use x360_frostbite::dbx::{DbxFile, Element};

    fn wave_file(fields: &[(&str, &str)], extra_ref: Option<&str>, sample_rate: bool) -> Vec<u8> {
        let mut f = DbxFile::default();
        let mut kids = vec![Element::text(&mut f, "field", &[("name", "Name")], "Sound/X_Wave")];
        if let Some(r) = extra_ref {
            kids.push(Element::text(
                &mut f,
                "field",
                &[("ref", r), ("name", "Classification")],
                "",
            ));
        }
        if sample_rate {
            kids.push(Element::numbers(
                &mut f,
                "field",
                &[("name", "SampleRate")],
                4,
                &48000u32.to_be_bytes(),
            ));
        }
        for (n, v) in fields {
            kids.push(Element::text(&mut f, "field", &[("name", n)], v));
        }
        kids.push(Element::scalar(&mut f, "field", 6, &[("name", "IsStreaming")], [1, 1]));
        let inst = Element::container(
            &mut f,
            "instance",
            &[("guid", "I"), ("type", "Audio.WaveAsset"), ("id", "X")],
            kids,
        );
        let p = Element::container(
            &mut f,
            "partition",
            &[("guid", "P"), ("primaryInstance", "I")],
            vec![inst],
        );
        f.roots.push(p);
        dbx::write(&f).unwrap_or_default()
    }

    #[test]
    fn wave_takes_the_template_order_and_fills() {
        let src = wave_file(&[("SourceFile", "x.wav")], Some("sound/classifications/c/1"), true);
        let tpl = wave_file(
            &[
                ("MemoryReportGroup", "MemoryReportGroup_default"),
                ("SourceFile", "t.wav"),
            ],
            Some("a/b"),
            false,
        );
        let got = wave_asset_pc(&src, &tpl).unwrap_or_default();
        let x = dbx::to_xml(&got).unwrap_or_default();
        let order: Vec<&str> = x
            .match_indices("name=\"")
            .map(|(i, _)| x.get(i + 6..i + 20).unwrap_or(""))
            .collect();
        assert!(order.first().is_some_and(|s| s.starts_with("Name")));
        assert!(x.contains("MemoryReportGroup_default") && x.contains("x.wav") && !x.contains("t.wav"));
        assert!(x.contains("ref=\"null\"") && !x.contains("SampleRate"));
        assert!(x.contains("<field name=\"IsStreaming\">false</field>"));
        let with = set_classification(&got, "a/c").unwrap_or_default();
        assert!(dbx::to_xml(&with).unwrap_or_default().contains("ref=\"a/c\""));
    }

    #[test]
    fn unknown_fields_are_refused() {
        let src = wave_file(&[("Odd", "1")], None, false);
        let tpl = wave_file(&[], None, false);
        assert!(wave_asset_pc(&src, &tpl).is_err());
    }
}
