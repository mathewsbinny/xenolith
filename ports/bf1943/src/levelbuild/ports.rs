//! `wake_install.port_missing` / `wake_install.ports` (the suite's spec XDEP-STEP-5): the resources BF1943's assets
//! our builds name lack (skinned meshes, skeletons, an animation: the flags, the radar dish, the material masks),
//! ported from the player's BF1943 copy into the ports root (`install_ports`, `install_ports_<lv>`: an OURS root) -
//! meshes by [`meshport::Porter`] (a mesh with no partition skinned to no soldier), Granny skeletons and animations by
//! `granny::to_pc` - with each mesh's shader plan in `plans.json`; `PORT_PARTS`' partitions ported by the partition
//! porter from their BFBC2 templates. From the suite's `bc2_install::levelbuild::ports` (round OR2).

use std::collections::HashMap;

use x360_frostbite::dbxport::{self, Options, SiKey, SiVal};
use x360_frostbite::effectport;
use x360_frostbite_shaders::meshport::{PortError, Ported, Porter};

use super::atlas::J;
use super::bindings::Binding;
use super::index::{self, primary_type};
use super::{Result, pjoin, read, write};
use crate::families::Ctx;

/// `PORT_PARTS`: BF1943 partition -> the BFBC2 partition it is ported on.
pub const PORT_PARTS: [(&str, &str); 1] = [(
    "objects/gameplay/animatedflag/animatedflag_skeleton",
    "objects/objects/flag/flag_ske",
)];

fn json_plan(r: &Ported, name: &str) -> J {
    let parts: Vec<(String, J)> = r
        .plan_parts
        .iter()
        .map(|(p, how, donor)| {
            let d = donor
                .as_ref()
                .map_or(J::Null, |(m, f)| J::List(vec![J::s(m.clone()), J::s(f.clone())]));
            (
                p.clone(),
                J::Obj(vec![("layout".into(), J::s(how.clone())), ("donor".into(), d)]),
            )
        })
        .collect();
    let mut textures: Vec<String> = r.textures.iter().map(|(n, _)| n.clone()).collect();
    textures.sort();
    let hex = |b: &[u8]| {
        use std::fmt::Write as _;
        b.iter().fold(String::new(), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })
    };
    J::Obj(vec![
        ("mesh".into(), J::s(name)),
        ("kind".into(), J::s(r.kind.clone())),
        ("skinned_to_soldier".into(), J::Bool(r.soldier)),
        ("parts".into(), J::Obj(parts)),
        (
            "materials".into(),
            J::List(r.materials.iter().cloned().map(J::Str).collect()),
        ),
        ("textures".into(), J::List(textures.into_iter().map(J::Str).collect())),
        ("renamed".into(), J::Obj(Vec::new())),
        (
            "pc_layouts".into(),
            J::List(
                r.pc_layouts
                    .iter()
                    .map(|lod| J::List(lod.iter().map(|rec| J::Str(hex(rec))).collect()))
                    .collect(),
            ),
        ),
    ])
}

/// `PORT_PARTS`' partitions our builds lack, ported on their BFBC2 templates (`dbxport.port(data, T, lambda q:
/// True)`): (entry name as BF1943 spells it, lower name, bytes).
///
/// # Errors
/// A template missing from the game copy, a port that fails.
pub fn port_parts(ctx: &Ctx<'_>, ours: &super::OMap<index::OurFile>) -> Result<Vec<(String, String, Vec<u8>)>> {
    let mut out = Vec::new();
    for (p, tmpl) in PORT_PARTS {
        let key = format!("{p}.dbx");
        if ours.contains(&key) || !ctx.src.has(&key) {
            continue;
        }
        let e = |x: crate::Bf1943Error| x.to_string();
        let tdata = ctx.stock(&format!("{tmpl}.dbx")).map_err(e)?;
        let t = effectport::build_templates(vec![(tmpl.to_owned(), Some(tdata))], &ctx.rules)
            .map_err(|x| format!("{tmpl}: {x}"))?;
        let empty: HashMap<SiKey, SiVal> = HashMap::new();
        let resolve = |_: &str| -> std::result::Result<bool, dbxport::Fail> { Ok(true) };
        let o = Options {
            drop_untemplated: false,
            drop_types: std::collections::HashSet::new(),
            prune: false,
            required: HashMap::new(),
            catalogue: None,
            ours: None,
            stand_ins: &empty,
            donors: Vec::new(),
            strict: false,
            schema_error: true,
            conventions: true,
            bones: None,
            name: String::new(),
            rules: &ctx.rules,
            resolve: Some(&resolve),
        };
        let data = ctx.src.data(&key).map_err(e)?;
        let ported = dbxport::port(&data, &t, &o).map_err(|x| format!("{p}: {x}"))?;
        let name = ctx
            .src
            .entry(&key)
            .map(|en| en.name.clone())
            .ok_or_else(|| format!("{key}: not in BF1943's data"))?;
        out.push((name, p.to_owned(), ported.data));
    }
    Ok(out)
}

/// What a ports run makes: the files (relative to the ports root, `/`-separated) and the report lines.
#[derive(Debug, Default)]
pub struct PortsRun {
    /// The files, in the order written.
    pub files: Vec<(String, Vec<u8>)>,
    /// The report lines.
    pub report: Vec<String>,
}

