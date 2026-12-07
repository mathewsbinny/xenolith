//! BF1943's multiplayer voice-over in BFBC2 (`wake_vo.py`, producers P2): the waves and the two line banks.
//!
//! BF1943's lines live in `Sound/VO/VO_EN` and `Sound/VO/VO_Common` (`DialogLineNode`s and `VoiceOverTree` entries:
//! a line's hashed name, its folder and wave count), its waves in `Sound/VO/EN/MP/...` and `Sound/VO/Common/MP/...`
//! (every level's `vo/en` bundle; the audio streamed from `streaming_sounds-00.fbrb`). Ported for the English game
//! (EN and Common).
//!
//! - **waves** ([`waves`]): each wave resource EA-XMA to EA-XAS in memory ([`x360_frostbite::wavport::convert`],
//!   BF1943 source, word 14 zero), under its own name: group `vo`, the entries of each level's `vo/en-00.fbrb`.
//! - **line banks** ([`bank`]): BFBC2's bank as it loads (the union of the copies in `nam_common`, `mp_common` and
//!   `sp_common`: the first is the base, the others add their `DialogLineNode`s and tree entries), plus BF1943's lines
//!   (each `DialogLineNode` BFBC2 does not have, with DICE's `Priority` 0 and `BlockAllSoundsWithLowerPriority` false
//!   where BF1943's lacks them) and tree entries. The Japanese side speaks Japanese (the user, 2026-11-14): its 40
//!   lines recorded twice share their hashed names, so `VO_EN`'s English `Beach_MP_Jap` entries are left out and the
//!   name resolves to `VO_Common`'s alone. The merged XML is imported as DbxEdit's `import --like <BFBC2's copy>`
//!   ([`x360_frostbite::dbxedit::reimport`]). Group `vo`, in each level's level bundle.
//!
//! The trigger asset (`Sound/VO_Triggers/VO_Triggers`, the suite's general partition port `dbxport`) and the
//! levels' game-info triggers are level-build work (P4), not made here.

use std::path::{Path, PathBuf};

use regex::Regex;
use x360_frostbite::{dbxedit, fbrb};

use super::{Made, MadeReport, MadeSources, pipe, read_entries, read_entry};
use crate::Bf1943Error;

/// The levels whose `vo/en-00.fbrb` the waves come from (the WW2 levels bfo installs).
pub const LEVELS: [&str; 4] = ["coral_sea", "guadal_canal", "iwo_jima_s", "wake_island_s"];
/// The wave folders ported (English and the language-independent Japanese speech).
pub const VO_DIRS: [&str; 2] = ["sound/vo/en/mp/", "sound/vo/common/mp/"];
/// The line banks, as BFBC2 names them (lower case, the recipe's spelling).
pub const BANKS: [&str; 2] = ["sound/vo/vo_en", "sound/vo/vo_common"];
/// BFBC2's copies of the banks, in the order they are merged (the first holding a bank is its base).
pub const BANK_FROM: [&str; 3] = [
    "Package/levels/nam_common/level-00.fbrb",
    "Dist/win32/levels/mp_common/level-00.fbrb",
    "Dist/win32/levels/sp_common/level-00.fbrb",
];
/// DICE's defaults for a BF1943 `DialogLineNode` field BFBC2's schema has and BF1943's line lacks.
pub const DIALOG_DEFAULTS: [(&str, &str); 2] = [
    ("Priority", "<field name=\"Priority\">0</field>"),
    (
        "BlockAllSoundsWithLowerPriority",
        "<field name=\"BlockAllSoundsWithLowerPriority\">false</field>",
    ),
];

