//! The console Onslaught port's driver (round ONS-RESTORE-1; was Project OPFOR's `console_port.py` over the suite's
//! `bc2_install::onslaught::driver` plan, rounds OR5 - OR13): every stage of a level in order, on a scratch game, and
//! the module (`levels\`, `dist\`, `ai\`) exported from it.
//!
//! The stages were written for OPFOR's game copy (a whole copy of the PC game, changed in place through OPFOR's
//! install ledger). Here the game is a **scratch mirror** of the player's PC install ([`prepare_game`]): the folders
//! a stage writes are real folders (`Dist\win32`, its `levels`, `Package`, its `levels` and `async`, `Output\win32\ai
//! \levels`; their files copied), every other folder a junction into the PC install, read only. The write guard
//! ([`super::support::guard`]) refuses any write whose real place is outside the scratch root and the output, so a
//! write through a junction can never reach the install. The ledger's part is [`apply`]: a stage's writes in their
//! order, each file written beside its target and moved over it.
//!
//! | stage | ledger name | what (its module) |
//! |---|---|---|
//! | 1 | onslaught | the level from the Xbox Update #3 package and the PC map ([`super::build`], [`super::install_plan`]) |
//! | 2 | linux | **optional**: the gameplay on the PC map's Linux server level ([`super::linux`]) |
//! | 3 | mode | the Onslaught game mode, spawn manager, flag values, doorway pre-destructions ([`super::mode`]) |
//! | 4 | loadset | no PC mp2_common: the files the level takes from it copied in ([`super::loadset`]) |
//! | 5 | vehicles | spawns of vehicles without PC physics left out ([`super::vehicles`]) |
//! | 6 | soldiers | console soldier classes and kits as PC blueprints ([`super::soldiers`]) |
//! | 7 | shaders | shader databases covering every placed mesh ([`super::shaders`]) |
//! | 8 | markv | `ons_mp_002` only: the Mark V converted from the console ([`super::markv`]) |
//! | 9 | input | PC input for console vehicle and weapon seats ([`super::input`]) |
//! | 10 | deps | every PC partition the level references but does not load, copied in ([`super::deps`]) |
//! | 11 | cull | static cull-tree places for objects the world lacks ([`super::cull`]; the suite's `culltree`) |
//! | 12 | loading | the console loading video; the description's game mode ([`super::loading`]) |
//! | 13 | hud | the stopwatch, objectives page, team names, loading-screen texts ([`super::hud`]) |
//! | 14 | icons | `ons_mp_002` only: the Mark V's HUD / kill-feed picture ([`super::icons`]; the suite's `aptcheck`) |
//!
//! Stage 2 is the one stage that reads data that is neither the player's Xbox DLC nor their PC install: DICE's BFBC2
//! **Linux dedicated-server** levels (`<linux levels>\mp_00N\level-00.fbrb`). It runs only when that folder is given
//! ([`Inputs::linux_levels`]); without it the level keeps stage 1's world (the PC client map's), and the stages after
//! it run on that. `ons_mp_005gr` (Napisal's stand-in) is not a console level and is never built.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::port::StageOut;
use super::{OnsError, R, Source, join, joins};

/// (stage number, the install ledger's stage name).
pub const STAGES: [(u32, &str); 14] = [
    (1, "onslaught"),
    (2, "linux"),
    (3, "mode"),
    (4, "loadset"),
    (5, "vehicles"),
    (6, "soldiers"),
    (7, "shaders"),
    (8, "markv"),
    (9, "input"),
    (10, "deps"),
    (11, "cull"),
    (12, "loading"),
    (13, "hud"),
    (14, "icons"),
];

/// The console Onslaught levels and the PC map each is built on (`ons_mp_005gr` is not one: Napisal's stand-in).
pub const LEVELS: [(&str, &str); 4] = super::shaders::PC_MAP;

