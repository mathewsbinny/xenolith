//! Headless CLI subcommands for scripted batch porting via `xenolith.exe`.
//!
//! When `xenolith.exe` is launched with no arguments, the desktop GUI starts.
//! Passing a subcommand runs headlessly and exits with code `0` on success or `1` on error.
#![deny(unsafe_code)]

use std::fs;
use std::io::Write as _;
use std::path::Path;

use crate::pipeline::{EngineProfile, inspect_file};
use crate::stages;

const USAGE: &str = "\
Xenolith — Console -> PC Porting Toolkit

Usage:
  xenolith                                     Launch desktop GUI
  xenolith inspect <file>                      Inspect asset/container metadata
  xenolith port-fbrb --game <bfbc1|bf1943|bfbc2> [--platform <x360|ps3>] [--streaming-sounds <sns.fbrb>] [--havok-exe <BFBC2Game.exe>] [--havok-template <tpl.res>] <in> <out>
                                               Port Frostbite FbRB bundle -> PC (--bfbc1 alias for --game bfbc1)
  xenolith unpack-fbrb <in> <out_dir>          Unpack Frostbite FbRB bundle
  xenolith repack-sns <in> <out>               Repack SPS v1 .sns audio bank -> PC EA-XAS
  xenolith port-streaming-sounds --waves <lvl.fbrb> <in_sns.fbrb> <out_sns.fbrb>
                                               Port console streaming_sounds-00.fbrb -> PC EA-XAS SPS v1
  xenolith repack-shaderdb <in> <out>          Strip debug & recompute DXBC checksums
  xenolith dbx-to-xml <in> <out>               Export binary DBX partition -> XML
  xenolith xml-to-dbx <in> <out>               Compile XML partition -> binary DBX
  xenolith inspect-apt <in.res>                List FSCommand, extern.*, and console prompt symbols
  xenolith make-sector-offsets <lvl> <layer> <x> <z> <out.dbx>
                                               Build FB 1.5 PathdataSectorOffsets binary DBX
  xenolith register-level <startup.fbrb> <level> [donor]
                                               Clone donor LevelDescription + register in LevelListQuery
  xenolith export-atlas-sprite <fbrb> <prefix> <id> <out.png>
                                               Crop a UI.UITextureAtlasInfo sprite to RGBA PNG
  xenolith port-onslaught-stages --xbox <454108A800000003> --pc <bfbc2_dir> --scratch <dir> --out <module_dir>
        [--linux <linux levels dir>] [--level <ons_mp_00N>]... [--culltree <exe> [--aptcheck <exe>]] [--to <stage>]
        [--report <file.json>]               The restored 14-stage console Onslaught port (ONS-RESTORE-1)
  xenolith ons-recipe derive --reference <module> --bfbc2 <dir> --set <xbox set> --xbox <package|folder>...
        --scratch <dir> --out <recipes dir> [--level <ons_mp_00N>]... [--reference-name <name>] [--alternate <pkg>]...
                                               Derive the Onslaught recipes, assemble each and compare (ONS-PORT-01e)
  xenolith onslaught-module-diff <reference_module> <module> <out.json> [skip...]
                                               Per-file SHA-256 and per-entry diff of two Onslaught modules
  xenolith onslaught-bfo-enrich <module_levels_dir> <bfbc2_dir>
                                               battlefield-opfor's loader / ingame step, replayed on a module

Shader inspection:
  xenolith shaderdb-stats <bundle|db> [dx]     Entries, programs, compilers and checks of PC shader databases
  xenolith shader-coverage [--stock list] [--meshes-of shared.fbrb] <bundle...>
  xenolith mesh-names <bundle...>              Mesh-set names (the stock list for shader-coverage)
  xenolith shader-constants <bundle> <0|9|10|11> <part>
  xenolith shader-inventory <bundle...>        Every routed PC entry not fully translated (API, status, entry, mesh)
  xenolith xbox-entries <bundle...>            Entry names of a bundle's Xbox 360 shader databases

Game-scoped subcommands (legacy flat aliases still supported):
  xenolith bfbc1 level-shaders <xbox.fbrb> <pc.fbrb> <bfbc2_dir> <cache_dir> <out.fbrb>
  xenolith bfbc1 gunrack-shaders <xbox_mainmenu> <pc_mainmenu> <bfbc2_dir> <cache_dir> <out.fbrb>
  xenolith bfbc1 upgrade-dbx <in> <out>        Upgrade BFBC1 binary DBX -> Frostbite 1.5
  xenolith bfbc1 upgrade-hpd <in.hpd> <out.hpd> Upgrade BFBC1 Kynogon HPD v1 navmesh -> FB 1.5 v2
  xenolith bfbc1 unwrap-bink <in.res> <out.bik> Strip RES\\x02 wrapper from BFBC1 movie -> .bik
  xenolith bfbc1 dedup-fbrb <lvl> <common> <out> Remove shared common entries from BFBC1 level FbRB
                                               [--level <name>] [--no-variants]: a kept partition under a common
                                               name that common imports miss on becomes <name>_sp06 (DICE)
  xenolith shadow-check <lvl> <common>         Level partitions hiding common ones, and the references left null
  xenolith bf1943 level-shaders <xbox.fbrb> <pc.fbrb> <out.fbrb> [shared.fbrb ...] [--weapons] [--stock list]
  xenolith bf1943 export-menu <stfs|folder> <out_dir>
                                               Export BF1943 menu PNGs, fonts, SFX, and Hub logo from the STFS
                                               package or the folder it was extracted into (holding dist/xenon/)
  xenolith bf1943-made --bfbc2 <dir> --xbla <dist/xenon> --ported <dist/xenon> --store <dir> [--no-vietnam-donor] [--producers p1,p2,p3,p4,p4-weapons,p4-soldiers,p4-levels] [--ww2-assets <bfo assets/ww2>] [--families ...] [--ww2 <dir>] [--levels ...] [--catalogue <file>] [--work <dir>] [--list <tsv>]
                                               Make the WW2-rebuild entries of bfo's BF1943 recipes (P1) into a made store
";

fn outln(msg: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{msg}");
}

fn errln(msg: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "error: {msg}");
}

#[cfg(feature = "frostbite")]
struct LevelRewrite<'a> {
    old_guid: &'a str,
    new_guid: &'a str,
    old_desc: &'a str,
    new_desc: &'a str,
    old_lvl: &'a str,
    new_lvl: &'a str,
    old_id: &'a str,
    new_id: &'a str,
}

#[cfg(feature = "frostbite")]
fn rewrite_level_desc_elem(f: &mut x360_frostbite::dbx::edit::EditDbx, n: u32, rw: &LevelRewrite<'_>) {
    let attrs: Vec<(Vec<u8>, String)> = f
        .attributes(n)
        .map(|(k, v)| (k.to_vec(), String::from_utf8_lossy(v).into_owned()))
        .collect();
    for (k, v) in attrs {
        let new = if !rw.old_guid.is_empty() && v.eq_ignore_ascii_case(rw.old_guid) {
            Some(rw.new_guid)
        } else if v.eq_ignore_ascii_case(rw.old_id) {
            Some(rw.new_id)
        } else {
            None
        };
        if let Some(new) = new {
            let _ = f.set_attr(n, &k, new.as_bytes());
        }
    }
    if let Some(text) = f.text(n).map(|t| String::from_utf8_lossy(t).into_owned())
        && !text.is_empty()
    {
        let new = if text.eq_ignore_ascii_case(rw.old_desc) {
            Some(rw.new_desc.to_owned())
        } else if text.eq_ignore_ascii_case(rw.old_lvl) {
            Some(rw.new_lvl.to_owned())
        } else if text.contains(rw.old_desc) {
            Some(text.replace(rw.old_desc, rw.new_desc))
        } else if text.contains(rw.old_lvl) {
            Some(text.replace(rw.old_lvl, rw.new_lvl))
        } else {
            None
        };
        if let Some(new) = new {
            let _ = f.set_text(n, new.as_bytes());
        }
    }
    for c in f.children(n).map_or_else(Vec::new, <[u32]>::to_vec) {
        rewrite_level_desc_elem(f, c, rw);
    }
}

#[cfg(feature = "frostbite")]
fn add_to_first_array(f: &mut x360_frostbite::dbx::edit::EditDbx, n: u32, items: &[String]) -> bool {
    if f.tag(n) == b"array" {
        for want in items {
            let exists = f.children(n).unwrap_or_default().iter().any(|&c| {
                f.tag(c) == b"item"
                    && f.text(c)
                        .is_some_and(|t| String::from_utf8_lossy(t).eq_ignore_ascii_case(want))
            });
            if !exists {
                let item = f.new_node(b"item", x360_frostbite::dbx::TEXT, &[], want.as_bytes(), Vec::new());
                if let Ok(list) = f.children_mut(n) {
                    list.push(item);
                }
            }
        }
        return true;
    }
    for c in f.children(n).map_or_else(Vec::new, <[u32]>::to_vec) {
        if add_to_first_array(f, c, items) {
            return true;
        }
    }
    false
}