fn inst_re() -> Regex {
    Regex::new(r#"(?s)\t<instance guid="([^"]+)" type="([^"]+)"[^>]*>.*?\n\t</instance>\n"#)
        .unwrap_or_else(|_| unreachable!())
}

fn entry_re() -> Regex {
    Regex::new(r#"(?s)\t\t\t<complex>\s*<field name="HashedName">(-?\d+)</field>.*?</complex>\n"#)
        .unwrap_or_else(|_| unreachable!())
}

fn array_re() -> Regex {
    Regex::new(r#"(?s)(\t\t<array name="VoiceOverEntries">\n)(.*?)(\t\t</array>)"#).unwrap_or_else(|_| unreachable!())
}

/// DbxEdit's XML of a partition (`DbxEdit xml`, the text the rebuild edited), its CR LF line ends read as LF (the
/// rebuild read the file in Python's text mode).
fn xml(data: &[u8], what: &str) -> Result<String, Bf1943Error> {
    dbxedit::convert(data)
        .map(|x| x.replace("\r\n", "\n"))
        .map_err(|e| pipe(format!("{what}: {e}")))
}

/// One bank merged ([`bank`]): `copies` are BFBC2's copies in [`BANK_FROM`] order (XML), `bf` BF1943's bank, `jp`
/// BF1943's `VO_Common` (for `VO_EN`: the Japanese side's hashed names), `None` otherwise. Returns the merged XML and
/// the counts (BFBC2 lines, BF1943 lines added, tree entries, BF1943 entries added, Japanese lines left out).
///
/// # Errors
/// No copy, or a base without a `VoiceOverEntries` array.
pub fn merge(copies: &[String], bf: &str, jp: Option<&str>) -> Result<(String, [usize; 5]), String> {
    let inst = inst_re();
    let entry = entry_re();
    let base = copies.first().ok_or("in none of BFBC2's banks")?;
    let mut guids: Vec<String> = Vec::new();
    let mut insts: Vec<String> = Vec::new();
    let mut entries: Vec<(String, String, bool)> = Vec::new();
    for (i, x) in copies.iter().enumerate() {
        for c in inst.captures_iter(x) {
            let (g, t) = (&c[1], &c[2]);
            if t == "Audio.DialogLineNode" && !guids.iter().any(|o| o == g) {
                guids.push(g.to_owned());
                if i > 0 {
                    insts.push(c[0].to_owned());
                }
            }
        }
        for c in entry.captures_iter(x) {
            entries.push((c[1].to_owned(), c[0].to_owned(), i == 0));
        }
    }
    let bfbc2_lines = guids.len();
    let mut added_lines = 0;
    for c in inst.captures_iter(bf) {
        if &c[2] != "Audio.DialogLineNode" || guids.iter().any(|o| o == &c[1]) {
            continue;
        }
        let mut block = c[0].to_owned();
        for (field, line) in DIALOG_DEFAULTS {
            if !block.contains(&format!("name=\"{field}\"")) {
                block = block.replacen("\n\t</instance>", &format!("\n\t\t{line}\n\t</instance>"), 1);
            }
        }
        insts.push(block);
        guids.push(c[1].to_owned());
        added_lines += 1;
    }
    let mut seen: std::collections::HashSet<String> = entries.iter().filter(|e| e.2).map(|e| e.0.clone()).collect();
    let mut extra: Vec<String> = Vec::new();
    for (h, block, isbase) in &entries {
        if !*isbase && seen.insert(h.clone()) {
            extra.push(block.clone());
        }
    }
    let japanese: std::collections::HashSet<String> = jp.map_or_else(std::collections::HashSet::new, |j| {
        entry.captures_iter(j).map(|c| c[1].to_owned()).collect()
    });
    let mut bf_entries = 0;
    let mut spoken_jp = 0;
    for c in entry.captures_iter(bf) {
        if japanese.contains(&c[1]) && c[0].contains("Beach_MP_Jap") {
            spoken_jp += 1;
            continue;
        }
        if seen.insert(c[1].to_owned()) {
            extra.push(c[0].to_owned());
            bf_entries += 1;
        }
    }
    let arr = array_re()
        .captures(base)
        .ok_or("BFBC2's copy has no VoiceOverEntries array")?;
    let at = arr.get(2).map_or(0, |m| m.end());
    let mut out = String::with_capacity(base.len() + extra.iter().map(String::len).sum::<usize>());
    out.push_str(base.get(..at).unwrap_or(""));
    for e in &extra {
        out.push_str(e);
    }
    out.push_str(base.get(at..).unwrap_or(""));
    let end = out.rfind("</partition>").ok_or("no </partition>")?;
    let tail = out.split_off(end);
    for i in &insts {
        out.push_str(i);
    }
    out.push_str(&tail);
    Ok((
        out,
        [bfbc2_lines, added_lines, seen.len() - bf_entries, bf_entries, spoken_jp],
    ))
}

/// BF1943's copy of `name` (`<name>.dbx`): the first bundle holding it in the rebuild's source order (top-level
/// bundles before the levels'), `vo-00.fbrb` before `levels/levels-common-00.fbrb`.
fn bf1943_bank(src: &MadeSources, name: &str) -> Result<Vec<u8>, Bf1943Error> {
    let want = format!("{name}.dbx");
    for b in [
        src.xbla.join("vo-00.fbrb"),
        src.xbla.join("levels").join("levels-common-00.fbrb"),
    ] {
        if let Some(n) = super::entry_name(&b, &want)? {
            return read_entry(&b, &n);
        }
    }
    Err(pipe(format!("{want}: in none of BF1943's bundles")))
}

/// One line bank (see the module text).
///
/// # Errors
/// A bundle or partition missing, a merge that fails, an import that guesses a type.
pub fn bank(src: &MadeSources, name: &str, log: &mut dyn FnMut(&str)) -> Result<Made, Bf1943Error> {
    let want = format!("{name}.dbx");
    let mut copies = Vec::new();
    let mut like: Option<Vec<u8>> = None;
    for rel in BANK_FROM {
        let b = src.bfbc2.join(rel);
        if let Some(n) = super::entry_name(&b, &want)? {
            let d = read_entry(&b, &n)?;
            copies.push(xml(&d, &n)?);
            if like.is_none() {
                like = Some(d);
            }
        }
    }
    let like = like.ok_or_else(|| pipe(format!("{want}: in none of BFBC2's banks")))?;
    let bf = xml(&bf1943_bank(src, name)?, &want)?;
    let jp = if name == "sound/vo/vo_en" {
        Some(xml(&bf1943_bank(src, "sound/vo/vo_common")?, "sound/vo/vo_common.dbx")?)
    } else {
        None
    };
    let (merged, n) = merge(&copies, &bf, jp.as_deref()).map_err(|e| pipe(format!("{want}: {e}")))?;
    let (bin, r) = dbxedit::reimport(&merged, &like).map_err(|e| pipe(format!("{want}: import: {e}")))?;
    if !r.guesses.is_empty() {
        return Err(pipe(format!("{want}: import guessed types {:?}", r.guesses)));
    }
    log(&format!(
        "  {name}: BFBC2's {} lines + BF1943's {}; tree entries {} + BF1943's {}{}",
        n[0],
        n[1],
        n[2],
        n[3],
        if n[4] > 0 {
            format!("; {} Japanese-side lines left to VO_Common", n[4])
        } else {
            String::new()
        }
    ));
    Ok(Made::new("vo", want, bin))
}

/// The wave entries of a level's `vo/en` bundle in [`VO_DIRS`] (`_wave.res`), as the bundle spells them.
fn wave_names(bundle: &Path) -> Result<Vec<String>, Bf1943Error> {
    let h = fbrb::entries_path(bundle).map_err(|e| pipe(format!("{}: {e}", bundle.display())))?;
    let mut out: Vec<String> = h
        .entries
        .iter()
        .filter(|e| !e.is_deleted())
        .map(|e| e.name.clone())
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            l.ends_with("_wave.res") && VO_DIRS.iter().any(|d| l.starts_with(d))
        })
        .collect();
    out.sort_by_key(|n| n.to_ascii_lowercase());
    out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(out)
}

/// Every level's VO waves converted (one entry per name: the levels' copies are the same Xbox bytes; a name whose
/// bytes differ between levels is an error, as the rebuild took the first).
///
/// # Errors
/// A bundle missing, a wave that does not convert, a name with differing Xbox bytes across levels.
pub fn waves(src: &MadeSources, rep: &mut MadeReport, log: &mut dyn FnMut(&str)) -> Result<(), Bf1943Error> {
    let sns: PathBuf = src.xbla.join("streaming_sounds-00.fbrb");
    let sh = fbrb::entries_path(&sns).map_err(|e| pipe(format!("{}: {e}", sns.display())))?;
    let sns_names: std::collections::HashMap<String, String> = sh
        .entries
        .iter()
        .filter(|e| !e.is_deleted())
        .map(|e| (e.name.to_ascii_lowercase(), e.name.clone()))
        .collect();
    let mut done: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    let mut n = 0usize;
    let mut bytes = 0usize;
    for lv in LEVELS {
        let b = src.xbla.join("levels").join(lv).join("vo").join("en-00.fbrb");
        let names = wave_names(&b)?;
        for chunk in names.chunks(32) {
            let keys: Vec<&str> = chunk.iter().map(String::as_str).collect();
            let raws = read_entries(&b, &keys)?;
            for (name, raw) in chunk.iter().zip(raws) {
                let key = name.to_ascii_lowercase();
                if let Some(prev) = done.get(&key) {
                    if *prev != raw {
                        return Err(pipe(format!("{lv}: {name}: other Xbox bytes than an earlier level's")));
                    }
                    continue;
                }
                let stem = key.strip_suffix("_wave.res").unwrap_or(&key);
                let mut seg_names: Vec<(usize, String)> = Vec::new();
                for i in 0..3 {
                    if let Some(s) = sns_names.get(&format!("{stem}_wavedatasns_{i}.res")) {
                        seg_names.push((i, s.clone()));
                    }
                }
                let mut segs: [Option<Vec<u8>>; 3] = [None, None, None];
                if !seg_names.is_empty() {
                    let ks: Vec<&str> = seg_names.iter().map(|(_, s)| s.as_str()).collect();
                    for ((i, _), d) in seg_names.iter().zip(read_entries(&sns, &ks)?) {
                        if let Some(slot) = segs.get_mut(*i) {
                            *slot = Some(d);
                        }
                    }
                }
                let refs = [segs[0].as_deref(), segs[1].as_deref(), segs[2].as_deref()];
                let pc = x360_frostbite::wavport::convert(&raw, "bf1943", &refs, 0)
                    .ok_or_else(|| pipe(format!("{name}: does not convert")))?;
                n += 1;
                bytes += pc.len();
                rep.made.push(Made::new("vo", name.clone(), pc));
                done.insert(key, raw);
            }
        }
    }
    log(&format!("  vo waves: {n} converted (EA-XMA -> EA-XAS), {bytes} bytes"));
    Ok(())
}

/// Makes the P2 voice-over entries: the waves and both line banks.
///
/// # Errors
/// As [`waves`] and [`bank`].
pub fn produce(src: &MadeSources, rep: &mut MadeReport, log: &mut dyn FnMut(&str)) -> Result<(), Bf1943Error> {
    // the stock bundles must be there before the long wave conversion
    for rel in BANK_FROM {
        let p = src.bfbc2.join(rel);
        if !p.is_file() {
            return Err(Bf1943Error::MissingBundle(p));
        }
    }
    for b in BANKS {
        let m = bank(src, b, log)?;
        rep.made.push(m);
    }
    waves(src, rep, log)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank_xml(lines: &[(&str, bool)], entries: &[(&str, &str)]) -> String {
        use std::fmt::Write as _;
        let mut s = String::from("<?xml version=\"1.0\"?>\n<partition guid=\"P\" primaryInstance=\"A\">\n");
        s.push_str("\t<instance guid=\"A\" type=\"Audio.VoiceOverTree\">\n\t\t<array name=\"VoiceOverEntries\">\n");
        for (h, folder) in entries {
            let _ = write!(
                s,
                "\t\t\t<complex>\n\t\t\t\t<field name=\"HashedName\">{h}</field>\n\t\t\t\t<field name=\"Folder\">{folder}</field>\n\t\t\t</complex>\n"
            );
        }
        s.push_str("\t\t</array>\n\t</instance>\n");
        for (g, prio) in lines {
            let _ = write!(
                s,
                "\t<instance guid=\"{g}\" type=\"Audio.DialogLineNode\">\n\t\t<field name=\"Name\">{g}</field>\n"
            );
            if *prio {
                s.push_str("\t\t<field name=\"Priority\">3</field>\n");
            }
            s.push_str("\t</instance>\n");
        }
        s.push_str("</partition>\n");
        s
    }

    #[test]
    fn merge_unions_copies_and_adds_bf1943() {
        let base = bank_xml(&[("L1", true)], &[("1", "a")]);
        let other = bank_xml(&[("L1", true), ("L2", true)], &[("1", "a"), ("2", "b")]);
        let bf = bank_xml(
            &[("L1", false), ("L3", false)],
            &[("2", "x"), ("3", "Beach_MP_US"), ("4", "Beach_MP_Jap")],
        );
        let jp = bank_xml(&[], &[("4", "Beach_MP_Jap")]);
        let (out, n) = merge(&[base, other], &bf, Some(&jp)).unwrap_or_default();
        assert_eq!(n, [2, 1, 2, 1, 1]);
        // the entries after the base's own, in order: the other copy's, then BF1943's
        let a = out.find(">1<").unwrap_or(usize::MAX);
        let b = out.find(">2<").unwrap_or(usize::MAX);
        let c = out.find(">3<").unwrap_or(usize::MAX);
        assert!(a < b && b < c, "{out}");
        assert!(!out.contains(">4<") && !out.contains(">x<"));
        // L2 (another copy's line) and L3 (BF1943's, with DICE's defaults) appended before the partition's end
        assert!(out.contains("guid=\"L2\"") && out.contains("guid=\"L3\""));
        let l3 = out.find("guid=\"L3\"").unwrap_or(0);
        assert!(
            out.get(l3..)
                .is_some_and(|t| t.contains("<field name=\"Priority\">0</field>")
                    && t.contains("<field name=\"BlockAllSoundsWithLowerPriority\">false</field>"))
        );
        assert_eq!(out.matches("guid=\"L1\"").count(), 1);
        assert!(out.trim_end().ends_with("</partition>"));
    }

    #[test]
    fn merge_needs_a_base() {
        assert!(merge(&[], "", None).is_err());
    }
}