/// The run's inputs. Only the first two are the player's; the Linux levels are an optional third (stage 2).
#[derive(Debug, Clone)]
pub struct Inputs {
    /// The player's Xbox 360 Onslaught DLC: the Update #3 content package (STFS file `454108A800000003`).
    pub xbox_package: PathBuf,
    /// The player's PC BFBC2 install (read only).
    pub pc_game: PathBuf,
    /// Optional: DICE's BFBC2 Linux dedicated-server `levels` folder (holding `mp_00N\level-00.fbrb`), stage 2's input.
    pub linux_levels: Option<PathBuf>,
    /// The scratch root: `game\` (the mirror) and `work\` (the stages' work folders). Never inside an input.
    pub scratch: PathBuf,
    /// The module folder written (`levels\`, `dist\`, `ai\`).
    pub out: PathBuf,
    /// The levels to build (lower case); all four when empty.
    pub levels: Vec<String>,
    /// The command line of the suite's `bfbc2 culltree` (stage 11); the stage is skipped without it.
    pub culltree: Option<Vec<String>>,
    /// The command line of the suite's `bfbc2 aptcheck` (stage 14's check); the stage is skipped without it.
    pub aptcheck: Option<Vec<String>>,
    /// Stop after this stage (14: all).
    pub last_stage: u32,
}

/// One stage's run on one level.
#[derive(Debug, Clone, PartialEq)]
pub struct StageRun {
    /// The stage number.
    pub n: u32,
    /// The ledger name.
    pub name: &'static str,
    /// `None` when it ran, else why it did not.
    pub skipped: Option<String>,
    /// The lines the stage printed (before and after its writes).
    pub printed: Vec<String>,
    /// The game files it wrote, relative to the scratch game.
    pub writes: Vec<String>,
    /// Seconds it took.
    pub secs: f64,
}

/// One level's runs and the module files exported.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LevelRun {
    /// The level.
    pub level: String,
    /// Its stages in order.
    pub stages: Vec<StageRun>,
    /// The module files written for it, relative to the module folder.
    pub exported: Vec<String>,
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn io(p: &Path, e: &std::io::Error) -> OnsError {
    super::io_err(&s(p), e)
}

/// The folders of the scratch game that are real (stages write in them); every other folder is a junction.
const REAL_DIRS: [&str; 11] = [
    "",
    "Dist",
    "Dist\\win32",
    "Dist\\win32\\levels",
    "Package",
    "Package\\levels",
    "Package\\async",
    "Output",
    "Output\\win32",
    "Output\\win32\\ai",
    "Output\\win32\\ai\\levels",
];

/// A directory junction `link` -> `target` (`mklink /J`).
fn junction(link: &Path, target: &Path) -> R<()> {
    let o = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .map_err(|e| io(link, &e))?;
    // a junction that is there and leads to the target is made, whatever mklink's exit code said (it has reported
    // failure for a junction it made: an antivirus scan holding the new folder)
    let made = std::fs::canonicalize(link)
        .ok()
        .zip(std::fs::canonicalize(target).ok())
        .is_some_and(|(a, b)| a == b);
    if !o.status.success() && !made {
        return Err(OnsError::Io(format!(
            "mklink /J {} {}: {}{}",
            link.display(),
            target.display(),
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )));
    }
    Ok(())
}

/// The scratch game `game` mirroring `pc` ([`REAL_DIRS`] real, their files copied when missing or of another size,
/// every other folder a junction). The levels being built are left out of the mirror (stage 1 makes them).
/// Returns how many links and copies it made.
///
/// # Errors
/// A folder or junction that cannot be made, a file that cannot be copied.
pub fn prepare_game(pc: &Path, game: &Path, building: &[String]) -> R<usize> {
    let mut made = 0usize;
    for rel in REAL_DIRS {
        let (src, dst) = (pc.join(rel), game.join(rel));
        std::fs::create_dir_all(&dst).map_err(|e| io(&dst, &e))?;
        let Ok(rd) = std::fs::read_dir(&src) else { continue };
        let mut names: Vec<_> = rd.flatten().collect();
        names.sort_by_key(std::fs::DirEntry::file_name);
        for e in names {
            let name = e.file_name();
            let child_rel = if rel.is_empty() {
                name.to_string_lossy().into_owned()
            } else {
                format!("{rel}\\{}", name.to_string_lossy())
            };
            if REAL_DIRS.iter().any(|r| r.eq_ignore_ascii_case(&child_rel))
                || building.iter().any(|l| l.eq_ignore_ascii_case(&name.to_string_lossy()))
            {
                continue;
            }
            let to = dst.join(&name);
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if std::fs::symlink_metadata(&to).is_err() {
                    junction(&to, &e.path())?;
                    made += 1;
                }
            } else {
                let want = e.metadata().map(|m| m.len()).ok();
                if std::fs::metadata(&to).map(|m| m.len()).ok() != want {
                    super::support::guard::check(&to).map_err(|x| io(&to, &x))?;
                    std::fs::copy(e.path(), &to).map_err(|x| io(&to, &x))?;
                    made += 1;
                }
            }
        }
    }
    Ok(made)
}

