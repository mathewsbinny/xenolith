//! BF1943's game tips as BFBC2 `GameTipAsset`s (`ww2_gametips.py`).
//!
//! BF1943 has one tip asset per map (three tips each, a text key only: `<MAP>_GAMETIP_0n`). BFBC2 shows a tip on the
//! loading screen (one per level load, 0x7774A0) and on the death screen (header and text, 0x751BA0), from
//! `Menu/GameTips/GameTips` or, in mode 1, `nam_GameTips`. Each asset here is Vietnam's `nam_GameTips` (the stock
//! `nam_common` loader's copy) with BF1943's keys and a header key per map (BF1943's tips have none; BFBC2 draws
//! one), a fresh partition and instance GUID (uuid5 of the asset name, scope `pacific-gametips`) and its own `Name`;
//! `pacific_GameTips` holds every map's tips (the DLL's choice while the level is not known yet). The XML is edited
//! as the rebuild edited `dbx.to_xml`'s text and imported as DbxEdit's `import --like <template>` does
//! ([`x360_frostbite::dbxedit::reimport`]). bfo installs them in `ww2_common`'s loader and ingame bundles.

use std::fmt::Write as _;

use x360_frostbite::{dbx, dbxedit};

use super::{Made, MadeReport, MadeSources, pipe, read_entry, stock, uuid5_url};
use crate::Bf1943Error;

/// The template: Vietnam's game tips (stock `nam_common`).
pub const TEMPLATE: &str = "Menu/GameTips/nam_GameTips.dbx";
/// The stock bundle holding [`TEMPLATE`].
pub const TEMPLATE_BUNDLE: &str = "levels/nam_common/loader-00.fbrb";
/// Every map's tips: a Pacific start whose level is not known yet.
pub const ALL: &str = "Menu/GameTips/pacific_GameTips";
/// Asset name, header key, BF1943's tip keys; the DLL's map (`gamemode_rules.h` `PacificGameTips`) must match.
pub const MAPS: [(&str, &str, [&str; 3]); 4] = [
    (
        "Menu/GameTips/Wake_gameTips",
        "WAKE_GAMETIP_HEADER",
        ["WAKE_GAMETIP_01", "WAKE_GAMETIP_02", "WAKE_GAMETIP_03"],
    ),
    (
        "Menu/GameTips/Guadal_gameTips",
        "GUADAL_GAMETIP_HEADER",
        ["GUADAL_GAMETIP_01", "GUADAL_GAMETIP_02", "GUADAL_GAMETIP_03"],
    ),
    (
        "Menu/GameTips/Iwo_gameTips",
        "IWO_GAMETIP_HEADER",
        ["IWO_GAMETIP_01", "IWO_GAMETIP_02", "IWO_GAMETIP_03"],
    ),
    (
        "Menu/GameTips/Coral_gameTips",
        "CORAL_GAMETIP_HEADER",
        ["CORAL_GAMETIP_01", "CORAL_GAMETIP_02", "CORAL_GAMETIP_03"],
    ),
];

/// `{asset: [(text key, header key)]}` in the rebuild's order: the four maps, then [`ALL`] (every installed map's;
/// Coral Sea installs, so its Air Superiority tips are in).
#[must_use]
pub fn assets() -> Vec<(String, Vec<(String, String)>)> {
    let mut out: Vec<(String, Vec<(String, String)>)> = MAPS
        .iter()
        .map(|(n, h, tips)| {
            (
                (*n).to_owned(),
                tips.iter().map(|t| ((*t).to_owned(), (*h).to_owned())).collect(),
            )
        })
        .collect();
    let all = out.iter().flat_map(|(_, t)| t.iter().cloned()).collect();
    out.push((ALL.to_owned(), all));
    out
}

fn first_attr<'a>(x: &'a str, pat: &str) -> Option<&'a str> {
    let s = x.find(pat)? + pat.len();
    let e = x.get(s..)?.find('"')?;
    x.get(s..s + e)
}