/// `wake_install.ports(report)` for a level's bindings: the ports root (emptied and written anew) from our builds'
/// files. `ctx` over the game copy and the BF1943 source; `out` the ports root when not `<w>/install_ports[_<lv>]`.
///
/// # Errors
/// A file that cannot be read or written (a port that fails is reported, not raised).
#[allow(clippy::too_many_lines, reason = "port_missing, step for step")]
pub fn ports(ctx: &Ctx<'_>, b: &Binding, out: Option<&str>) -> Result<PortsRun> {
    let name = if b.lv == "wake_island_s" {
        "install_ports".to_owned()
    } else {
        format!("install_ports_{}", b.lv)
    };
    let root = out.map_or_else(|| pjoin(&b.w, &name), str::to_owned);
    super::rmtree(&root)?;
    std::fs::create_dir_all(&root).map_err(|e| format!("{root}: {e}"))?;
    // our builds without the ports root (emptied above: `our_files()` finds nothing there)
    let mut spec = b.ours_spec();
    spec.roots.retain(|r| *r != name);
    let (ours, _) = index::our_files(&spec);
    let parts = port_parts(ctx, &ours)?;
    let mut run = PortsRun::default();
    let put = |name: &str, data: &[u8], run: &mut PortsRun| -> Result<()> {
        write(&pjoin(&root, name), data)?;
        run.files.push((name.to_owned(), data.to_vec()));
        Ok(())
    };
    let mut want: Vec<(String, String)> = Vec::new();
    for (low, (_, path)) in ours.iter() {
        let Some(stem) = low.strip_suffix(".dbx") else { continue };
        if ours.contains(&format!("{stem}.res")) {
            continue;
        }
        let (t, _) = primary_type(&read(path)?)?;
        if let Some(t) = t
            && (t.ends_with("MeshAsset") || t.ends_with("SkeletonAsset") || t == "Animation.AnimationAsset")
        {
            want.push((stem.to_owned(), t));
        }
    }
    for (entry, low, data) in &parts {
        put(entry, data, &mut run)?;
        want.push((low.clone(), "Animation.SkeletonAsset".to_owned()));
    }
    want.sort();
    let src = ctx.src;
    let mut plans: Vec<(String, J)> = Vec::new();
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    for (p, t) in &want {
        let k = format!("{p}.res");
        let Some((_, src_name)) = src.entry_meta(&k) else {
            failed.push(format!("{p}: no resource in BF1943's data"));
            continue;
        };
        let name = src_name
            .get(..src_name.len().saturating_sub(4))
            .unwrap_or_default()
            .to_owned();
        let mesh = t.ends_with("MeshAsset");
        let kind = t.rsplit('.').next().unwrap_or_default().to_owned();
        if mesh {
            let bare = src.entry_meta(&format!("{p}.dbx")).is_none();
            let mut porter = Porter::new(src, ctx.ix);
            match porter.port_with(&name, bare) {
                Err(PortError { kind: k2, msg, .. }) => failed.push(format!("{p}: {k2}: {msg}")),
                Ok(r) => {
                    for (lod, d) in r.lods.iter().enumerate() {
                        put(&format!("{name}_lod{lod}_data.res"), d, &mut run)?;
                    }
                    put(&format!("{name}.res"), &r.meshset, &mut run)?;
                    for (tn, d) in &r.textures {
                        if !ours.contains(&tn.to_lowercase()) {
                            put(tn, d, &mut run)?;
                        }
                    }
                    plans.push((name.clone(), json_plan(&r, &name)));
                    done.push(format!("{name} ({kind})"));
                }
            }
        } else {
            match src.data(&k) {
                Ok(d) => match x360_frostbite::granny::convert::to_pc(
                    &d,
                    None::<&HashMap<u32, u32, std::collections::hash_map::RandomState>>,
                ) {
                    Ok(pc) => {
                        put(&format!("{name}.res"), &pc, &mut run)?;
                        done.push(format!("{name} ({kind})"));
                    }
                    Err(e) => failed.push(format!("{p}: GrannyError: {}", e.0)),
                },
                Err(_) => failed.push(format!("{p}: KeyError: '{k}'")),
            }
        }
    }
    let text = J::Obj(vec![("shader_plans".into(), J::Obj(plans))]).dump(1, false);
    // json.dump into a file opened in text mode: its line ends as CRLF
    put("plans.json", text.replace('\n', "\r\n").as_bytes(), &mut run)?;
    run.report.push(format!(
        "ported from BF1943 at install: {} ({}); {} failed",
        done.len(),
        done.join(", "),
        failed.len()
    ));
    for f in failed {
        run.report.push(format!("  FAILED {f}"));
    }
    Ok(run)
}

trait EntryMeta {
    fn entry_meta(&self, key: &str) -> Option<(String, String)>;
}

impl EntryMeta for crate::families::Src {
    fn entry_meta(&self, key: &str) -> Option<(String, String)> {
        x360_frostbite_shaders::meshport::Source::entry(self, key).map(|(t, n)| (t.to_owned(), n.to_owned()))
    }
}