/// The ledger's commit of a stage: its writes in order, each written beside its target and moved over it.
///
/// # Errors
/// A write the guard refuses, or one that fails.
pub fn apply(writes: &[(String, Source)]) -> R<()> {
    for (dst, src) in writes {
        let data = match src {
            Source::File(p) => super::read(p)?,
            Source::Bytes(b) => b.clone(),
        };
        super::write(dst, &data)?;
    }
    Ok(())
}

struct Ctx<'a> {
    inp: &'a Inputs,
    root: String,
    game: String,
    lv: String,
    pc: String,
}

impl Ctx<'_> {
    fn bundle(&self, name: &str) -> String {
        joins(&self.game, &["Package", "levels", &self.lv, &format!("{name}.fbrb")])
    }
}

/// What a stage returned: its output and the hud's records (written after the commit); or why it did not run.
type Ran = Result<(StageOut, Vec<super::hud::Record>), String>;

#[allow(clippy::too_many_lines, reason = "one arm per stage, as console_port.py ran them")]
fn run_stage(c: &Ctx<'_>, n: u32) -> R<Ran> {
    let (root, game, lv) = (c.root.clone(), c.game.clone(), c.lv.clone());
    let level = c.bundle("level-00");
    let out = match n {
        1 => {
            let work = joins(&super::builds(&root), &[&format!("build_{lv}")]);
            let ctx = super::Ctx::new(&root, &s(&c.inp.xbox_package), &lv, &c.pc, &work);
            let added = super::build(&ctx)?;
            let plan = super::install_plan(&ctx, &added)?;
            let mut printed = plan.printed;
            printed.push(format!(
                "{}: level + {} shared data files on {}; report {}",
                lv.to_uppercase(),
                added.len().saturating_sub(1),
                c.pc.to_uppercase(),
                join(&work, "report.json")
            ));
            StageOut {
                printed,
                writes: plan.writes,
                ..StageOut::default()
            }
        }
        2 => {
            let Some(linux) = &c.inp.linux_levels else {
                return Ok(Err(
                    "no Linux server levels given (an optional input: the user has not ruled on it)".into(),
                ));
            };
            let linux_bundle = s(&linux.join(&c.pc).join("level-00.fbrb"));
            if !Path::new(&linux_bundle).is_file() {
                return Ok(Err(format!("{linux_bundle}: not there")));
            }
            super::linux::build(&super::linux::Args {
                root,
                game,
                lv,
                pc: c.pc.clone(),
                linux_bundle,
                src_bundle: level,
                write: true,
            })?
        }
        3 => super::mode::build(&super::mode::Args {
            console: joins(&super::builds(&root), &[&format!("build_{lv}"), "con_level"]),
            root,
            game,
            lv,
            write: true,
        })?,
        4 => super::loadset::build(&super::loadset::Args {
            root,
            game,
            lv,
            write: true,
        })?,
        5 => {
            if lv == "ons_mp_002" {
                // the Mark V (stage 8) builds on the level as it was before this stage
                super::copy(&level, &pre_vehicles(&root, &lv))?;
            }
            super::vehicles::build(&super::vehicles::Args {
                root,
                game,
                lv,
                src_bundle: level,
                write: true,
            })?
        }
        6 => super::soldiers::build(&super::soldiers::Args {
            root,
            game,
            lv,
            src_bundle: level,
            write: true,
            keep_pc: Vec::new(),
            only: String::new(),
            order_end: false,
            keep_guids: false,
        })?,
        7 => super::shaders::build(&super::shaders::Args {
            root,
            game,
            lv,
            write: true,
        })?,
        8 => {
            if lv != "ons_mp_002" {
                return Ok(Err("the Mark V is Valparaiso's (ons_mp_002) only".into()));
            }
            super::markv::build(&super::markv::Args {
                pre_bundle: pre_vehicles(&root, &lv),
                root,
                game,
                src_bundle: level,
                write: true,
            })?
        }
        9 => super::input::build(&super::input::Args {
            root,
            game,
            lv,
            src_bundle: level,
            write: true,
        })?,
        10 => super::deps::build(&super::deps::Args {
            root,
            game,
            lv,
            src_bundle: level,
            write: true,
        })?,
        11 => {
            let Some(cli) = &c.inp.culltree else {
                return Ok(Err(
                    "no culltree command line given (the suite's `bfbc2 culltree`)".into()
                ));
            };
            let a = super::cull::Args {
                root,
                game,
                lv,
                cli: cli.clone(),
            };
            let mut out = StageOut::default();
            if super::cull::build(&a, &mut out)?.is_empty() {
                out.printed.push(format!("{}: already applied", a.lv));
            } else {
                super::cull::pack(&a, &mut out)?;
            }
            out
        }
        12 => {
            let mut out = StageOut::default();
            super::loading::build(
                &super::loading::Args {
                    root,
                    game,
                    lv,
                    write: true,
                },
                &mut out,
            )?;
            out
        }
        13 => {
            console_hud(&c.inp.xbox_package, &root)?;
            let mut out = StageOut::default();
            let sources = vec![(c.bundle("ingame-00"), None), (c.bundle("loader-00"), None)];
            let recs = super::hud::build(
                &super::hud::Args {
                    root,
                    game,
                    lv,
                    sources,
                    write: true,
                },
                &mut out,
            )?;
            return Ok(Ok((out, recs)));
        }
        14 => {
            if super::icons::ICONS.iter().all(|(l, _)| *l != lv) {
                return Ok(Err("no pictures to add on this level".into()));
            }
            let Some(cli) = &c.inp.aptcheck else {
                return Ok(Err(
                    "no aptcheck command line given (the suite's `bfbc2 aptcheck`)".into()
                ));
            };
            let mut out = StageOut::default();
            super::icons::build(
                &super::icons::Args {
                    sources: vec![c.bundle("ingame-00"), c.bundle("loader-00")],
                    root,
                    game,
                    lv,
                    aptcheck: cli.clone(),
                    write: true,
                },
                &mut out,
            )?;
            out
        }
        _ => return Ok(Err(format!("no stage {n}"))),
    };
    Ok(Ok((out, Vec::new())))
}