/// Runs headless CLI mode for `args` (excluding `argv[0]`). Returns process exit code.
#[must_use]
/// The level a level bundle belongs to, by its `levels/<level>_description.dbx` entry (one per level bundle).
#[cfg(feature = "frostbite")]
fn level_of_bundle(b: &x360_frostbite::fbrb::Bundle) -> Option<String> {
    let mut found = b.entries.iter().filter_map(|e| {
        let lower = e.name.replace('\\', "/").to_ascii_lowercase();
        let lv = lower.strip_prefix("levels/")?.strip_suffix("_description.dbx")?;
        (!lv.contains('/')).then(|| lv.to_owned())
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The build's git revision (empty outside a git checkout) and whether its work tree was clean (`build.rs`).
const GIT_REV: &str = env!("XENOLITH_GIT_REV");
const GIT_CLEAN: bool = matches!(env!("XENOLITH_GIT_CLEAN").as_bytes(), b"1");

/// `xenolith contract`'s JSON (`xenolith-cli-contract/1`; `stage_versions` / `stage_schema` / `build` since ISK-1a,
/// `check_versions` / `stage_no_early_cutoff` since ISK-1b).
/// `build.exe_sha256` is the running executable's SHA-256, or null when it cannot be read.
fn contract() -> serde_json::Value {
    let stage_versions: serde_json::Map<String, serde_json::Value> =
        stages::built_in().map(|(id, v)| (id.to_owned(), v.into())).collect();
    let check_versions: serde_json::Map<String, serde_json::Value> = stages::checks_built_in()
        .map(|(id, v)| (id.to_owned(), v.into()))
        .collect();
    let no_early_cutoff: Vec<&str> = stages::no_early_cutoff().collect();
    let exe_sha256 = std::env::current_exe()
        .ok()
        .and_then(|p| xenolith_ledger::sha256::file(&p.to_string_lossy()).ok());
    serde_json::json!({
        "schema": "xenolith-cli-contract/1",
        "contract_version": 1,
        "package_version": env!("CARGO_PKG_VERSION"),
        "features": {
            "frostbite": cfg!(feature = "frostbite"),
            "xma": cfg!(feature = "xma"),
        },
        "bfbc1_upgraders": [
            "dbx-schema",
            "sound-template-wires",
            "havok-5.5-to-6.5",
            "hpd-inplace-to-runtime",
            "terrain-heightfield",
            "dedup-fbrb",
        ],
        "commands": [
            "contract",
            "port-fbrb",
            "port-streaming-sounds",
            "port-bf1943-soldier-sounds",
            "port-onslaught",
            "port-onslaught-stages",
            "ons-recipe",
            "ons-world",
            "onslaught-module-diff",
            "onslaught-bfo-enrich",
            "port-bf1943",
            "upgrade-bfbc1-sound-templates",
            "bfbc1-level-shaders",
            "bf1943-level-shaders",
            "onslaught-level-shaders",
            "gunrack-shaders",
            "export-bf1943-menu",
            "upgrade-hpd",
            "make-sector-offsets",
            "dedup-fbrb",
        ],
        "stage_schema": stages::STAGE_SCHEMA,
        "stage_versions": stage_versions,
        "check_versions": check_versions,
        "stage_no_early_cutoff": no_early_cutoff,
        "build": {
            "git_rev": (!GIT_REV.is_empty()).then_some(GIT_REV),
            "clean": GIT_CLEAN,
            "exe_sha256": exe_sha256,
        },
    })
}

pub fn run(args: &[String]) -> i32 {
    match dispatch(args) {
        Ok(()) => 0,
        Err(msg) => {
            errln(&msg);
            1
        }
    }
}

fn dispatch(args: &[String]) -> Result<(), String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        outln(USAGE);
        return Ok(());
    };
    match cmd {
        "-h" | "--help" | "help" => {
            outln(USAGE);
            Ok(())
        }
        "inspect" => {
            let input = args.get(1).ok_or_else(|| "usage: xenolith inspect <file>".to_owned())?;
            #[cfg(feature = "frostbite")]
            let profile = EngineProfile::Frostbite;
            #[cfg(not(feature = "frostbite"))]
            let profile = EngineProfile::GenericX360;
            let info = inspect_file(Path::new(input), profile)?;
            outln(&format!("Detected: {}", info.detected));
            for (k, v) in &info.fields {
                outln(&format!("  {k}: {v}"));
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "bfbc1" => {
            let sub = args.get(1).map(String::as_str).ok_or_else(|| {
                "usage: xenolith bfbc1 <level-shaders|gunrack-shaders|upgrade-dbx|upgrade-hpd|unwrap-bink|dedup-fbrb> ...".to_owned()
            })?;
            let mapped = match sub {
                "level-shaders" => "bfbc1-level-shaders",
                "gunrack-shaders" => "gunrack-shaders",
                "upgrade-dbx" => "upgrade-dbx",
                "upgrade-hpd" => "upgrade-hpd",
                "unwrap-bink" => "unwrap-bink",
                "dedup-fbrb" => "dedup-fbrb",
                other => return Err(format!("unknown bfbc1 subcommand `{other}`")),
            };
            let mut forwarded = Vec::with_capacity(args.len().saturating_sub(1));
            forwarded.push(mapped.to_owned());
            forwarded.extend(args.iter().skip(2).cloned());
            dispatch(&forwarded)
        }
        #[cfg(feature = "frostbite")]
        "bf1943" => {
            let sub = args.get(1).map(String::as_str).ok_or_else(|| {
                "usage: xenolith bf1943 <level-shaders|export-menu|fire-inputs|loading-screen> ...".to_owned()
            })?;
            let mapped = match sub {
                "level-shaders" => "bf1943-level-shaders",
                "export-menu" => "export-bf1943-menu",
                "fire-inputs" => "bf1943-fire-inputs",
                "loading-screen" => "bf1943-loading-screen",
                other => return Err(format!("unknown bf1943 subcommand `{other}`")),
            };
            let mut forwarded = Vec::with_capacity(args.len().saturating_sub(1));
            forwarded.push(mapped.to_owned());
            forwarded.extend(args.iter().skip(2).cloned());
            dispatch(&forwarded)
        }
        #[cfg(feature = "frostbite")]
        "port-fbrb" => {
            use x360_frostbite::bundle_port::{GameProfile, PortOptions, SourcePlatform};
            let mut game = GameProfile::Bf1943;
            let mut platform = SourcePlatform::Xbox360;
            let mut streaming_path: Option<String> = None;
            let mut havok_exe_path: Option<String> = None;
            let mut havok_tpl_path: Option<String> = None;
            let mut positional = Vec::new();
            let mut i = 1usize;
            while let Some(arg) = args.get(i) {
                if arg == "--bfbc1" {
                    game = GameProfile::Bfbc1;
                    i += 1;
                } else if arg == "--game" {
                    let val = args
                        .get(i + 1)
                        .ok_or_else(|| "missing value after --game (expected bfbc1|bf1943|bfbc2)".to_owned())?;
                    game = GameProfile::parse(val)
                        .ok_or_else(|| format!("unknown --game `{val}` (expected bfbc1|bf1943|bfbc2)"))?;
                    i += 2;
                } else if arg == "--platform" {
                    let val = args
                        .get(i + 1)
                        .ok_or_else(|| "missing value after --platform (expected x360|ps3)".to_owned())?;
                    platform = SourcePlatform::parse(val)
                        .ok_or_else(|| format!("unknown --platform `{val}` (expected x360|ps3)"))?;
                    i += 2;
                } else if arg == "--streaming-sounds" {
                    let val = args
                        .get(i + 1)
                        .ok_or_else(|| "missing path after --streaming-sounds".to_owned())?;
                    streaming_path = Some(val.clone());
                    i += 2;
                } else if arg == "--havok-exe" {
                    let val = args
                        .get(i + 1)
                        .ok_or_else(|| "missing path after --havok-exe".to_owned())?;
                    havok_exe_path = Some(val.clone());
                    i += 2;
                } else if arg == "--havok-template" {
                    let val = args
                        .get(i + 1)
                        .ok_or_else(|| "missing path after --havok-template".to_owned())?;
                    havok_tpl_path = Some(val.clone());
                    i += 2;
                } else {
                    positional.push(arg.as_str());
                    i += 1;
                }
            }
            if platform != SourcePlatform::Xbox360 {
                return Err(format!(
                    "port-fbrb: platform `{}` is not yet supported (only `x360` is implemented)",
                    platform.as_str()
                ));
            }
            let (Some(&inp), Some(&outp)) = (positional.first(), positional.get(1)) else {
                return Err(
                    "usage: xenolith port-fbrb --game <bfbc1|bf1943|bfbc2> [--platform <x360|ps3>] [--streaming-sounds <sns.fbrb>] [--havok-exe <exe>] [--havok-template <tpl>] <in.fbrb> <out.fbrb>".into(),
                );
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let streaming_arc = if let Some(sp) = &streaming_path {
                let sraw = fs::read(sp).map_err(|e| format!("read {sp}: {e}"))?;
                Some(x360_frostbite::fbrb::Bundle::parse(&sraw).map_err(|e| e.to_string())?)
            } else {
                None
            };
            let havok_exe = if let Some(ep) = &havok_exe_path {
                let eraw = fs::read(ep).map_err(|e| format!("read {ep}: {e}"))?;
                Some(x360_frostbite::havok_port::load_havok_port_data(&eraw).map_err(|e| e.to_string())?)
            } else {
                None
            };
            let havok_tpl = if let Some(tp) = &havok_tpl_path {
                Some(fs::read(tp).map_err(|e| format!("read {tp}: {e}"))?)
            } else {
                None
            };
            let havok_ctx = havok_exe
                .as_ref()
                .zip(havok_tpl.as_deref())
                .map(|(exe_data, tpl)| exe_data.as_context(tpl));
            let mut opts = PortOptions::for_game(game, platform);
            opts.havok_classes = havok_exe.as_ref().map(|h| &h.classes);
            opts.havok_port = havok_ctx.as_ref();
            opts.streaming_sounds = streaming_arc.as_ref();
            let (pc, rep) = x360_frostbite::bundle_port::port_fbrb_bytes(&raw, &opts).map_err(|e| e.to_string())?;
            fs::write(outp, &pc).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Ported {} entries: {} converted, {} passthrough, {} skipped -> {} ({} bytes)",
                rep.total_entries,
                rep.converted,
                rep.passthrough,
                rep.skipped,
                outp,
                pc.len()
            ));
            for name in &rep.dropped {
                outln(&format!("  DROPPED {name}: BFBC2 PC's mp_common copy serves (FIX-01)"));
            }
            if !rep.warnings.is_empty() {
                for (path, reason) in rep.warnings.iter().take(25) {
                    outln(&format!("  WARN {path}: {reason}"));
                }
                if rep.warnings.len() > 25 {
                    outln(&format!("  ... ({} more warnings)", rep.warnings.len() - 25));
                }
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "unpack-fbrb" => {
            let (Some(inp), Some(out_dir)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith unpack-fbrb <in.fbrb> <out_dir>".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| e.to_string())?;
            let dest = Path::new(out_dir);
            let mut written = 0usize;
            for entry in &arc.entries {
                if entry.data.is_empty() || entry.name.contains("..") {
                    continue;
                }
                let p = dest.join(entry.name.replace('/', std::path::MAIN_SEPARATOR_STR));
                if let Some(parent) = p.parent() {
                    fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
                }
                fs::write(&p, &entry.data).map_err(|e| format!("write {}: {e}", p.display()))?;
                written += 1;
            }
            outln(&format!("Unpacked {written} entries -> {out_dir}"));
            Ok(())
        }
        "contract" => {
            let contract = contract();
            outln(&contract.to_string());
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "upgrade-bfbc1-sound-templates" => {
            let (Some(inp), Some(outp)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith upgrade-bfbc1-sound-templates <in.fbrb> <out.fbrb>".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let mut arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| e.to_string())?;
            let rules = x360_frostbite::bfbc1::DbxSchemaRules::default();
            let mut upgraded = 0usize;
            for e in &mut arc.entries {
                if e.flags == 0 || !e.name.to_ascii_lowercase().ends_with(".dbx") {
                    continue;
                }
                if !e
                    .data
                    .windows(b"Audio.SoundTemplate".len())
                    .any(|w| w == b"Audio.SoundTemplate")
                {
                    continue;
                }
                if let Ok((new_bytes, _rep)) = x360_frostbite::bfbc1::upgrade_dbx_bytes(&e.data, &rules)
                    && new_bytes != e.data
                {
                    e.data = new_bytes;
                    upgraded += 1;
                }
            }
            let out_bytes = arc.to_bytes_zipped(true).map_err(|e| e.to_string())?;
            fs::write(outp, &out_bytes).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Upgraded {upgraded} BFBC1 Audio.SoundTemplate DBX(s) -> {outp}"
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "port-onslaught" => {
            let (Some(xb_dir), Some(stock_dir), Some(pc_dir)) = (args.get(1), args.get(2), args.get(3)) else {
                return Err(
                    "usage: xenolith port-onslaught <xbox_levels_dir> <stock_pc_levels_dir> <pc_onslaught_levels_dir> [--out <dir>] [--level <ons_mp_002>] [--filter <prefix>]".into(),
                );
            };
            let mut out_levels_dir = None;
            let mut only_level = None;
            let mut filters = Vec::new();
            let mut i = 4usize;
            while let Some(a) = args.get(i) {
                match a.as_str() {
                    "--out" => {
                        out_levels_dir = Some(std::path::PathBuf::from(args.get(i + 1).ok_or("--out needs a path")?));
                        i += 2;
                    }
                    "--level" => {
                        only_level = Some(args.get(i + 1).ok_or("--level needs a name")?.clone());
                        i += 2;
                    }
                    "--filter" => {
                        filters.push(args.get(i + 1).ok_or("--filter needs a prefix")?.clone());
                        i += 2;
                    }
                    other => return Err(format!("port-onslaught: unknown flag `{other}`")),
                }
            }
            let inp = xenolith_port_bfbc2_console::OnslaughtShaderInputs {
                xbox_levels_dir: std::path::PathBuf::from(xb_dir),
                stock_pc_levels_dir: std::path::PathBuf::from(stock_dir),
                pc_onslaught_levels_dir: std::path::PathBuf::from(pc_dir),
                out_levels_dir,
                only_level,
                filters,
            };
            let mut log = |m: &str| outln(m);
            let res =
                xenolith_port_bfbc2_console::translate_onslaught_levels(&inp, &mut log).map_err(|e| e.to_string())?;
            outln(&format!(
                "XM6 port-onslaught complete: {} level(s) translated",
                res.len()
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "port-onslaught-stages" => cmd_port_onslaught_stages(args.get(1..).unwrap_or_default()),
        #[cfg(all(feature = "frostbite", feature = "xma"))]
        "ons-recipe" => cmd_ons_recipe(args.get(1..).unwrap_or_default()),
        #[cfg(feature = "frostbite")]
        "ons-world" => cmd_ons_world(args.get(1..).unwrap_or_default()),
        #[cfg(feature = "frostbite")]
        "onslaught-module-diff" => {
            let (Some(a), Some(b), Some(o)) = (args.get(1), args.get(2), args.get(3)) else {
                return Err(
                    "usage: xenolith onslaught-module-diff <reference_module> <module> <out.json> [skip...]".into(),
                );
            };
            let skip: Vec<&str> = args.get(4..).unwrap_or_default().iter().map(String::as_str).collect();
            let d = xenolith_port_bfbc2_console::onslaught::compare::modules(Path::new(a), Path::new(b), &skip);
            let same = d.iter().filter(|f| f.same()).count();
            fs::write(o, xenolith_port_bfbc2_console::onslaught::compare::report_json(&d))
                .map_err(|e| format!("write {o}: {e}"))?;
            outln(&format!("{same} of {} files identical; {o}", d.len()));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "onslaught-bfo-enrich" => {
            let (Some(levels), Some(pc)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith onslaught-bfo-enrich <module_levels_dir> <bfbc2_dir>".into());
            };
            let n = xenolith_port_bfbc2_console::onslaught::compare::bfo_enrich(Path::new(levels), Path::new(pc))
                .map_err(|e| e.to_string())?;
            outln(&format!(
                "{n} level(s) enriched as battlefield-opfor does after the port"
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "port-bf1943" => {
            let (Some(xb_dir), Some(pc_dir)) = (args.get(1), args.get(2)) else {
                return Err(
                    "usage: xenolith port-bf1943 <xbox_levels_dir> <pc_levels_dir> [--out <dir>] [--level <wake_island_s>] [--weapons] [--no-soldier-sounds]".into(),
                );
            };
            let mut out_levels_dir = None;
            let mut only_level = None;
            let mut weapons = false;
            let mut port_soldier_sounds = true;
            let mut i = 3usize;
            while let Some(a) = args.get(i) {
                match a.as_str() {
                    "--out" => {
                        out_levels_dir = Some(std::path::PathBuf::from(args.get(i + 1).ok_or("--out needs a path")?));
                        i += 2;
                    }
                    "--level" => {
                        only_level = Some(args.get(i + 1).ok_or("--level needs a name")?.clone());
                        i += 2;
                    }
                    "--weapons" => {
                        weapons = true;
                        i += 1;
                    }
                    "--no-soldier-sounds" => {
                        port_soldier_sounds = false;
                        i += 1;
                    }
                    other => return Err(format!("port-bf1943: unknown flag `{other}`")),
                }
            }
            let inp = xenolith_port_bf1943::Bf1943PortInputs {
                xbox_levels_dir: std::path::PathBuf::from(xb_dir),
                pc_levels_dir: std::path::PathBuf::from(pc_dir),
                out_levels_dir,
                only_level,
                weapons,
                port_soldier_sounds,
            };
            let mut log = |m: &str| outln(m);
            let sum = xenolith_port_bf1943::run_bf1943_port(&inp, &mut log).map_err(|e| e.to_string())?;
            outln(&format!(
                "XM7 port-bf1943 complete: {} level(s), {} soldier waves converted",
                sum.levels_translated.len(),
                sum.soldier_waves_converted
            ));
            Ok(())
        }
        #[cfg(all(feature = "frostbite", feature = "xma"))]
        "bf1943-made" => {
            const USE: &str = "usage: xenolith bf1943-made --bfbc2 <stock BFBC2 folder> --xbla <extracted dist/xenon> --ported <port-fbrb dist/xenon> --store <made store> [--no-vietnam-donor] [--producers p1,p2,p3,p4,p4-weapons,p4-soldiers,p4-levels] [--ww2-assets <bfo assets/ww2>] [--families fx,weapons,vehicles] [--ww2 <WW2 build folder>] [--levels <lv,...>] [--catalogue <dbx_catalogue.bin>] [--work <dir>] [--list <file.tsv>]";
            let flag = |name: &str| {
                args.iter()
                    .position(|a| a == name)
                    .and_then(|i| args.get(i + 1))
                    .map(std::path::PathBuf::from)
            };
            let (Some(bfbc2), Some(xbla), Some(ported), Some(store)) =
                (flag("--bfbc2"), flag("--xbla"), flag("--ported"), flag("--store"))
            else {
                return Err(USE.into());
            };
            let src = xenolith_port_bf1943::made::MadeSources { bfbc2, xbla, ported };
            let opts = xenolith_port_bf1943::made::MadeOptions {
                vietnam_donor: !args.iter().any(|a| a == "--no-vietnam-donor"),
            };
            let mut log = |m: &str| outln(m);
            // --producers p1,p2,p3 (default: all ported producers)
            let wanted = args
                .iter()
                .position(|a| a == "--producers")
                .and_then(|i| args.get(i + 1))
                .map_or_else(|| "p1,p2,p3".to_owned(), Clone::clone)
                .to_ascii_lowercase();
            let mut rep = xenolith_port_bf1943::made::MadeReport::default();
            for p in wanted.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                let r = match p {
                    "p1" => xenolith_port_bf1943::made::produce_p1(&src, opts, &mut log),
                    "p2" => xenolith_port_bf1943::made::produce_p2(&src, &mut log),
                    "p3" => xenolith_port_bf1943::made::produce_p3(&src, &mut log),
                    // P4, the family drivers: only when asked (they take minutes, and the catalogue)
                    "p4" => {
                        let families: Vec<String> = args
                            .iter()
                            .position(|a| a == "--families")
                            .and_then(|i| args.get(i + 1))
                            .map_or_else(Vec::new, |v| {
                                v.split(',')
                                    .map(|f| f.trim().to_ascii_lowercase())
                                    .filter(|f| !f.is_empty())
                                    .collect()
                            });
                        let work = flag("--work").unwrap_or_else(|| store.with_extension("work"));
                        xenolith_port_bf1943::made::p4::produce_p4(
                            &src,
                            flag("--catalogue").as_deref(),
                            &work,
                            flag("--ww2").as_deref(),
                            &families,
                            &mut log,
                        )
                    }
                    // P4's level builds (emitter atlas, material grid, ports, the other levels' fx / objects): over
                    // the WW2 build folder --ww2 (its roots are read and the producers' own written there)
                    "p4-levels" => {
                        let list = |f: &str| -> Vec<String> {
                            args.iter()
                                .position(|a| a == f)
                                .and_then(|i| args.get(i + 1))
                                .map_or_else(Vec::new, |v| {
                                    v.split(',')
                                        .map(|x| x.trim().to_ascii_lowercase())
                                        .filter(|x| !x.is_empty())
                                        .collect()
                                })
                        };
                        let Some(w) = flag("--ww2") else {
                            return Err("bf1943-made p4-levels: --ww2 <the WW2 build folder> needed".into());
                        };
                        let work = flag("--work").unwrap_or_else(|| store.with_extension("work"));
                        xenolith_port_bf1943::made::p4levels::produce_levels(
                            &src,
                            flag("--catalogue").as_deref(),
                            &w,
                            &work,
                            &list("--families"),
                            &list("--levels"),
                            &mut log,
                        )
                    }
                    // P4's weapon parts (scopes.py, attachments.py, weapons.py, type38.py, melee.py; round BF43-P4L:
                    // winchester1897.py, type100.py, shingunto.py, rg_projectiles.py, duplicates.py,
                    // bf1943_jp_bazooka.py, with grime.py's pass on the custom maps): bfo's assets/ww2 (--ww2-assets)
                    // for the CC-BY models; the bf1943 root from --ww2 when it has one, else made (fx into --work);
                    // duplicates reads --ww2's bf1943_vehicles; each root also written into --ww2 when given (the
                    // level builds read them)
                    "p4-weapons" => {
                        let families: Vec<String> = args
                            .iter()
                            .position(|a| a == "--families")
                            .and_then(|i| args.get(i + 1))
                            .map_or_else(Vec::new, |v| {
                                v.split(',')
                                    .map(|f| f.trim().to_ascii_lowercase())
                                    .filter(|f| !f.is_empty())
                                    .collect()
                            });
                        let Some(assets) = flag("--ww2-assets") else {
                            return Err(
                                "bf1943-made p4-weapons: --ww2-assets <bfo assets/ww2, reassembled> needed".into(),
                            );
                        };
                        let work = flag("--work").unwrap_or_else(|| store.with_extension("work"));
                        xenolith_port_bf1943::made::p4weapons::produce_weapons(
                            &src,
                            flag("--catalogue").as_deref(),
                            &assets,
                            flag("--ww2").as_deref(),
                            &work,
                            &families,
                            &mut log,
                        )
                    }
                    // P4's soldiers (soldiers.py; kits.py with kitbags.py, round BF43-P4K: --families kits reads the
                    // weapons roots, bf1943_fx and soldiers from --ww2): the stock copy and BF1943's package; each root also
                    // written into --ww2 when given
                    "p4-soldiers" => {
                        let families: Vec<String> = args
                            .iter()
                            .position(|a| a == "--families")
                            .and_then(|i| args.get(i + 1))
                            .map_or_else(Vec::new, |v| {
                                v.split(',')
                                    .map(|f| f.trim().to_ascii_lowercase())
                                    .filter(|f| !f.is_empty())
                                    .collect()
                            });
                        xenolith_port_bf1943::made::p4soldiers::produce_soldiers(
                            &src,
                            flag("--catalogue").as_deref(),
                            flag("--ww2").as_deref(),
                            &families,
                            &mut log,
                        )
                    }
                    other => {
                        return Err(format!(
                            "bf1943-made: unknown producer set `{other}` (p1, p2, p3, p4, p4-weapons, p4-soldiers, p4-levels)"
                        ));
                    }
                }
                .map_err(|e| e.to_string())?;
                rep.made.extend(r.made);
                rep.refused.extend(r.refused);
            }
            let n = xenolith_port_bf1943::made::write_store(&rep.made, &store).map_err(|e| e.to_string())?;
            if let Some(list) = flag("--list") {
                use std::fmt::Write as _;
                let mut t = String::from("group\tsha1\tsize\tname\treason\n");
                for m in &rep.made {
                    let _ = writeln!(t, "{}\t{}\t{}\t{}\t", m.group, m.sha1(), m.data.len(), m.name);
                }
                for r in &rep.refused {
                    let _ = writeln!(t, "{}\trefused\t0\t{}\t{}", r.group, r.name, r.reason);
                }
                fs::write(&list, t).map_err(|e| format!("write {}: {e}", list.display()))?;
            }
            for r in &rep.refused {
                outln(&format!("  refused {} {}: {}", r.group, r.name, r.reason));
            }
            outln(&format!(
                "bf1943-made ({wanted}): {} entries made ({n} new in {}), {} refused",
                rep.made.len(),
                store.display(),
                rep.refused.len()
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "port-bf1943-undergrowth" => {
            let (Some(xb_common), Some(xb_level), Some(pc_level), Some(outp)) =
                (args.get(1), args.get(2), args.get(3), args.get(4))
            else {
                return Err(
                    "usage: xenolith port-bf1943-undergrowth <xbox_levels_common.fbrb> <xbox_level.fbrb> <pc_level.fbrb> <out.fbrb>".into(),
                );
            };
            let xc = x360_frostbite::fbrb::Bundle::parse(
                &fs::read(xb_common).map_err(|e| format!("read {xb_common}: {e}"))?,
            )
            .map_err(|e| e.to_string())?;
            let xl =
                x360_frostbite::fbrb::Bundle::parse(&fs::read(xb_level).map_err(|e| format!("read {xb_level}: {e}"))?)
                    .map_err(|e| e.to_string())?;
            let mut pl =
                x360_frostbite::fbrb::Bundle::parse(&fs::read(pc_level).map_err(|e| format!("read {pc_level}: {e}"))?)
                    .map_err(|e| e.to_string())?;
            let rep = x360_frostbite::bundle_port::port_bf1943_undergrowth_meshes(&xc, &xl, &mut pl);
            let out_bytes = pl.to_bytes_zipped(true).map_err(|e| e.to_string())?;
            fs::write(outp, &out_bytes).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "SCR4b BF1943 undergrowth meshes: {} converted, {} skipped -> {outp}",
                rep.converted, rep.skipped
            ));
            Ok(())
        }
        #[cfg(all(feature = "frostbite", feature = "xma"))]
        "port-bf1943-soldier-sounds" => {
            let (Some(xb), Some(pc), Some(outp)) = (args.get(1), args.get(2), args.get(3)) else {
                return Err(
                    "usage: xenolith port-bf1943-soldier-sounds <xbox_levels_common.fbrb> <pc_ww2_common.fbrb> <out.fbrb>".into(),
                );
            };
            let xb_raw = fs::read(xb).map_err(|e| format!("read {xb}: {e}"))?;
            let pc_raw = fs::read(pc).map_err(|e| format!("read {pc}: {e}"))?;
            let xb_arc = x360_frostbite::fbrb::Bundle::parse(&xb_raw).map_err(|e| e.to_string())?;
            let mut pc_arc = x360_frostbite::fbrb::Bundle::parse(&pc_raw).map_err(|e| e.to_string())?;
            let rep = x360_frostbite::wavport::port_bf1943_soldier_sounds(&xb_arc, &mut pc_arc)?;
            let out_bytes = pc_arc.to_bytes_zipped(true).map_err(|e| e.to_string())?;
            fs::write(outp, &out_bytes).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "CV12b BF1943 soldier sounds: {} waves converted ({} failed), {} dbxs copied, vietnam_rewired={}, {} referenced wave(s) ported [{}], {} chain(s) rewired to a replaced wave [{}] -> {outp}",
                rep.waves_converted,
                rep.waves_failed,
                rep.dbxs_copied,
                rep.vietnam_rewired,
                rep.referenced_waves.len(),
                rep.referenced_waves.join(", "),
                rep.rewired_chains.len(),
                rep.rewired_chains.join(", ")
            ));
            Ok(())
        }
        #[cfg(all(feature = "frostbite", feature = "xma"))]
        "port-streaming-sounds" => {
            let mut wave_paths: Vec<String> = Vec::new();
            let mut positional: Vec<&str> = Vec::new();
            let mut i = 1usize;
            while let Some(arg) = args.get(i) {
                if arg == "--waves" {
                    let val = args.get(i + 1).ok_or_else(|| "missing path after --waves".to_owned())?;
                    wave_paths.push(val.clone());
                    i += 2;
                } else {
                    positional.push(arg.as_str());
                    i += 1;
                }
            }
            let (Some(&inp), Some(&outp)) = (positional.first(), positional.get(1)) else {
                return Err(
                    "usage: xenolith port-streaming-sounds --waves <level.fbrb> <in_sns.fbrb> <out_sns.fbrb>".into(),
                );
            };
            let sns_raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let sns_arc = x360_frostbite::fbrb::Bundle::parse(&sns_raw).map_err(|e| e.to_string())?;
            let mut wave_arcs = Vec::with_capacity(wave_paths.len());
            for wp in &wave_paths {
                let wraw = fs::read(wp).map_err(|e| format!("read {wp}: {e}"))?;
                wave_arcs.push(x360_frostbite::fbrb::Bundle::parse(&wraw).map_err(|e| e.to_string())?);
            }
            let wave_refs: Vec<&x360_frostbite::fbrb::Bundle> = wave_arcs.iter().collect();
            let (pc_arc, rep) = x360_frostbite::sns::port_streaming_sounds_archive(&sns_arc, &wave_refs);
            // Store streaming_sounds uncompressed for fast engine seek/streaming
            let pc_bytes = pc_arc.to_bytes_zipped(false).map_err(|e| e.to_string())?;
            fs::write(outp, &pc_bytes).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Ported streaming_sounds: {} total ({} converted -> PC EA-XAS SPS v1, {} passthrough, {} skipped) -> {} ({} bytes)",
                rep.total,
                rep.converted,
                rep.passthrough,
                rep.skipped,
                outp,
                pc_bytes.len()
            ));
            Ok(())
        }
        #[cfg(all(feature = "frostbite", feature = "xma"))]
        "repack-sns" => {
            let (Some(inp), Some(outp)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith repack-sns <in.sns> <out.sns>".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let (pc, rep) = x360_frostbite::sns::repack_sps_bank(&raw).map_err(|e| e.to_string())?;
            fs::write(outp, &pc).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Repacked {} streams ({} converted, {} passthrough) -> {} ({} bytes)",
                rep.entries.len(),
                rep.converted,
                rep.passthrough,
                outp,
                pc.len()
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "shader-coverage" | "mesh-names" | "shader-inventory" | "xbox-entries" => {
            let mut stock = std::collections::HashSet::new();
            let mut stock_hashes = std::collections::HashMap::new();
            let mut emit_hashes = false;
            let mut extra: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
            // RX-BF43-4 / -5: the shared bundles' meshes (their sets: which materials a draw looks up), DICE's own
            // bundles (twins by hash or field proof), and the ruling's no-source weapons
            let mut extra_ix: Vec<x360_frostbite_shaders::bundles::MeshIndex> = Vec::new();
            let mut dice_ix: Vec<x360_frostbite_shaders::bundles::MeshIndex> = Vec::new();
            let mut native_weapons = false;
            let mut files = Vec::new();
            let mut i = 1;
            while let Some(a) = args.get(i) {
                if a == "--hashes" {
                    emit_hashes = true;
                    i += 1;
                } else if a == "--meshes-of" {
                    // a shared bundle whose mesh sets the level's databases draw (BF1943's ww2_common)
                    let f = args.get(i + 1).ok_or("--meshes-of needs a bundle")?;
                    let raw = fs::read(f).map_err(|e| format!("read {f}: {e}"))?;
                    let arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| format!("{f}: {e}"))?;
                    // with their hashes, so a DICE twin among them is checked as the level's own (RX-TOOLS-1)
                    for (m, sha) in x360_frostbite_shaders::coverage::mesh_hashes(&arc) {
                        extra.entry(m).or_insert(sha);
                    }
                    extra_ix.push(x360_frostbite_shaders::bundles::MeshIndex::of(&arc));
                    i += 2;
                } else if a == "--dice" {
                    // DICE's own PC bundle (mp_common): the meshes the level draws as DICE's copies count native
                    let f = args.get(i + 1).ok_or("--dice needs a bundle")?;
                    let raw = fs::read(f).map_err(|e| format!("read {f}: {e}"))?;
                    let arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| format!("{f}: {e}"))?;
                    dice_ix.push(x360_frostbite_shaders::bundles::MeshIndex::of(&arc));
                    i += 2;
                } else if a == "--native-weapons" {
                    native_weapons = true;
                    i += 1;
                } else if a == "--stock" {
                    let f = args.get(i + 1).ok_or("--stock needs a file")?;
                    let t = fs::read_to_string(f).map_err(|e| format!("read {f}: {e}"))?;
                    for line in t.lines().map(str::trim).filter(|l| !l.is_empty()) {
                        if let Some((name, sha)) = line.split_once('\t') {
                            stock_hashes.insert(name.trim().to_ascii_lowercase(), sha.trim().to_owned());
                        } else {
                            stock.insert(line.to_ascii_lowercase());
                        }
                    }
                    i += 2;
                } else {
                    files.push(a.clone());
                    i += 1;
                }
            }
            for f in &files {
                let raw = fs::read(f).map_err(|e| format!("read {f}: {e}"))?;
                let arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| format!("{f}: {e}"))?;
                drop(raw);
                if cmd == "shader-inventory" {
                    for l in x360_frostbite_shaders::coverage::inventory(&arc)? {
                        outln(&l);
                    }
                    // what was read, on stderr (the lines stay the TSV): unrouted UI-scene databases included
                    let read = x360_frostbite_shaders::coverage::inventoried(&arc);
                    let unrouted = read.iter().filter(|r| !r.2).count();
                    eprintln!("{f}: {} databases inventoried ({unrouted} unrouted)", read.len());
                    continue;
                }
                if cmd == "xbox-entries" {
                    for l in x360_frostbite_shaders::coverage::xbox_entries(&arc) {
                        outln(&l);
                    }
                    continue;
                }
                if cmd == "mesh-names" {
                    if emit_hashes {
                        for (n, sha) in x360_frostbite_shaders::coverage::mesh_hashes(&arc) {
                            outln(&format!("{n}\t{sha}"));
                        }
                    } else {
                        for n in x360_frostbite_shaders::coverage::mesh_names(&arc) {
                            outln(&n);
                        }
                    }
                    continue;
                }
                let mut opts = x360_frostbite_shaders::coverage::Opts {
                    native_weapons,
                    ..Default::default()
                };
                if !extra_ix.is_empty() || !dice_ix.is_empty() {
                    let mut mesh_stack = vec![x360_frostbite_shaders::bundles::MeshIndex::of(&arc)];
                    mesh_stack.append(&mut extra_ix);
                    let first_dice = mesh_stack.len();
                    mesh_stack.append(&mut dice_ix);
                    let dice: Vec<usize> = (first_dice..mesh_stack.len()).collect();
                    for (m, _) in x360_frostbite_shaders::bundles::dice_twins(&mesh_stack, &dice) {
                        opts.dice_twins.insert(String::from_utf8_lossy(&m).into_owned());
                    }
                    for ix in mesh_stack.iter().take(first_dice) {
                        for (m, mats) in ix.drawn().into_iter().collect::<std::collections::BTreeMap<_, _>>() {
                            opts.drawn.entry(m).or_insert(mats);
                        }
                    }
                    dice_ix = mesh_stack.split_off(first_dice);
                    extra_ix = mesh_stack.split_off(1);
                }
                let (own, twins, tables) =
                    x360_frostbite_shaders::coverage::coverage_opts(&arc, &stock, &stock_hashes, &extra, &opts)?;
                outln(&format!("== {f}: own mesh sets {own} (DICE twins: {twins})"));
                for (dx, routed, table) in tables {
                    let mut tot: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
                    for row in table.values() {
                        for (k, v) in row {
                            *tot.entry(k).or_default() += v;
                        }
                    }
                    outln(&format!("Dx{dx} ({routed} routed databases) total {tot:?}"));
                    for (g, row) in &table {
                        outln(&format!("   {g:22} {row:?}"));
                    }
                }
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "shaderdb-entry" => {
            let usage = "usage: xenolith shaderdb-entry <bundle> <database name part> <entry name part>";
            let (Some(inp), Some(dbp), Some(sub)) = (args.get(1), args.get(2), args.get(3)) else {
                return Err(usage.into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| e.to_string())?;
            let dbl = dbp.to_ascii_lowercase();
            for e in &arc.entries {
                let dx = match e.type_name.as_str() {
                    "Dx9ShaderDatabase" if !x360_frostbite_shaders::shaderdb::is_big_endian(&e.data) => 9,
                    "Dx10ShaderDatabase" => 10,
                    "Dx11ShaderDatabase" => 11,
                    "ShaderDatabase" | "Dx9ShaderDatabase" => 0,
                    _ => continue,
                };
                if !e.name.to_ascii_lowercase().contains(&dbl) {
                    continue;
                }
                outln(&format!("#### {} (Dx{dx})", e.name));
                for l in x360_frostbite_shaders::bundles::entry_report(&e.data, dx.max(9), sub)? {
                    outln(&l);
                }
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "shader-constants" => {
            let (Some(f), Some(dx), Some(part)) = (args.get(1), args.get(2), args.get(3)) else {
                return Err("usage: xenolith shader-constants <bundle> <0|9|10|11> <entry name part>".into());
            };
            let raw = fs::read(f).map_err(|e| format!("read {f}: {e}"))?;
            let arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| format!("{f}: {e}"))?;
            let dx: u32 = dx.parse().map_err(|_| "dx: 0 (Xbox 360), 9, 10 or 11")?;
            for l in x360_frostbite_shaders::coverage::entry_constants(&arc, dx, part)? {
                outln(&l);
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "shaderdb-stats" => {
            let inp = args.get(1).ok_or("usage: xenolith shaderdb-stats <bundle|db> [dx]")?;
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            if raw.starts_with(b"FbRB") {
                let arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| e.to_string())?;
                for e in &arc.entries {
                    let dx = match e.type_name.as_str() {
                        "Dx9ShaderDatabase" if !x360_frostbite_shaders::shaderdb::is_big_endian(&e.data) => 9,
                        "Dx10ShaderDatabase" => 10,
                        "Dx11ShaderDatabase" => 11,
                        "ShaderDatabase" | "Dx9ShaderDatabase" => 0,
                        _ => continue,
                    };
                    let line = x360_frostbite_shaders::bundles::stats(&e.data, dx.max(9))
                        .unwrap_or_else(|x| format!("unreadable: {x}"));
                    let what = if dx == 0 {
                        "Xbox 360".to_owned()
                    } else {
                        format!("Dx{dx}")
                    };
                    outln(&format!("{} [{what}] {line}", e.name));
                }
            } else {
                let dx: u32 = args.get(2).and_then(|d| d.parse().ok()).unwrap_or(9);
                outln(&x360_frostbite_shaders::bundles::stats(&raw, dx)?);
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "bfbc1-level-shaders" | "gunrack-shaders" => {
            // --emitter-vtex dice: the emitters' EmitterShaderFragmentVTex programs stay DICE's (BFBC2's particle
            // vertex shadows); the default (bfbc1) translates BFBC1's own emitter program onto them too
            let mut vtex_dice = false;
            let mut pos: Vec<&Path> = Vec::new();
            let mut i = 1;
            while let Some(arg) = args.get(i) {
                if arg == "--emitter-vtex" {
                    vtex_dice = match args.get(i + 1).map(String::as_str) {
                        Some("dice") => true,
                        Some("bfbc1") => false,
                        _ => return Err("--emitter-vtex takes bfbc1 or dice".into()),
                    };
                    i += 2;
                } else {
                    pos.push(Path::new(arg));
                    i += 1;
                }
            }
            let [xbox, pc, bfbc2, cache, out] = pos.as_slice() else {
                return Err(format!(
                    "usage: xenolith {cmd} [--emitter-vtex bfbc1|dice] <xbox.fbrb> <pc.fbrb> <bfbc2_dir> <cache_dir> <out.fbrb>"
                ));
            };
            let mut log = |m: &str| outln(m);
            if cmd == "gunrack-shaders" {
                x360_frostbite_shaders::bundles::gunrack(xbox, pc, bfbc2, cache, out, &mut log)?;
            } else {
                x360_frostbite_shaders::bundles::bfbc1_level(xbox, pc, bfbc2, cache, out, vtex_dice, &mut log)?;
            }
            outln(&format!("wrote {}", out.display()));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "bf1943-level-shaders" => {
            let (Some(xbox), Some(pc), Some(out)) = (args.get(1), args.get(2), args.get(3)) else {
                return Err(
                    "usage: xenolith bf1943-level-shaders <xbox.fbrb> <pc.fbrb> <out.fbrb> [shared.fbrb ...] [--dice bundle] [--textures-from bundle] [--weapons] [--stock list]".into(),
                );
            };
            // --weapons (`ww2_weapon_shaders = translated`): every WW2 hand-held weapon entry, rifle grenade and
            // scope / glass part translated too (default: their DICE donors, as installed)
            let weapons = args.iter().any(|a| a == "--weapons");
            // --stock <list>: DICE's own mesh names (CA0's stock list, as shader-coverage takes): no BF1943 material
            // is put on those twins
            let mut twins = std::collections::HashSet::new();
            let mut shared: Vec<std::path::PathBuf> = Vec::new();
            let mut dice: Vec<std::path::PathBuf> = Vec::new();
            let mut textures_from: Vec<std::path::PathBuf> = Vec::new();
            let mut i = 4;
            while let Some(a) = args.get(i) {
                if a == "--stock" {
                    let f = args.get(i + 1).ok_or("--stock needs a file")?;
                    let t = fs::read_to_string(f).map_err(|e| format!("read {f}: {e}"))?;
                    twins.extend(
                        t.lines()
                            .map(|l| l.trim().to_ascii_lowercase().into_bytes())
                            .filter(|l| !l.is_empty()),
                    );
                    i += 2;
                    continue;
                }
                if a == "--stock-fbrb" {
                    let f = args.get(i + 1).ok_or("--stock-fbrb needs a bundle path")?;
                    twins.extend(x360_frostbite_shaders::bundles::stock_entry_names(Path::new(f))?);
                    i += 2;
                    continue;
                }
                // --dice <bundle>: a shared bundle that is DICE's own PC data (mp_common): the meshes the level
                // draws as DICE's copies (by hash or field proof) keep DICE's shaders (RX-BF43-4)
                if a == "--dice" {
                    let f = std::path::PathBuf::from(args.get(i + 1).ok_or("--dice needs a bundle path")?);
                    if !shared.contains(&f) {
                        shared.push(f.clone());
                    }
                    dice.push(f);
                    i += 2;
                    continue;
                }
                // --textures-from <bundle>: a converted bundle of the user's own console data (port-fbrb's): the
                // textures the level binds that its stack does not hold are copied from it into the level (RX-BF43-7)
                if a == "--textures-from" {
                    textures_from.push(std::path::PathBuf::from(
                        args.get(i + 1).ok_or("--textures-from needs a bundle path")?,
                    ));
                    i += 2;
                    continue;
                }
                if a != "--weapons" {
                    shared.push(std::path::PathBuf::from(a));
                }
                i += 1;
            }
            let mut log = |m: &str| outln(m);
            // BF43-FIX-09: the countermeasure-button firings (the planes' bombs, the Sherman's coax) get BF1943's button
            x360_frostbite_shaders::bundles::bf1943_level_with(
                Path::new(xbox),
                Path::new(pc),
                &shared,
                &dice,
                &textures_from,
                Path::new(out),
                weapons,
                &twins,
                &mut xenolith_port_bf1943::level_edits,
                &mut log,
            )?;
            outln(&format!("wrote {out}"));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "onslaught-level-shaders" => {
            let (Some(xbox), Some(pc), Some(out)) = (args.get(1), args.get(2), args.get(3)) else {
                return Err(
                    "usage: xenolith onslaught-level-shaders <xbox.fbrb> <pc.fbrb> <out.fbrb> [shared.fbrb ...] [--filter prefix] [--stock list]".into(),
                );
            };
            let mut twins = std::collections::HashSet::new();
            let mut filters: Vec<String> = Vec::new();
            let mut shared: Vec<std::path::PathBuf> = Vec::new();
            let mut i = 4;
            while let Some(a) = args.get(i) {
                if a == "--stock" {
                    let f = args.get(i + 1).ok_or("--stock needs a file")?;
                    let t = fs::read_to_string(f).map_err(|e| format!("read {f}: {e}"))?;
                    twins.extend(
                        t.lines()
                            .map(|l| l.trim().to_ascii_lowercase().into_bytes())
                            .filter(|l| !l.is_empty()),
                    );
                    i += 2;
                    continue;
                }
                if a == "--stock-fbrb" {
                    let f = args.get(i + 1).ok_or("--stock-fbrb needs a bundle path")?;
                    twins.extend(x360_frostbite_shaders::bundles::stock_entry_names(Path::new(f))?);
                    i += 2;
                    continue;
                }
                if a == "--filter" {
                    let f = args.get(i + 1).ok_or("--filter needs a prefix")?;
                    filters.push(f.clone());
                    i += 2;
                    continue;
                }
                shared.push(std::path::PathBuf::from(a));
                i += 1;
            }
            let mut log = |m: &str| outln(m);
            x360_frostbite_shaders::bundles::onslaught_level(
                Path::new(xbox),
                Path::new(pc),
                &shared,
                Path::new(out),
                &filters,
                &twins,
                &mut log,
            )?;
            outln(&format!("wrote {out}"));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "repack-shaderdb" => {
            let (Some(inp), Some(outp)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith repack-shaderdb <in> <out>".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let opts = x360_frostbite::shader_db::RepackOptions {
                strip_debug: true,
                replacements: std::collections::BTreeMap::new(),
            };
            let (pc, rep) = x360_frostbite::shader_db::repack_dxbc_database(&raw, &opts).map_err(|e| e.to_string())?;
            fs::write(outp, &pc).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Repacked {} DXBC shaders ({} debug chunks stripped, {} bytes saved) -> {}",
                rep.total_dxbc, rep.stripped_chunks, rep.bytes_saved, outp
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "compile-xenos-shaders" => {
            use x360_frostbite::shader_db::{TargetProfile, compile_xenos_database, find_fxc};
            let mut profile = TargetProfile::Dx10;
            let mut positional = Vec::new();
            let mut i = 1usize;
            while let Some(arg) = args.get(i) {
                if arg == "--profile" {
                    let val = args
                        .get(i + 1)
                        .ok_or_else(|| "missing value after --profile".to_owned())?;
                    profile = match val.to_ascii_lowercase().as_str() {
                        "dx9" => TargetProfile::Dx9,
                        "dx10" => TargetProfile::Dx10,
                        "dx11" => TargetProfile::Dx11,
                        other => return Err(format!("unknown profile `{other}` (expected dx9, dx10, or dx11)")),
                    };
                    i += 2;
                } else {
                    positional.push(arg.as_str());
                    i += 1;
                }
            }
            let (Some(&inp), Some(&out_dir)) = (positional.first(), positional.get(1)) else {
                return Err("usage: xenolith compile-xenos-shaders [--profile dx10|dx11|dx9] <in> <out_dir>".into());
            };
            let fxc = find_fxc().ok_or_else(|| "fxc.exe not found (install Windows SDK or set FXC_PATH)".to_owned())?;
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            fs::create_dir_all(out_dir).map_err(|e| format!("mkdir {out_dir}: {e}"))?;
            let iface = x360_frostbite::shader::hlsl::Interface::new(Vec::new());
            let results = compile_xenos_database(&raw, &fxc, profile, &iface);
            let mut ok_count = 0usize;
            let mut err_count = 0usize;
            for (idx, (entry, res)) in results.into_iter().enumerate() {
                match res {
                    Ok(bytes) => {
                        let stage = if entry.is_pixel { "ps" } else { "vs" };
                        let ext = if profile == TargetProfile::Dx9 {
                            "dx9.bin"
                        } else {
                            "dxbc"
                        };
                        let p = Path::new(out_dir).join(format!("{idx:04}_{stage}_{:08x}.{ext}", entry.offset));
                        fs::write(&p, &bytes).map_err(|e| format!("write {}: {e}", p.display()))?;
                        ok_count += 1;
                    }
                    Err(_) => err_count += 1,
                }
            }
            outln(&format!(
                "Compiled {ok_count} Xenos shaders ({err_count} failed) using {} -> {out_dir}",
                fxc.display()
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "upgrade-dbx" => {
            let (Some(inp), Some(outp)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith upgrade-dbx <in.dbx> <out.dbx>".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let rules = x360_frostbite::bfbc1::DbxSchemaRules::bfbc1_to_fb15();
            let (pc, rep) = x360_frostbite::bfbc1::upgrade_dbx_bytes(&raw, &rules).map_err(|e| e.to_string())?;
            fs::write(outp, &pc).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Upgraded DBX: {} instances dropped, {} dangling refs cleared, {} types renamed -> {}",
                rep.instances_dropped, rep.dangling_refs_cleared, rep.types_renamed, outp
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "dbx-to-xml" => {
            let (Some(inp), Some(outp)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith dbx-to-xml <in.dbx> <out.xml>".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let xml = x360_frostbite::dbx::to_xml(&raw).map_err(|e| e.to_string())?;
            fs::write(outp, xml.as_bytes()).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!("Exported XML -> {outp} ({} bytes)", xml.len()));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "xml-to-dbx" => {
            let (Some(inp), Some(outp)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith xml-to-dbx <in.xml> <out.dbx> [<like.dbx>]".into());
            };
            // DbxEdit's import: the original partition (`like`) types every value; without it the types are
            // guessed from the XML and each guess is reported
            let xml = fs::read_to_string(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let (bin, report) = if let Some(like) = args.get(3) {
                let original = fs::read(like).map_err(|e| format!("read {like}: {e}"))?;
                x360_frostbite::dbxedit::reimport(&xml, &original).map_err(|e| e.to_string())?
            } else {
                let (file, report) =
                    x360_frostbite::dbxedit::import(|| Ok(xml.clone()), inp, None, &[]).map_err(|e| e.to_string())?;
                (
                    x360_frostbite::dbxedit::serialize(&file).map_err(|e| e.to_string())?,
                    report,
                )
            };
            fs::write(outp, &bin).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Compiled binary DBX -> {outp} ({} bytes; {} kept, {} changed, {} added, {} guessed)",
                bin.len(),
                report.kept,
                report.changed,
                report.added,
                report.guesses.len()
            ));
            for g in &report.guesses {
                outln(&format!("  {g}"));
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "inspect-apt" => {
            let inp = args
                .get(1)
                .ok_or_else(|| "usage: xenolith inspect-apt <in.res>".to_owned())?;
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let rep = x360_frostbite::apt::inspect_apt_symbols(&raw).map_err(|e| e.to_string())?;
            outln(&format!(
                "APT symbols: {} strings ({} FSCommands, {} externs, {} console prompts)",
                rep.string_count,
                rep.fscommands.len(),
                rep.externs.len(),
                rep.prompts.len()
            ));
            for cmd in &rep.fscommands {
                outln(&format!("  FSCommand: {cmd}"));
            }
            for ext in &rep.externs {
                outln(&format!("  extern:    {ext}"));
            }
            for pr in &rep.prompts {
                outln(&format!("  prompt:    {pr}"));
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "unwrap-bink" => {
            let (Some(inp), Some(outp)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith unwrap-bink <in.res> <out.bik>".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let bik = x360_frostbite::bfbc1::unwrap_bink_movie(&raw).map_err(|e| e.to_string())?;
            fs::write(outp, bik).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!("Unwrapped Bink movie -> {outp} ({} bytes)", bik.len()));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "upgrade-hpd" => {
            let (Some(inp), Some(outp)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith upgrade-hpd <in.hpd> <out.hpd>".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let (v2, rep) = x360_frostbite::bfbc1::upgrade_kynogon_hpd(&raw).map_err(|e| e.to_string())?;
            if let Some(parent) = Path::new(outp).parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
            }
            fs::write(outp, &v2).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Upgraded Kynogon HPD v1 -> v2: {} sectors, {} nodes, {} edges -> {outp} ({} bytes)",
                rep.sectors,
                rep.nodes,
                rep.edges,
                v2.len()
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "make-sector-offsets" => {
            let (Some(lvl), Some(layer), Some(xs), Some(zs), Some(outp)) =
                (args.get(1), args.get(2), args.get(3), args.get(4), args.get(5))
            else {
                return Err(
                    "usage: xenolith make-sector-offsets <level_name> <Infantry|Vehicle> <x> <z> <out.dbx>".into(),
                );
            };
            let x: i32 = xs.parse().map_err(|e| format!("invalid x offset '{xs}': {e}"))?;
            let z: i32 = zs.parse().map_err(|e| format!("invalid z offset '{zs}': {e}"))?;
            let dbx_bytes = x360_frostbite::bfbc1::build_sector_offsets_dbx(lvl, layer, x, z);
            fs::write(outp, &dbx_bytes).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Built PathdataSectorOffsets DBX ({lvl}/{layer}, offset=({x},{z})) -> {outp} ({} bytes)",
                dbx_bytes.len()
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "register-level" => {
            // --desc-from <bundle.fbrb|description.dbx>: the level's own LevelDescriptionAsset (BF1943's
            // `ui/multiplayer-00` bundle or the partition itself), whose Description.Name / Description replace the
            // donor's (BF43-FIX-06: the clone kept the donor's PORT VALDEZ title)
            let mut desc_from: Option<&str> = None;
            let mut pos: Vec<&String> = Vec::new();
            let mut i = 1;
            while let Some(a) = args.get(i) {
                if a == "--desc-from" {
                    desc_from = Some(args.get(i + 1).ok_or("--desc-from needs a path")?.as_str());
                    i += 2;
                } else {
                    pos.push(a);
                    i += 1;
                }
            }
            let (Some(startup_path), Some(level)) = (pos.first().copied(), pos.get(1).copied()) else {
                return Err(
                    "usage: xenolith register-level <startup.fbrb> <level> [donor] [--desc-from <bundle|dbx>]".into(),
                );
            };
            let donor = pos.get(2).map_or("MP_012GR", |s| s.as_str());
            let raw = fs::read(startup_path).map_err(|e| format!("read {startup_path}: {e}"))?;
            let mut arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| e.to_string())?;
            let donor_key = format!("levels/{}_description.dbx", donor.to_ascii_lowercase());
            let target_name = format!("Levels/{level}_description.dbx");
            let target_key = target_name.to_ascii_lowercase();
            let level_lower = level.to_ascii_lowercase();

            let donor_entry = arc
                .entries
                .iter()
                .find(|e| e.name.to_ascii_lowercase() == donor_key)
                .cloned()
                .ok_or_else(|| format!("donor not found in startup: {donor_key}"))?;
            let llq_idx = arc
                .entries
                .iter()
                .position(|e| e.name.eq_ignore_ascii_case("levellistquery.dbx"))
                .ok_or_else(|| "LevelListQuery.dbx not found in startup".to_owned())?;

            let mut desc_dbx =
                x360_frostbite::dbx::edit::EditDbx::parse(&donor_entry.data).map_err(|e| e.to_string())?;
            let new_guid = {
                // Deterministic 128-bit FNV-1a GUID for `opfor.bfbc1.<level>.description`
                let seed = format!("opfor.bfbc1.{level_lower}.description");
                let mut h: u128 = 0x6C62_272E_07BB_0142_62B8_2175_6295_C58D;
                for &b in seed.as_bytes() {
                    h ^= u128::from(b);
                    h = h.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013B);
                }
                let d = h.to_be_bytes();
                format!(
                    "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
                    d[0],
                    d[1],
                    d[2],
                    d[3],
                    d[4],
                    d[5],
                    (d[6] & 0x0F) | 0x50,
                    d[7],
                    (d[8] & 0x3F) | 0x80,
                    d[9],
                    d[10],
                    d[11],
                    d[12],
                    d[13],
                    d[14],
                    d[15]
                )
            };
            let old_guid = desc_dbx
                .partition()
                .and_then(|p| desc_dbx.attr(p, b"guid"))
                .map_or_default(|g| String::from_utf8_lossy(g).into_owned());
            let old_desc_path = format!("Levels/{donor}_description");
            let new_desc_path = format!("Levels/{level}_description");
            let old_lvl_path = format!("Levels/{donor}");
            let new_lvl_path = format!("Levels/{level}");
            let old_id = format!("{donor}_description");
            let new_id = format!("{level}_description");
            let rw = LevelRewrite {
                old_guid: &old_guid,
                new_guid: &new_guid,
                old_desc: &old_desc_path,
                new_desc: &new_desc_path,
                old_lvl: &old_lvl_path,
                new_lvl: &new_lvl_path,
                old_id: &old_id,
                new_id: &new_id,
            };
            for r in desc_dbx.roots().to_vec() {
                rewrite_level_desc_elem(&mut desc_dbx, r, &rw);
            }
            if let Some(src) = desc_from {
                let own = xenolith_port_bf1943::leveldesc::read_source(Path::new(src), level)?;
                let names = xenolith_port_bf1943::leveldesc::own_names(&own)?;
                xenolith_port_bf1943::leveldesc::set_names(&mut desc_dbx, &names)?;
                outln(&format!(
                    "{level}: Description.Name {} / Description \"{}\" from {src}",
                    names.name, names.description
                ));
            }
            let new_desc_bytes = desc_dbx.write().map_err(|e| e.to_string())?;
            let new_desc_len = new_desc_bytes.len();

            let llq_data = arc
                .entries
                .get(llq_idx)
                .ok_or_else(|| "LevelListQuery.dbx index out of bounds".to_owned())?
                .data
                .as_slice();
            let mut llq_dbx = x360_frostbite::dbx::edit::EditDbx::parse(llq_data).map_err(|e| e.to_string())?;
            let want_items = vec![format!("{level_lower}.dbx"), format!("{level_lower}_description.dbx")];
            for r in llq_dbx.roots().to_vec() {
                if add_to_first_array(&mut llq_dbx, r, &want_items) {
                    break;
                }
            }
            let new_llq_bytes = llq_dbx.write().map_err(|e| e.to_string())?;
            let new_llq_len = new_llq_bytes.len();
            if let Some(llq_entry) = arc.entries.get_mut(llq_idx) {
                llq_entry.data = new_llq_bytes;
            }

            if let Some(existing) = arc
                .entries
                .iter_mut()
                .find(|e| e.name.to_ascii_lowercase() == target_key)
            {
                existing.data = new_desc_bytes;
            } else {
                arc.entries.push(
                    x360_frostbite::fbrb::BundleEntry::new(target_name.clone(), "<non-resource>", new_desc_bytes)
                        .with_flags(donor_entry.flags),
                );
            }

            let out_bytes = arc.to_bytes().map_err(|e| e.to_string())?;
            fs::write(startup_path, &out_bytes).map_err(|e| format!("write {startup_path}: {e}"))?;
            outln(&format!(
                "Registered {target_name} ({new_desc_len} B) + LevelListQuery ({new_llq_len} B) in {startup_path}"
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "bf1943-fire-inputs" => {
            // BF43-FIX-09: read back (and with <out>, fix) the firings' FireInputAction of a BF1943 level bundle
            let Some(inp) = args.get(1) else {
                return Err("usage: xenolith bf1943-fire-inputs <level.fbrb> [<out.fbrb>]".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let mut arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| e.to_string())?;
            if let Some(outp) = args.get(2) {
                for line in xenolith_port_bf1943::level_edits(&mut arc)? {
                    outln(&line);
                }
                let bytes = arc.to_bytes_zipped(true).map_err(|e| e.to_string())?;
                fs::write(outp, &bytes).map_err(|e| format!("write {outp}: {e}"))?;
                outln(&format!("wrote {outp}"));
            }
            for (entry, action, counter) in xenolith_port_bf1943::fire_inputs::read_back(&arc)? {
                outln(&format!(
                    "{entry}\tFireInputAction={action}\tIsCounterMeasureWeapon={counter}"
                ));
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "bf1943-loading-screen" => {
            // BF43-FIX-06: BF1943's Air Superiority on BFBC2's loading movie (Menu/loadingscreen_mp.res) in a bundle;
            // --check: read back only (exit 1 when a copy lacks it)
            let check = args.iter().any(|a| a == "--check");
            let pos: Vec<&String> = args.iter().skip(1).filter(|a| *a != "--check").collect();
            let Some(inp) = pos.first() else {
                return Err("usage: xenolith bf1943-loading-screen <bundle.fbrb> [<out.fbrb>] [--check]".into());
            };
            let raw = fs::read(inp).map_err(|e| format!("read {inp}: {e}"))?;
            let mut arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| e.to_string())?;
            if !check {
                let reps = xenolith_port_bf1943::loadscreen::fix_bundle(&mut arc)?;
                if reps.is_empty() {
                    return Err(format!("{inp}: no {}", xenolith_port_bf1943::loadscreen::ENTRY));
                }
                for (entry, r) in &reps {
                    outln(&format!(
                        "{entry}: {} headline case(s), {} switch(es) aliased, {} already",
                        r.cases, r.aliases, r.already
                    ));
                }
                if reps.iter().any(|(_, r)| r.changed()) {
                    let outp = pos.get(1).map_or(inp.as_str(), |s| s.as_str());
                    let bytes = arc.to_bytes_zipped(true).map_err(|e| e.to_string())?;
                    fs::write(outp, &bytes).map_err(|e| format!("write {outp}: {e}"))?;
                    outln(&format!("wrote {outp}"));
                }
            }
            let mut missing = 0;
            for e in &arc.entries {
                if e.name.eq_ignore_ascii_case(xenolith_port_bf1943::loadscreen::ENTRY) {
                    for (func, has) in xenolith_port_bf1943::loadscreen::read_back(&e.data)? {
                        outln(&format!(
                            "{}: {func} names {}: {has}",
                            e.name,
                            xenolith_port_bf1943::loadscreen::MODE
                        ));
                        missing += usize::from(!has);
                    }
                }
            }
            if check && missing > 0 {
                return Err(format!(
                    "{inp}: {missing} mode function(s) without the Air Superiority case"
                ));
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "dedup-fbrb" => {
            let mut positional = Vec::new();
            let mut content_match_res = true;
            let mut level_name: Option<String> = None;
            let mut variants = true;
            let mut it = args.iter().skip(1);
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--content-match-res" => content_match_res = true,
                    "--path-only-res" => content_match_res = false,
                    "--no-variants" => variants = false,
                    "--level" => {
                        level_name = Some(it.next().ok_or("missing value after --level")?.clone());
                    }
                    _ => positional.push(arg),
                }
            }
            let (Some(lvl_path), Some(common_path), Some(outp)) =
                (positional.first(), positional.get(1), positional.get(2))
            else {
                return Err(
                    "usage: xenolith dedup-fbrb [--content-match-res|--path-only-res] [--level <name>] [--no-variants] <level.fbrb> <common.fbrb> <out.fbrb>"
                        .into(),
                );
            };
            let lvl_raw = fs::read(lvl_path).map_err(|e| format!("read {lvl_path}: {e}"))?;
            let com_raw = fs::read(common_path).map_err(|e| format!("read {common_path}: {e}"))?;
            let lvl_arc = x360_frostbite::fbrb::Bundle::parse(&lvl_raw).map_err(|e| e.to_string())?;
            let com_arc = x360_frostbite::fbrb::Bundle::parse(&com_raw).map_err(|e| e.to_string())?;
            let opts = x360_frostbite::bfbc1::DedupOptions {
                content_match_res,
                ..Default::default()
            };
            let (mut deduped, removed) =
                x360_frostbite::bfbc1::deduplicate_common_entries_with_options(&lvl_arc, &com_arc, opts);
            // BC1-FIX-06B: a kept partition under a common name that is the level's own asset becomes its variant,
            // named as DICE names one (`<name>_sp06`), so it no longer hides the common partition. The level is named
            // by --level, else by its `levels/<level>_description` entry (BFBC1 MP: `_mpharbourd1`, BC1-FIX-08);
            // a level whose name fits neither form keeps its names.
            let level_name = level_name.or_else(|| level_of_bundle(&deduped));
            let tag = level_name.as_deref().and_then(x360_frostbite::bfbc1::variant_tag);
            let variant_line = match (&tag, variants) {
                (Some(tag), true) => {
                    let rep = x360_frostbite::bfbc1::rename_shadowing_partitions(&mut deduped, &com_arc, tag)?;
                    format!(
                        "; {} partitions renamed to level variants (_{tag}), {} references followed, {} left on the common copy, {} names renamed, {} resources renamed, {} copied from the common bundle, {} mesh sets",
                        rep.renamed.len(),
                        rep.refs_rewritten,
                        rep.refs_left_on_common,
                        rep.names_renamed,
                        rep.resources_renamed,
                        rep.resources_copied,
                        rep.mesh_sets_rewritten
                    )
                }
                (None, true) => format!(
                    "; no level variants (no level tag for {})",
                    level_name.as_deref().unwrap_or("an unnamed level")
                ),
                (_, false) => "; level variants off".to_owned(),
            };
            let bytes = deduped.to_bytes().map_err(|e| e.to_string())?;
            fs::write(outp, &bytes).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Deduplicated {removed} shared entries ({} kept, content_match_res={content_match_res}){variant_line} -> {outp} ({} bytes)",
                deduped.entries.len(),
                bytes.len()
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "shadow-check" => {
            let (Some(lvl_path), Some(common_path)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith shadow-check <level.fbrb> <common.fbrb>".into());
            };
            let lvl_raw = fs::read(lvl_path).map_err(|e| format!("read {lvl_path}: {e}"))?;
            let com_raw = fs::read(common_path).map_err(|e| format!("read {common_path}: {e}"))?;
            let lvl_arc = x360_frostbite::fbrb::Bundle::parse(&lvl_raw).map_err(|e| e.to_string())?;
            let com_arc = x360_frostbite::fbrb::Bundle::parse(&com_raw).map_err(|e| e.to_string())?;
            let c = x360_frostbite::bfbc1::shadow_check(&lvl_arc, &com_arc)?;
            outln(&format!(
                "shadowing partitions {}, shadowing resources {}, broken references {}, unresolved level references {}",
                c.shadowing.len(),
                c.shadowing_resources,
                c.broken.len(),
                c.unresolved_level_refs
            ));
            for s in &c.shadowing {
                outln(&format!("  SHADOW {s}"));
            }
            for b in &c.broken {
                outln(&format!("  BROKEN {} {} -> {}", b.from_bundle, b.from, b.reference));
            }
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "export-atlas-sprite" => {
            let (Some(fbrb_path), Some(prefix), Some(id_str), Some(outp)) =
                (args.get(1), args.get(2), args.get(3), args.get(4))
            else {
                return Err(
                    "usage: xenolith export-atlas-sprite <mainmenu.fbrb> <atlas_prefix> <texture_file_id> <out.png>"
                        .into(),
                );
            };
            let raw = fs::read(fbrb_path).map_err(|e| format!("read {fbrb_path}: {e}"))?;
            let arc = x360_frostbite::fbrb::Bundle::parse(&raw).map_err(|e| e.to_string())?;
            let pref_low = prefix.trim_end_matches('/').to_ascii_lowercase();
            let atlas_key = format!("{pref_low}/atlas0.res");
            let meta_key = format!("{pref_low}/atlas_meta.dbx");

            let atlas_entry = arc
                .entries
                .iter()
                .find(|e| e.name.to_ascii_lowercase() == atlas_key)
                .ok_or_else(|| format!("missing {atlas_key} in {fbrb_path}"))?;
            let meta_entry = arc
                .entries
                .iter()
                .find(|e| e.name.to_ascii_lowercase() == meta_key)
                .ok_or_else(|| format!("missing {meta_key} in {fbrb_path}"))?;

            let itex = if atlas_entry.type_name == "XenonTexture" {
                x360_frostbite::texture::convert(&atlas_entry.data).map_err(|e| e.to_string())?
            } else {
                atlas_entry.data.clone()
            };
            let (aw, ah, rgba) = x360_frostbite::menu_export::decode_itexture_rgba(&itex)
                .ok_or_else(|| format!("failed to decode ITexture {atlas_key}"))?;

            let dbx_file = x360_frostbite::dbx::parse(&meta_entry.data).map_err(|e| e.to_string())?;
            let target_id = id_str.trim();
            let mut found_rect: Option<(usize, usize, usize, usize)> = None;
            for inst in dbx_file.instances() {
                if dbx_file.attr(inst, "type") != Some("UI.UITextureAtlasInfo") {
                    continue;
                }
                let tf_match = dbx_file.child(inst, "TextureFile").is_some_and(|c| {
                    dbx_file.text(c).trim() == target_id
                        || x360_frostbite::dbxvalues::first_i32(c).is_some_and(|v| v.to_string() == target_id)
                });
                if !tf_match {
                    continue;
                }
                let uv = |name: &str| -> Option<f32> {
                    let c = dbx_file.child(inst, name)?;
                    x360_frostbite::dbxvalues::f32s(c)
                        .and_then(|v| v.first().copied())
                        .or_else(|| dbx_file.text(c).trim().parse::<u32>().ok().map(f32::from_bits))
                };
                if let (Some(u0), Some(u1), Some(v0), Some(v1)) = (uv("MinU"), uv("MaxU"), uv("MinV"), uv("MaxV")) {
                    let atlas_w = f64::from(aw);
                    let atlas_h = f64::from(ah);
                    let x0 = (f64::from(u0) * atlas_w).round().clamp(0.0, atlas_w) as usize;
                    let x1 = (f64::from(u1) * atlas_w).round().clamp(0.0, atlas_w) as usize;
                    let y0 = (f64::from(v0) * atlas_h).round().clamp(0.0, atlas_h) as usize;
                    let y1 = (f64::from(v1) * atlas_h).round().clamp(0.0, atlas_h) as usize;
                    if x1 > x0 && y1 > y0 {
                        found_rect = Some((x0, y0, x1, y1));
                        break;
                    }
                }
            }
            let (mut x0, mut y0, mut x1, mut y1) =
                found_rect.ok_or_else(|| format!("TextureFile={target_id} not found in {meta_key}"))?;

            // Trim fully transparent border rows/cols for crisp Hub placement.
            let aw_u = aw as usize;
            let pixel_alpha = |x: usize, y: usize| -> u8 { rgba.get((y * aw_u + x) * 4 + 3).copied().unwrap_or(0) };
            while y0 < y1 && (x0..x1).all(|x| pixel_alpha(x, y0) == 0) {
                y0 += 1;
            }
            while y1 > y0 && (x0..x1).all(|x| pixel_alpha(x, y1 - 1) == 0) {
                y1 -= 1;
            }
            while x0 < x1 && (y0..y1).all(|y| pixel_alpha(x0, y) == 0) {
                x0 += 1;
            }
            while x1 > x0 && (y0..y1).all(|y| pixel_alpha(x1 - 1, y) == 0) {
                x1 -= 1;
            }

            let cw = x1 - x0;
            let ch = y1 - y0;
            let mut crop = Vec::with_capacity(cw * ch * 4);
            for y in y0..y1 {
                let row_start = (y * aw_u + x0) * 4;
                if let Some(slice) = rgba.get(row_start..row_start + cw * 4) {
                    crop.extend_from_slice(slice);
                }
            }
            let png = x360_frostbite::menu_export::encode_rgba_png(cw as u32, ch as u32, &crop)
                .map_err(|e| format!("encode png: {e}"))?;
            if let Some(parent) = Path::new(outp).parent() {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
            }
            fs::write(outp, &png).map_err(|e| format!("write {outp}: {e}"))?;
            outln(&format!(
                "Exported sprite {target_id} ({cw}x{ch}) -> {outp} ({} bytes)",
                png.len()
            ));
            Ok(())
        }
        #[cfg(feature = "frostbite")]
        "export-bf1943-menu" => {
            let (Some(stfs_path), Some(out_dir)) = (args.get(1), args.get(2)) else {
                return Err("usage: xenolith export-bf1943-menu <stfs_pkg|extracted folder> <module_dir>".into());
            };
            let base = Path::new(out_dir);
            let art_dir = base.join("art").join("x360");
            let sfx_dir = base.join("sfx");
            let rep = x360_frostbite::menu_export::export_bf1943_menu_assets(Path::new(stfs_path), &art_dir, &sfx_dir)
                .map_err(|e| e.to_string())?;
            outln(&format!(
                "Exported BF1943 menu assets: {} PNGs, {} WAVs, {} fonts -> {out_dir}",
                rep.pngs_exported, rep.wavs_exported, rep.fonts_exported
            ));
            Ok(())
        }
        other => Err(format!("unknown subcommand `{other}` (run `xenolith --help`)")),
    }
}

/// `xenolith port-onslaught-stages ...`: the restored 14-stage console Onslaught port (round ONS-RESTORE-1). `--culltree`
/// / `--aptcheck` name the suite's `bfbc2.exe` (run as `<exe> culltree ...` / `<exe> aptcheck ...`); the stages they
/// serve (11, 14) are skipped without them. `--linux` is the optional DICE Linux server levels folder (stage 2).
#[cfg(feature = "frostbite")]
fn cmd_port_onslaught_stages(args: &[String]) -> Result<(), String> {
    use std::path::PathBuf;
    use xenolith_port_bfbc2_console::onslaught::driver;
    let mut xbox = None;
    let mut pc = None;
    let mut scratch = None;
    let mut out = None;
    let mut linux = None;
    let mut levels = Vec::new();
    let mut cull = None;
    let mut apt = None;
    let mut report = None;
    let mut last = 14u32;
    let mut i = 0usize;
    while let Some(a) = args.get(i) {
        let v = args.get(i + 1).cloned().ok_or_else(|| format!("{a} needs a value"))?;
        match a.as_str() {
            "--xbox" => xbox = Some(PathBuf::from(v)),
            "--pc" => pc = Some(PathBuf::from(v)),
            "--scratch" => scratch = Some(PathBuf::from(v)),
            "--out" => out = Some(PathBuf::from(v)),
            "--linux" => linux = Some(PathBuf::from(v)),
            "--level" => levels.push(v),
            "--culltree" => cull = Some(vec![v, "culltree".to_owned()]),
            "--aptcheck" => apt = Some(vec![v, "aptcheck".to_owned()]),
            "--report" => report = Some(PathBuf::from(v)),
            "--to" => last = v.parse().map_err(|_| format!("--to {v}: not a stage number"))?,
            other => return Err(format!("port-onslaught-stages: unknown flag `{other}`")),
        }
        i += 2;
    }
    let need = |o: Option<PathBuf>, f: &str| o.ok_or_else(|| format!("port-onslaught-stages: {f} is required"));
    let inp = driver::Inputs {
        xbox_package: need(xbox, "--xbox")?,
        pc_game: need(pc, "--pc")?,
        linux_levels: linux,
        scratch: need(scratch, "--scratch")?,
        out: need(out, "--out")?,
        levels,
        culltree: cull,
        aptcheck: apt,
        last_stage: last,
    };
    let mut log = |m: &str| outln(m);
    let runs = driver::run(&inp, &mut log);
    let runs = runs.map_err(|e| e.to_string())?;
    if let Some(r) = report {
        fs::write(&r, driver::report_json(&runs)).map_err(|e| format!("write {}: {e}", r.display()))?;
    }
    outln(&format!("port-onslaught-stages: {} level(s) built", runs.len()));
    Ok(())
}

/// `xenolith ons-recipe derive ...` (round ONS-PORT-01e): the Onslaught recipes from a reference module, each one
/// assembled from the player-side sources and compared byte for byte; `derive-report.json` and `SET.toml` beside them.
/// A developer command: its scratch holds EA bytes (the Xbox store, the port cache, the run store).
#[cfg(all(feature = "frostbite", feature = "xma"))]
fn field(v: &serde_json::Value, k: &str) -> String {
    v.get(k).map_or_else(String::new, ToString::to_string)
}

/// `xenolith ons-world conv <BFBC2Game.exe> <console.res> <out.res>` | `compare <made.res> <reference.res>` (round
/// ONS-PORT-01f): the stage-2 world's `conv havok.550` and its semantic compare (JSON on stdout, numbers only).
#[cfg(feature = "frostbite")]
fn cmd_ons_world(args: &[String]) -> Result<(), String> {
    use xenolith_port_bfbc2_console::ons_world;
    let read = |p: &String| fs::read(p).map_err(|e| format!("{p}: {e}"));
    match (args.first().map(String::as_str), args.get(1), args.get(2), args.get(3)) {
        (Some("conv"), Some(exe), Some(inp), Some(out)) => {
            let classes = ons_world::classes_from_exe(&read(exe)?)?;
            let pc = ons_world::conv(&read(inp)?, &classes)?;
            fs::write(out, &pc).map_err(|e| format!("{out}: {e}"))?;
            outln(&format!("{} -> {out} ({} bytes)", inp, pc.len()));
            Ok(())
        }
        (Some("compare"), Some(a), Some(b), None) => {
            let v = ons_world::compare(&read(a)?, &read(b)?)?;
            outln(&serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?);
            Ok(())
        }
        _ => Err("usage: xenolith ons-world conv <BFBC2Game.exe> <console.res> <out.res> | compare <made.res> <reference.res>".into()),
    }
}

#[cfg(all(feature = "frostbite", feature = "xma"))]
fn cmd_ons_recipe(args: &[String]) -> Result<(), String> {
    use std::path::PathBuf;
    use xenolith_port_bfbc2_console::ons_recipe;
    use xenolith_port_bfbc2_console::xbox_port::FbrbPorter;
    use xenolith_recipe::xbox::{Input, PackageSet};
    if args.first().map(String::as_str) != Some("derive") {
        return Err("usage: xenolith ons-recipe derive --reference <module> --bfbc2 <dir> --set <xbox set> --xbox <package|folder>... --scratch <dir> --out <dir> [--world xbox|linux]".into());
    }
    let (mut reference, mut bfbc2, mut set, mut scratch, mut out, mut name) = (None, None, None, None, None, None);
    let (mut xbox, mut levels, mut alternates) = (Vec::new(), Vec::new(), Vec::new());
    let mut world_xbox = false;
    let mut i = 1usize;
    while let Some(a) = args.get(i) {
        let v = args.get(i + 1).cloned().ok_or_else(|| format!("{a} needs a value"))?;
        match a.as_str() {
            "--reference" => reference = Some(PathBuf::from(v)),
            "--bfbc2" => bfbc2 = Some(PathBuf::from(v)),
            "--set" => set = Some(PathBuf::from(v)),
            "--xbox" => xbox.push(Input::open(Path::new(&v))?),
            "--scratch" => scratch = Some(PathBuf::from(v)),
            "--out" => out = Some(PathBuf::from(v)),
            "--level" => levels.push(v),
            "--reference-name" => name = Some(v),
            "--alternate" => alternates.push(PathBuf::from(v)),
            "--world" => {
                world_xbox = match v.as_str() {
                    "xbox" => true,
                    "linux" => false,
                    w => return Err(format!("ons-recipe derive: --world {w}: xbox or linux")),
                }
            }
            other => return Err(format!("ons-recipe derive: unknown flag `{other}`")),
        }
        i += 2;
    }
    let need = |o: Option<PathBuf>, f: &str| o.ok_or_else(|| format!("ons-recipe derive: {f} is required"));
    let set_file = need(set, "--set")?;
    let set = PackageSet::parse(&fs::read_to_string(&set_file).map_err(|e| format!("{}: {e}", set_file.display()))?)?;
    let versions: std::collections::BTreeMap<String, u32> =
        stages::built_in().map(|(id, v)| (id.to_owned(), v)).collect();
    let porter = FbrbPorter::new(&versions)?;
    let reference = need(reference, "--reference")?;
    let reference_name = name.unwrap_or_else(|| {
        reference
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    });
    let args = ons_recipe::DeriveArgs {
        reference,
        bfbc2: need(bfbc2, "--bfbc2")?,
        set: &set,
        inputs: &xbox,
        porter: &porter,
        port_needs: ons_recipe::needs_of(&porter)?,
        scratch: need(scratch, "--scratch")?,
        out: need(out, "--out")?,
        levels,
        tool_rev: format!("xenolith {GIT_REV}{}", if GIT_CLEAN { "" } else { "+dirty" }),
        reference_name,
        alternates,
        world_xbox,
    };
    let mut log = |m: &str| outln(m);
    let report = ons_recipe::derive(&args, &mut log)?;
    outln(&format!(
        "ons-recipe derive: {} / {} targets identical, {} entries, ops {}, recipes {} B gz",
        field(&report, "identical"),
        field(&report, "targets"),
        field(&report, "entries"),
        field(&report, "ops"),
        field(&report, "recipe_gz")
    ));
    if report.get("ok").and_then(serde_json::Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err("ons-recipe derive: a target did not assemble byte for byte (derive-report.json)".into())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn is_hex(s: &str, len: usize) -> bool {
        s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    #[test]
    fn contract_shape_is_stable() {
        let c = contract();
        let keys: Vec<&str> = c.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "schema",
                "contract_version",
                "package_version",
                "features",
                "bfbc1_upgraders",
                "commands",
                "stage_schema",
                "stage_versions",
                "check_versions",
                "stage_no_early_cutoff",
                "build"
            ]
        );
        assert_eq!(c["schema"], "xenolith-cli-contract/1");
        assert_eq!(c["stage_schema"], 1);
        let build: Vec<&str> = c["build"].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(build, ["git_rev", "clean", "exe_sha256"]);
    }

    #[test]
    fn contract_reports_the_stage_table() {
        let c = contract();
        let got: Vec<(String, u64)> = c["stage_versions"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
            .collect();
        let want: Vec<(String, u64)> = stages::built_in().map(|(k, v)| (k.to_owned(), u64::from(v))).collect();
        assert_eq!(got, want);
        let checks: Vec<(String, u64)> = c["check_versions"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
            .collect();
        let want: Vec<(String, u64)> = stages::checks_built_in()
            .map(|(k, v)| (k.to_owned(), u64::from(v)))
            .collect();
        assert_eq!(checks, want);
        let cut: Vec<&str> = c["stage_no_early_cutoff"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(cut, stages::no_early_cutoff().collect::<Vec<_>>());
    }

    #[test]
    fn contract_build_facts_are_consistent() {
        let b = &contract()["build"];
        let clean = b["clean"].as_bool().unwrap();
        match b["git_rev"].as_str() {
            Some(rev) => assert!(is_hex(rev, 40), "git_rev `{rev}`"),
            None => assert!(b["git_rev"].is_null() && !clean, "no revision must read as not clean"),
        }
        let exe = std::env::current_exe().unwrap();
        let want = xenolith_ledger::sha256::file(&exe.to_string_lossy()).unwrap();
        assert!(is_hex(&want, 64));
        assert_eq!(b["exe_sha256"], want.as_str());
    }
}