/// The template's XML as the asset `name` with `tips`, its GUIDs fresh (`xml_for`).
///
/// # Errors
/// A template without a partition GUID, a primary instance, exactly one instance, a `Name` or a `Tips` array.
pub fn xml_for(template: &str, name: &str, tips: &[(String, String)]) -> Result<String, String> {
    let pg = uuid5_url(&format!("opfor-pacific-gametips/{name}"));
    let ig = uuid5_url(&format!("opfor-pacific-gametips/{name}/asset"));
    let old_p = first_attr(template, "<partition guid=\"").ok_or("no partition guid")?;
    let old_i = first_attr(template, "primaryInstance=\"").ok_or("no primary instance")?;
    if template.matches("<instance ").count() != 1 {
        return Err("expected one instance".into());
    }
    let mut x = template.replace(old_p, &pg).replace(old_i, &ig);
    // the first Name field's text
    let open = "<field name=\"Name\">";
    let s = x.find(open).ok_or("no Name")? + open.len();
    let e = s + x.get(s..).and_then(|r| r.find('<')).ok_or("no Name end")?;
    x.replace_range(s..e, name);
    // the Tips array, from the line break before it to its closing tag at the same indent
    let tag = "<array name=\"Tips\">";
    let at = x.find(tag).ok_or("no Tips array")?;
    let line = x.get(..at).and_then(|h| h.rfind('\n')).ok_or("no Tips line")?;
    let ind = x.get(line + 1..at).unwrap_or("");
    if ind.is_empty() || !ind.chars().all(|c| c == '\t') {
        return Err("Tips array not tab-indented".into());
    }
    let close = format!("\n{ind}</array>");
    let end = at + x.get(at..).and_then(|r| r.find(&close)).ok_or("no Tips end")? + close.len();
    let mut body = String::new();
    for (t, h) in tips {
        let _ = write!(
            body,
            "\n{ind}\t<complex>\n{ind}\t\t<field name=\"Text\">{t}</field>\n{ind}\t\t<field name=\"Header\">{h}</field>\n{ind}\t</complex>"
        );
    }
    x.replace_range(line..end, &format!("\n{ind}{tag}{body}\n{ind}</array>"));
    Ok(x)
}

/// Makes the five assets.
///
/// # Errors
/// The template missing or changed; an import that guesses a type or reads back otherwise.
pub fn produce(src: &MadeSources, rep: &mut MadeReport, log: &mut dyn FnMut(&str)) -> Result<(), Bf1943Error> {
    let data = read_entry(&stock(src, TEMPLATE_BUNDLE), TEMPLATE)?;
    let template = dbx::to_xml(&data).map_err(|e| pipe(format!("{TEMPLATE}: {e}")))?;
    for (name, tips) in assets() {
        let x = xml_for(&template, &name, &tips).map_err(|e| pipe(format!("{TEMPLATE}: {e}")))?;
        let (bin, r) = dbxedit::reimport(&x, &data).map_err(|e| pipe(format!("{name}: {e}")))?;
        if !r.guesses.is_empty() {
            return Err(pipe(format!("{name}: types guessed: {:?}", r.guesses)));
        }
        let back = dbx::to_xml(&bin).map_err(|e| pipe(format!("{name}: {e}")))?;
        let n_tips = back.matches("<field name=\"Header\">").count();
        if n_tips != tips.len() || !back.contains(&format!("<field name=\"Name\">{name}</field>")) {
            return Err(pipe(format!("{name}: read back otherwise ({n_tips} tips)")));
        }
        log(&format!("  gametips {name}: {} tips", tips.len()));
        rep.made.push(Made::new("gametips", format!("{name}.dbx"), bin));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "<?xml version=\"1.0\"?>\n<partition guid=\"P-1\" primaryInstance=\"I-1\" exportMode=\"All\">\n\t<instance guid=\"I-1\" type=\"GameSharedResources.GameTipAsset\" id=\"nam_GameTips\">\n\t\t<field name=\"Name\">Menu/GameTips/nam_GameTips</field>\n\t\t<array name=\"Tips\">\n\t\t\t<complex>\n\t\t\t\t<field name=\"Text\">A</field>\n\t\t\t\t<field name=\"Header\">B</field>\n\t\t\t</complex>\n\t\t</array>\n\t</instance>\n</partition>\n";

    #[test]
    fn xml_for_swaps_guids_name_and_tips() {
        let tips = vec![("K1".to_owned(), "H".to_owned()), ("K2".to_owned(), "H".to_owned())];
        let x = xml_for(T, "Menu/GameTips/X", &tips).unwrap_or_default();
        let pg = uuid5_url("opfor-pacific-gametips/Menu/GameTips/X");
        assert!(x.contains(&format!("<partition guid=\"{pg}\"")));
        assert!(!x.contains("I-1") && !x.contains("P-1"));
        assert!(x.contains("<field name=\"Name\">Menu/GameTips/X</field>"));
        assert_eq!(x.matches("<complex>").count(), 2);
        assert!(x.contains("\t\t\t\t<field name=\"Text\">K2</field>\n\t\t\t\t<field name=\"Header\">H</field>"));
        assert!(x.ends_with("\t\t</array>\n\t</instance>\n</partition>\n"));
    }

    #[test]
    fn all_holds_every_map() {
        let a = assets();
        assert_eq!(a.len(), 5);
        assert_eq!(a.last().map(|(_, t)| t.len()), Some(12));
    }
}