/// The Xbox bundle folder whose in-game bundle carries the console HUD movie stage 13 grafts from (for every level):
/// Project OPFOR's `work\xbox_dlc\hud\con_ingame` was the unpack of `levels/mp2_common/ingame-00.fbrb`.
pub const CONSOLE_HUD_LEVEL: &str = "mp2_common";

/// Stage 13's console movie, `<root>\work\xbox_dlc\hud\con_ingame` (FbrbTool's unpack of the Xbox
/// [`CONSOLE_HUD_LEVEL`]'s `ingame-00.fbrb`), made from the package once.
fn console_hud(xbox: &Path, root: &str) -> R<()> {
    let hud = joins(root, &["work", "xbox_dlc", "hud"]);
    let con = join(&hud, "con_ingame");
    if Path::new(&joins(&con, &["Menu", "hudlayer_shared.res"])).is_file() {
        return Ok(());
    }
    let want = format!("levels/{CONSOLE_HUD_LEVEL}/ingame-00.fbrb");
    let f = std::fs::File::open(xbox).map_err(|e| io(xbox, &e))?;
    let mut pkg =
        x360_containers::stfs::Package::open(f).map_err(|e| OnsError::Data(format!("{}: {e}", xbox.display())))?;
    let Some(e) = pkg
        .entries
        .clone()
        .into_iter()
        .find(|e| !e.dir && e.path.iter().map(|&b| char::from(b)).collect::<String>().to_lowercase() == want)
    else {
        return Err(OnsError::Data(format!(
            "{}: no {want} (the console HUD movie)",
            xbox.display()
        )));
    };
    let data = pkg
        .read(u64::from(e.start), u64::from(e.count), e.consecutive, u64::from(e.size))
        .map_err(|x| OnsError::Data(format!("{}: {want}: {x}", xbox.display())))?;
    let bundle = joins(&hud, &["levels", CONSOLE_HUD_LEVEL, "ingame-00.fbrb"]);
    super::write(&bundle, &data)?;
    super::rmtree(&con)?;
    super::fbrb(&["unpack", &bundle, &con])?;
    Ok(())
}

/// Stage 11's reference levels, `<root>\work\levels\<level>\{dist,pkg}`: the `.dbx` partitions of every stock PC
/// level's `level-00.fbrb` (Dist and Package), unpacked once. `culltree add --auto` takes a blueprint's cull shape
/// from them when the level itself has no slotted instance of it (ons_mp_002's `invwall_sp03`: from SP_003_B).
/// Project OPFOR's `work\levels` held NavKit's prepared copies of the same levels (20 multiplayer, 13 campaign, and
/// its two Onslaught levels, which are left out here). (made, kept).
fn cull_refs(pc: &Path, root: &str) -> R<(usize, usize)> {
    let base = joins(root, &["work", "levels"]);
    let dist = pc.join("Dist").join("win32").join("levels");
    let mut names: Vec<String> = std::fs::read_dir(&dist)
        .map_err(|e| io(&dist, &e))?
        .flatten()
        .filter(|e| e.path().join("level-00.fbrb").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.') && !n.to_lowercase().ends_with("_common"))
        .collect();
    names.sort();
    let (mut made, mut kept) = (0, 0);
    for n in &names {
        for (sub, bundle) in [
            ("dist", dist.join(n).join("level-00.fbrb")),
            ("pkg", pc.join("Package").join("levels").join(n).join("level-00.fbrb")),
        ] {
            if !bundle.is_file() {
                continue;
            }
            let out_dir = joins(&base, &[&n.to_lowercase(), sub]);
            let done = format!("{out_dir}.done");
            if Path::new(&done).is_file() {
                kept += 1;
                continue;
            }
            super::rmtree(&out_dir)?;
            // one check for the folder: nothing under work\levels is a junction, so every file is inside it
            super::support::guard::check(Path::new(&out_dir)).map_err(|e| super::io_err(&out_dir, &e))?;
            let (h, data) = frostbite_core::fbrb::extract_path_uncached(&bundle)
                .map_err(|e| OnsError::Data(format!("{}: {e}", bundle.display())))?;
            for (e, d) in h.entries.iter().zip(data) {
                if e.is_deleted() || !e.name.to_lowercase().ends_with(".dbx") || e.name.contains("..") {
                    continue;
                }
                let parts: Vec<&str> = e.name.split('/').collect();
                let f = PathBuf::from(joins(&out_dir, &parts));
                if let Some(parent) = f.parent() {
                    std::fs::create_dir_all(parent).map_err(|x| io(parent, &x))?;
                }
                std::fs::write(&f, &d).map_err(|x| io(&f, &x))?;
            }
            super::write(&done, b"")?;
            made += 1;
        }
    }
    Ok((made, kept))
}

fn pre_vehicles(root: &str, lv: &str) -> String {
    joins(root, &["work", "driver", lv, "level-00.before-vehicles.fbrb"])
}

fn tagged(e: OnsError, tag: &str) -> OnsError {
    match e {
        OnsError::Exit(m) => OnsError::Exit(format!("{tag}: {m}")),
        OnsError::Tool(m) => OnsError::Tool(format!("{tag}: {m}")),
        OnsError::Io(m) => OnsError::Io(format!("{tag}: {m}")),
        OnsError::Data(m) => OnsError::Data(format!("{tag}: {m}")),
    }
}

/// One level's stages 1 .. `inp.last_stage` on the scratch game (prepared by [`run`]), then its module files exported.
///
/// # Errors
/// The first stage that fails, a refused or failed write.
pub fn run_level(inp: &Inputs, lv: &str, log: &mut dyn FnMut(&str)) -> R<LevelRun> {
    let lv = lv.to_lowercase();
    let Some((_, pc)) = LEVELS.iter().find(|(l, _)| *l == lv) else {
        let all: Vec<&str> = LEVELS.iter().map(|(l, _)| *l).collect();
        return Err(OnsError::Exit(format!(
            "{lv}: not a console Onslaught level ({})",
            all.join(", ")
        )));
    };
    let game = inp.scratch.join("game");
    let c = Ctx {
        inp,
        root: s(&inp.scratch),
        game: s(&game),
        lv: lv.clone(),
        pc: (*pc).to_owned(),
    };
    let mut run = LevelRun {
        level: lv.clone(),
        ..LevelRun::default()
    };
    for (n, name) in STAGES {
        if n > inp.last_stage {
            break;
        }
        log(&format!("== {lv} stage {n}: {name}"));
        let t = std::time::Instant::now();
        let tag = format!("{lv} stage {n} ({name})");
        let got = run_stage(&c, n).map_err(|e| tagged(e, &tag))?;
        let mut sr = StageRun {
            n,
            name,
            skipped: None,
            printed: Vec::new(),
            writes: Vec::new(),
            secs: 0.0,
        };
        match got {
            Err(why) => {
                log(&format!("  skipped: {why}"));
                sr.skipped = Some(why);
            }
            Ok((out, recs)) => {
                for l in &out.printed {
                    log(l);
                }
                if let Some(f) = &out.fail {
                    return Err(OnsError::Exit(format!("{tag}: {f}")));
                }
                apply(&out.writes).map_err(|e| tagged(e, &tag))?;
                for rec in &recs {
                    for keep in &rec.keeps {
                        let new = format!("{keep}.new");
                        std::fs::rename(&new, keep).map_err(|e| super::io_err(keep, &e))?;
                    }
                    super::write(&format!("{}.opfor-hud-entries.json", rec.bundle), rec.json.as_bytes())?;
                }
                for l in &out.after {
                    log(l);
                }
                sr.printed = out.printed.iter().chain(&out.after).cloned().collect();
                sr.writes = out
                    .writes
                    .iter()
                    .map(|(d, _)| super::port::relpath(d, &c.game))
                    .collect();
            }
        }
        sr.secs = t.elapsed().as_secs_f64();
        run.stages.push(sr);
    }
    run.exported = export(&game, &inp.out, &lv)?;
    Ok(run)
}

/// The level's module files from the scratch game: `levels\<lv>\*.fbrb` (Package), `dist\levels\<lv>\*.fbrb` (Dist),
/// `ai\levels\<lv>\<kind>\pathdata.hpd` (Output). Relative paths written, `/`-separated.
///
/// # Errors
/// A file that cannot be read or written.
pub fn export(game: &Path, out: &Path, lv: &str) -> R<Vec<String>> {
    let mut done = Vec::new();
    let pairs = [
        (game.join("Package").join("levels").join(lv), format!("levels/{lv}")),
        (
            game.join("Dist").join("win32").join("levels").join(lv),
            format!("dist/levels/{lv}"),
        ),
    ];
    for (src, rel) in pairs {
        for sub in ["level", "ingame", "loader", "terrain"] {
            let f = src.join(format!("{sub}-00.fbrb"));
            if f.is_file() {
                let r = format!("{rel}/{sub}-00.fbrb");
                super::write(&s(&out.join(r.replace('/', "\\"))), &super::read(&s(&f))?)?;
                done.push(r);
            }
        }
    }
    for kind in ["infantry", "vehicle"] {
        let f = game
            .join("Output")
            .join("win32")
            .join("ai")
            .join("levels")
            .join(lv)
            .join(kind)
            .join("pathdata.hpd");
        if f.is_file() {
            let r = format!("ai/levels/{lv}/{kind}/pathdata.hpd");
            super::write(&s(&out.join(r.replace('/', "\\"))), &super::read(&s(&f))?)?;
            done.push(r);
        }
    }
    Ok(done)
}

fn overlaps(a: &Path, b: &Path) -> bool {
    let (Ok(x), Ok(y)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) else {
        return false;
    };
    x.starts_with(&y) || y.starts_with(&x)
}

/// The longest scratch root: FbrbTool refuses a path of 260 characters or more, and stage 1's longest unpacked
/// entry (sp_common's `Mount_Kord_PilePlanks_t04v01_Br_Soldier_A_atgen_nt_bt0.06_prio10_cf.dbx`) sits
/// 208 characters below it.
pub const MAX_SCRATCH_CHARS: usize = 51;

/// Every level of `inp` (all four when none named): the scratch game prepared once, the write guard set to the
/// scratch root and the output, each level built in turn.
///
/// # Errors
/// An input that is not there, an output overlapping an input, a scratch root longer than
/// [`MAX_SCRATCH_CHARS`], the first level that fails.
pub fn run(inp: &Inputs, log: &mut dyn FnMut(&str)) -> R<Vec<LevelRun>> {
    for (what, p) in [("Xbox package", &inp.xbox_package), ("PC install", &inp.pc_game)] {
        if !p.exists() {
            return Err(OnsError::Exit(format!("{what} {}: not there", p.display())));
        }
    }
    if !inp.pc_game.join("Dist").join("win32").join("package.mft").is_file() {
        return Err(OnsError::Exit(format!(
            "{}: not a BFBC2 PC install (no Dist\\win32\\package.mft)",
            inp.pc_game.display()
        )));
    }
    let levels: Vec<String> = if inp.levels.is_empty() {
        LEVELS.iter().map(|(l, _)| (*l).to_owned()).collect()
    } else {
        inp.levels.iter().map(|l| l.to_lowercase()).collect()
    };
    if let Some(l) = levels.iter().find(|l| !LEVELS.iter().any(|(x, _)| x == l)) {
        return Err(OnsError::Exit(format!(
            "{l}: not a console Onslaught level (ons_mp_005gr is Napisal's stand-in, never built)"
        )));
    }
    std::fs::create_dir_all(&inp.scratch).map_err(|e| io(&inp.scratch, &e))?;
    std::fs::create_dir_all(&inp.out).map_err(|e| io(&inp.out, &e))?;
    let scratch_len = std::path::absolute(&inp.scratch)
        .unwrap_or_else(|_| inp.scratch.clone())
        .to_string_lossy()
        .encode_utf16()
        .count();
    if scratch_len > MAX_SCRATCH_CHARS {
        return Err(OnsError::Exit(format!(
            "{}: {scratch_len} characters, at most {MAX_SCRATCH_CHARS} - stage 1 unpacks sp_common with \
             FbrbTool's 260-character path limit (its longest entry ends 208 characters below the scratch root)",
            inp.scratch.display()
        )));
    }
    // the roots must not overlap an input (the guard would then allow writes there)
    for input in [Some(&inp.pc_game), Some(&inp.xbox_package), inp.linux_levels.as_ref()]
        .into_iter()
        .flatten()
    {
        for root in [&inp.scratch, &inp.out] {
            if overlaps(input, root) {
                return Err(OnsError::Exit(format!(
                    "{} overlaps the input {}",
                    root.display(),
                    input.display()
                )));
            }
        }
    }
    super::support::guard::allow(&[inp.scratch.clone(), inp.out.clone()]);
    super::support::bundles::set_cache_dir(Some(inp.scratch.join("cache")));
    let game = inp.scratch.join("game");
    let n = prepare_game(&inp.pc_game, &game, &levels)?;
    log(&format!("scratch game {}: {n} links / copies made", game.display()));
    // stage 13's console movie, from the package before any level is built (a package without it fails here)
    console_hud(&inp.xbox_package, &s(&inp.scratch))?;
    let (made, kept) = cull_refs(&inp.pc_game, &s(&inp.scratch))?;
    log(&format!(
        "stage 11's reference levels: {made} unpacked, {kept} kept from an earlier run"
    ));
    let mut runs = Vec::new();
    for l in &levels {
        runs.push(run_level(inp, l, log)?);
    }
    Ok(runs)
}

fn q(t: &str) -> String {
    serde_json::to_string(t).unwrap_or_else(|_| "\"\"".to_owned())
}

/// The run as JSON (the CLI's report): per level, each stage's number, name, whether it ran, its writes and lines.
#[must_use]
pub fn report_json(runs: &[LevelRun]) -> String {
    let list = |v: &[String]| v.iter().map(|x| q(x)).collect::<Vec<_>>().join(", ");
    let mut o = String::from("[\n");
    for (i, r) in runs.iter().enumerate() {
        let _ = writeln!(o, " {{\"level\": {}, \"stages\": [", q(&r.level));
        for (k, st) in r.stages.iter().enumerate() {
            let _ = writeln!(
                o,
                "  {{\"n\": {}, \"name\": {}, \"skipped\": {}, \"secs\": {:.1}, \"writes\": [{}], \"printed\": [{}]}}{}",
                st.n,
                q(st.name),
                st.skipped.as_deref().map_or_else(|| "null".to_owned(), q),
                st.secs,
                list(&st.writes),
                list(&st.printed),
                if k + 1 < r.stages.len() { "," } else { "" }
            );
        }
        let _ = writeln!(
            o,
            " ], \"exported\": [{}]}}{}",
            list(&r.exported),
            if i + 1 < runs.len() { "," } else { "" }
        );
    }
    o.push(']');
    o
}

/// `package.mft` without the level's earlier registration: its text split at its blank lines, every block that starts
/// `BundleSource game:levels/<lv>/<level|ingame|loader|terrain>-00.fbrb` left out; (the text, the blocks left out).
/// (`console_port.py` dropped an earlier port's blocks before stage 1; a stock install has none.)
#[must_use]
pub fn without_blocks(text: &str, lv: &str) -> (String, usize) {
    let blocks: Vec<&str> = text.split("\r\n\r\n").collect();
    let keep: Vec<&str> = blocks
        .iter()
        .copied()
        .filter(|b| {
            let s = crate::onslaught::support::pyrt::py::strip(b);
            !["level", "ingame", "loader", "terrain"]
                .iter()
                .any(|k| s.starts_with(&format!("BundleSource game:levels/{lv}/{k}-00.fbrb")))
        })
        .collect();
    (keep.join("\r\n\r\n"), blocks.len() - keep.len())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::onslaught::support::guard::{check_in, real};

    #[test]
    fn stage_table() {
        assert_eq!(STAGES.len(), 14);
        assert!(STAGES.iter().enumerate().all(|(i, (n, _))| *n as usize == i + 1));
        assert!(LEVELS.iter().all(|(l, _)| *l != "ons_mp_005gr"));
    }

    #[test]
    fn earlier_blocks_go() {
        let t = "BundleSource game:levels/ons_mp_002/level-00.fbrb\r\nBundleTarget x\r\n\r\nBundleSource \
                 game:levels/mp_002/level-00.fbrb\r\n\r\nBundleSource game:levels/ons_mp_002/terrain-00.fbrb\r\n";
        let (out, n) = without_blocks(t, "ons_mp_002");
        assert_eq!(n, 2);
        assert_eq!(out, "BundleSource game:levels/mp_002/level-00.fbrb");
    }

    #[test]
    fn mirror_links_and_copies() {
        let base = std::env::temp_dir().join(format!("ons-mirror-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let pc = base.join("pc");
        for d in [
            "Dist\\win32\\levels\\mp_002",
            "Package\\levels\\mp_002",
            "Package\\menu",
            "Package\\async\\weapon",
        ] {
            std::fs::create_dir_all(pc.join(d)).unwrap();
        }
        std::fs::write(pc.join("Dist\\win32\\package.mft"), b"mft").unwrap();
        std::fs::write(pc.join("Package\\levels\\mp_002\\level-00.fbrb"), b"lvl").unwrap();
        std::fs::write(pc.join("Package\\async\\startup-00.fbrb"), b"st").unwrap();
        let game = base.join("game");
        prepare_game(&pc, &game, &["ons_mp_002".into()]).unwrap();
        assert_eq!(std::fs::read(game.join("Dist\\win32\\package.mft")).unwrap(), b"mft");
        assert_eq!(
            std::fs::read(game.join("Package\\levels\\mp_002\\level-00.fbrb")).unwrap(),
            b"lvl"
        );
        // the copied file is the mirror's own; the linked folder is the install's, and the guard refuses it
        assert_eq!(
            std::fs::canonicalize(game.join("Package\\levels\\mp_002")).unwrap(),
            std::fs::canonicalize(pc.join("Package\\levels\\mp_002")).unwrap()
        );
        let roots = [real(&game)];
        assert!(check_in(&roots, &game.join("Package\\levels\\mp_002\\x.fbrb")).is_err());
        assert!(check_in(&roots, &game.join("Package\\async\\startup-00.fbrb")).is_ok());
        assert!(check_in(&roots, &game.join("Package\\levels\\ons_mp_002\\level-00.fbrb")).is_ok());
        for d in [
            "Package\\levels\\mp_002",
            "Package\\menu",
            "Package\\async\\weapon",
            "Dist\\win32\\levels\\mp_002",
        ] {
            let _ = std::process::Command::new("cmd")
                .args(["/C", "rmdir"])
                .arg(game.join(d))
                .output();
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
