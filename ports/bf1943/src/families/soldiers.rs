//! Project OPFOR's `soldiers.py` (round BF43-P4J, task BF43-PORT-15): Battlefield 1943's own soldiers for the WW2
//! kits - its six third-person soldiers and both first-person arm sets, renamed under `Characters/WW2/` - as the
//! `soldiers` root, byte for byte.
//!
//! Per model: the suite's meshport with the soldiers' renames; every LOD re-laid into the layouts DICE's soldiers
//! draw with (BF1943's atlas at 40 and 48, the detail coordinate at 44 as the atlas scaled, 52 zero, 16 (0, 0, 0, 1));
//! the helmets' face-bone vertices baked into BF1943's kit pose and moved to `Head`; the LOD settings, mesh asset,
//! skeleton pose and kit joints tree partitions; the textures the materials sample, converted; the shader clone list
//! (`shaders_soldiers.json`: each material's entry cloned from DICE's campaign soldiers on `sp_01`) and
//! `soldiers.json` for `kits.py`.

#![allow(
    clippy::indexing_slicing,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::type_complexity,
    reason = "vertex columns indexed by row and component, fixed 4 x 4 arrays, and the Python reference's names, kept \
              for review against it"
)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::LazyLock;

use regex::{NoExpand, Regex};
use x360_frostbite::meshconv::{self, Block, Element, Kind as ColKind};
use x360_frostbite::meshdata::{self, Kind, MeshHeader};
use x360_frostbite_shaders::meshport::Porter;
use x360_frostbite_shaders::shaderdb::{self, ShaderDb};

use super::anims::{self, Skeleton, quat_matrix, xml};
use super::rifles::{dbxedit_xml, import_like};
use super::{Ctx, Out, PyJson, SOLDIER, fail};
use crate::Bf1943Error;

const B3: &str = "Characters/Beach/3P";
const B1: &str = "Characters/Beach/1P";
const KJ: &str = "characters/animtree/kitjoints";

/// One soldier of `SOLDIERS`: (key, BF1943 mesh, BFBC2 template mesh partition, BF1943 pose folder, BFBC2 kit joints
/// tree, BF1943 kit blueprint, BFBC2 campaign soldier).
pub(super) struct Soldier {
    pub(super) key: &'static str,
    mesh: String,
    template: String,
    pose: Option<&'static str>,
    tree: Option<&'static str>,
    pub(super) kit: Option<&'static str>,
    sp: Option<&'static str>,
}

pub(super) fn soldiers() -> Vec<Soldier> {
    let s3 = |key, mesh: &str, template: &str, pose, tree, kit, sp| Soldier {
        key,
        mesh: format!("{B3}/{mesh}"),
        template: format!("{B3}/{template}"),
        pose: Some(pose),
        tree: Some(tree),
        kit: Some(kit),
        sp: Some(sp),
    };
    vec![
        s3(
            "us_rifleman",
            "Us_Rifelman/US_Rifleman_Mesh",
            "Us_Rifelman/US_Rifleman_Mesh",
            "Us_Rifelman",
            "beach_us_rifelman_kitjointsanimtree",
            "objects/soldiers/us/assault",
            "objects/soldiers/beach/sp_us/sp_us_rifleman",
        ),
        s3(
            "us_infantry",
            "Us_Infantry/Us_Infantry_mesh_Mesh",
            "Us_Infantry/Us_Infantry_mesh_Mesh",
            "Us_Infantry",
            "beach_us_infantery_kitjointsanimtree",
            "objects/soldiers/us/support",
            "objects/soldiers/beach/sp_us/sp_us_smg",
        ),
        s3(
            "us_scout",
            "Us_Scout/US_Scout_Mesh",
            "Us_Scout/US_Scout_Mesh",
            "Us_Scout",
            "beach_us_scout_kitjointsanimtree",
            "objects/soldiers/us/specialist",
            "objects/soldiers/beach/sp_us/sp_us_sniper",
        ),
        s3(
            "jap_rifleman",
            "Jap_Rifleman/Jap_Rifleman_Mesh_Mesh",
            "Jap_Rifleman/Jap_Rifleman_Mesh_Mesh",
            "Jap_Rifleman",
            "beach_jap_rifleman_kitjointsanimtree",
            "objects/soldiers/ru/assault",
            "objects/soldiers/beach/sp_jp/sp_jp_rifleman",
        ),
        s3(
            "jap_infantry",
            "Jap_Infantry/Jap_Infantry_Mesh",
            "Jap_Infantry/Jap_Infantry_Mesh",
            "Jap_Infantry",
            "beach_jap_infantery_kitjointsanimtree",
            "objects/soldiers/ru/support",
            "objects/soldiers/beach/sp_jp/sp_jp_smg",
        ),
        s3(
            "jap_scout",
            "Jap_Scout/Jap_Scout_Mesh",
            "Jap_Rifleman/Jap_Rifleman_Mesh_Mesh",
            "Jap_Rifleman",
            "beach_jap_rifleman_kitjointsanimtree",
            "objects/soldiers/ru/specialist",
            "objects/soldiers/beach/sp_jp/sp_jp_rifleman",
        ),
        Soldier {
            key: "1p_us",
            mesh: format!("{B1}/Us_Infantry/1PUs_Infantry_Mesh"),
            template: format!("{B1}/Us_Infantry/1PUs_Infantry_Mesh"),
            pose: None,
            tree: None,
            kit: None,
            sp: None,
        },
        Soldier {
            key: "1p_jap",
            mesh: format!("{B1}/Jap_Rifleman/1PJap_Rifleman_Mesh"),
            template: format!("{B1}/Us_Infantry/1PUs_Infantry_Mesh"),
            pose: None,
            tree: None,
            kit: None,
            sp: None,
        },
    ]
}

/// The campaign level whose databases have DICE's soldiers.
pub const DONOR_LEVEL: &str = "sp_01";
const SP: &str = "Characters/Beach/3P/";
/// DICE's parts whose layouts ours take (`sp_01`): the soldier layout (3p, 1p) and the depth-only one.
fn layout_parts() -> [(&'static str, String); 4] {
    [
        (
            "3p",
            format!("{SP}Us_Rifelman/US_Rifleman_Mesh_lod0/lod0|backPack_geo|backPack_geoShape_hat_bag"),
        ),
        (
            "3p_zonly",
            format!("{SP}Jap_Infantry/Jap_Infantry_Mesh_lod0/Jap_Infantry_Body_geoShape_Body_ZOnly_split1"),
        ),
        (
            "1p",
            "Characters/Beach/1P/Us_Infantry/1PUs_Infantry_Mesh_lod0/body1Shape_FirstP_body".to_owned(),
        ),
        (
            "1p_zonly",
            "Characters/Beach/1P/Us_Infantry/1PUs_Infantry_Mesh_lod0/body1Shape_FirstP_body_ZOnly".to_owned(),
        ),
    ]
}
const TECHNIQUES: [&str; 2] = ["Standard", "StreamInstancingFloat"];
/// The detail coordinate (44) as a multiple of the atlas coordinate (cloth parts; heads and hands 1).
const DETAIL: f32 = 2.5;
const DETAIL_HEAD: f32 = 1.0;
const FACE_BONES: [&str; 4] = ["Jaw", "FJ_LipLowerLeft", "FJ_LipLowerRight", "FJ_Tongue"];
const HEADS: [&str; 3] = ["head", "face", "eyeball"];
/// A material's donors (leaf names of DICE's `sp_01` entries), in order.
const DONORS: &[(&str, &[&str])] = &[
    ("US_rifleman_main", &["US_rifleman_main", "US_scout_main"]),
    ("US_infantry_main", &["US_infantry_main", "US_scout_main"]),
    ("US_scout_main", &["US_scout_main"]),
    ("Rifleman_head", &["Rifleman_head", "scout_head"]),
    ("US_infantry_head", &["US_infantry_head", "Rifleman_head", "scout_head"]),
    ("scout_head", &["scout_head"]),
    ("US_Rifleman_hat_bag", &["US_Rifleman_hat_bag"]),
    ("US_infantry_hair", &["US_infantry_hair"]),
    (
        "Eyeball",
        &[
            "US_Rifleman_Eyes",
            "US_Scout_Eyes",
            "Jap_Rifleman_Eyes",
            "Jap_infantry_Eyes",
        ],
    ),
    ("Jap_Eyeball", &["Jap_Rifleman_Eyes", "Jap_infantry_Eyes"]),
    ("Jap_Rifleman_Body", &["Jap_Rifleman_Body"]),
    ("Jap_infantry_body", &["Jap_infantry_body", "Jap_Rifleman_Body"]),
    ("Jap_Scout_Body", &["Jap_Rifleman_Body"]),
    ("Jap_Rifleman_Face", &["Jap_Rifleman_Face"]),
    ("Jap_Infantry_head", &["Jap_Infantry_head", "Jap_Rifleman_Face"]),
    ("jap_scout_face", &["Jap_Rifleman_Face"]),
    ("jap_hat_shader", &["jap_hat_shader"]),
    ("jap_scout_headband", &["jap_hat_shader"]),
    ("Leaf", &["US_infantry_hair"]),
    ("leaf2", &["US_infantry_hair"]),
    ("US_1P_Shader", &["1p:US_infantry_main"]),
    ("JAP_1P_Shader", &["1p:US_infantry_main"]),
    ("nambu_pistol_main", &["1p:US_infantry_hands"]),
];
/// The flat maps a role BF1943 lacks takes: (role, name, BGRA).
pub(super) const FLAT: [(&str, &str, [u8; 4]); 3] = [
    (
        "normal",
        "Characters/WW2/Shared/Textures/Flat_Normal",
        [255, 128, 128, 128],
    ),
    ("spec", "Characters/WW2/Shared/Textures/Flat_Spec", [24, 24, 24, 255]),
    ("ao", "Characters/WW2/Shared/Textures/Flat_White", [255, 255, 255, 255]),
];

pub(super) fn perr(e: impl std::fmt::Display) -> Bf1943Error {
    Bf1943Error::Pipeline(e.to_string())
}

fn re(p: &str) -> Result<Regex, Bf1943Error> {
    Regex::new(p).map_err(perr)
}

pub(super) fn latin(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

fn to_latin(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()
}

fn leaf(n: &str) -> &str {
    n.rsplit('/').next().unwrap_or(n)
}

static ROLE_N: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(_normal|_nm|_n)$").ok());
static ROLE_S: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(_spec|_s|_gm)$").ok());
static ROLE_AO: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(_ao|occlusion)$").ok());
static ROLE_C: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(_color|_diffuse|_d|_c)$").ok());

fn hit(r: &LazyLock<Option<Regex>>, s: &str) -> bool {
    r.as_ref().is_some_and(|r| r.is_match(s))
}

/// A soldier texture's role: color / normal / spec / ao, or none (detail, dirt, camo, masks, sky: not swapped).
pub(super) fn role(name: &str) -> Option<&'static str> {
    let low = name.to_lowercase();
    let b = leaf(&low);
    if b.contains("detail")
        || b.contains("dirtmap")
        || b.contains("camo")
        || b.contains("mask")
        || low.starts_with("textures/sky/")
        || low.starts_with("textures/masks/")
        || b.contains("envmap")
        || b.contains("skin_color")
        || b.starts_with("metalpaint")
        || b.ends_with("refocclusion")
    {
        return None;
    }
    if hit(&ROLE_N, b) {
        return Some("normal");
    }
    if hit(&ROLE_S, b) {
        return Some("spec");
    }
    if hit(&ROLE_AO, b) {
        return Some("ao");
    }
    if hit(&ROLE_C, b) || ["knitted_grey_01", "eyeball_01", "eyeline_01", "teethtongue_01"].contains(&b) {
        return Some("color");
    }
    None
}

/// `Characters/Beach/...` -> `Characters/WW2/...`; other names as they are.
pub(super) fn new_name(n: &str) -> String {
    let pre = "characters/beach/";
    if n.to_lowercase().starts_with(pre) {
        format!("Characters/WW2/{}", &n[pre.len()..])
    } else {
        n.to_owned()
    }
}

/// A converted BF1943 texture's name: `new_name`, in a `Textures` folder.
pub(super) fn texture_name(n: &str) -> String {
    if !n.to_lowercase().starts_with("characters/beach/") {
        return n.to_owned();
    }
    let n = new_name(n);
    if n.to_lowercase().contains("/textures/") {
        return n;
    }
    match n.rsplit_once('/') {
        Some((a, b)) => format!("{a}/Textures/{b}"),
        None => n,
    }
}

/// A 4 x 4 B8G8R8A8 texture (format 9) with its mips (`wake_shaders.flat_textures`).
fn flat_texture(bgra: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [3u32, 0, 9, 0, 4, 4, 0, 3] {
        out.extend(v.to_le_bytes());
    }
    for v in [64u32, 16, 4].into_iter().chain([0; 12]) {
        out.extend(v.to_le_bytes());
    }
    for n in [16, 4, 1] {
        for _ in 0..n {
            out.extend(bgra);
        }
    }
    out
}

static NAME: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<field name="Name">([^<]+)</field>"#).ok());
static PRIMARY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"primaryInstance="([^"]+)""#).ok());

fn cap(r: &LazyLock<Option<Regex>>, x: &str, what: &str) -> Result<String, Bf1943Error> {
    r.as_ref()
        .and_then(|r| r.captures(x))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_owned())
        .ok_or_else(|| perr(format!("{what}: no match")))
}

/// `ref_of(path)`: a partition's reference text (its name and primary instance, lower case).
fn ref_of(data: &[u8], what: &str) -> Result<String, Bf1943Error> {
    let x = xml(data, what)?;
    Ok(format!(
        "{}/{}",
        cap(&NAME, &x, what)?.to_lowercase(),
        cap(&PRIMARY, &x, what)?.to_lowercase()
    ))
}

// ------------------------------------------------------------------------------------------------ skeleton, helmets

/// A 4 x 4 matrix, rows.
type M4 = [[f64; 4]; 4];

fn eye4() -> M4 {
    std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1.0 } else { 0.0 }))
}

/// `a @ b` of 4 x 4 matrices as `OpenBLAS` `dgemm` computes it on the oracle machine: an FMA chain from `a0 * b0`.
#[allow(clippy::indexing_slicing, reason = "fixed 4x4 arrays")]
fn mm4(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let mut r = a[i][0] * b[0][j];
            for k in 1..4 {
                r = a[i][k].mul_add(b[k][j], r);
            }
            r
        })
    })
}

/// `np.linalg.inv(m)` of a 4 x 4 matrix: LU with partial pivoting, then the solve against the identity.
#[allow(clippy::indexing_slicing, clippy::needless_range_loop, reason = "fixed 4x4 arrays")]
fn inv4(m: &M4) -> M4 {
    let mut a = *m;
    let mut piv = [0usize, 1, 2, 3];
    for j in 0..4 {
        let mut p = j;
        for i in j + 1..4 {
            if a[i][j].abs() > a[p][j].abs() {
                p = i;
            }
        }
        a.swap(j, p);
        piv.swap(j, p);
        let r = 1.0 / a[j][j];
        for i in j + 1..4 {
            a[i][j] *= r;
        }
        for i in j + 1..4 {
            for k in j + 1..4 {
                a[i][k] -= a[i][j] * a[j][k];
            }
        }
    }
    let mut x: M4 = std::array::from_fn(|i| std::array::from_fn(|c| if piv[i] == c { 1.0 } else { 0.0 }));
    for c in 0..4 {
        for i in 0..4 {
            for k in 0..i {
                x[i][c] -= a[i][k] * x[k][c];
            }
        }
        for i in (0..4).rev() {
            for k in i + 1..4 {
                x[i][c] -= a[i][k] * x[k][c];
            }
            x[i][c] *= 1.0 / a[i][i];
        }
    }
    x
}

type Tracks = HashMap<String, (Option<Vec<f64>>, Option<Vec<f64>>)>;

/// BF1943's skeleton and a soldier's kit pose (`Kit`).
struct Kit {
    bf: Skeleton,
    bc: Vec<String>,
    influence: HashSet<String>,
}

static INFLUENCE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"<field name="BoneName">([^<]+)</field>\s*<field name="Weight">([^<]+)<"#).ok());

impl Kit {
    fn new(ctx: &Ctx<'_>) -> Result<Self, Bf1943Error> {
        let bf = Skeleton::of(&ctx.src.data(SOLDIER)?)?;
        let bc = x360_frostbite::granny::convert::bone_names(&ctx.stock(SOLDIER)?).map_err(|e| perr(e.0))?;
        let x = xml(&ctx.src.data("characters/influencemaps/kitjoints.dbx")?, "kitjoints")?;
        let mut influence = HashSet::new();
        if let Some(r) = INFLUENCE.as_ref() {
            for c in r.captures_iter(&x) {
                if c[2].trim().parse::<f64>().map_err(perr)? != 0.0 {
                    influence.insert(c[1].to_owned());
                }
            }
        }
        Ok(Self { bf, bc, influence })
    }

    fn world(&self, tracks: &Tracks) -> Vec<M4> {
        let mut out: Vec<M4> = Vec::with_capacity(self.bf.len());
        for i in 0..self.bf.len() {
            let Some((p0, o0, parent)) = self.bf.rest(i) else {
                continue;
            };
            let mut p = p0;
            let mut o = o0.to_vec();
            if let Some((tp, to)) = self.bf.name(i).and_then(|n| tracks.get(n)) {
                if let Some(tp) = tp {
                    p = [
                        tp.first().copied().unwrap_or(0.0),
                        tp.get(1).copied().unwrap_or(0.0),
                        tp.get(2).copied().unwrap_or(0.0),
                    ];
                }
                if let Some(to) = to {
                    o.clone_from(to);
                }
            }
            let r = quat_matrix(&o);
            let mut m = eye4();
            for (row, (rr, pv)) in m.iter_mut().zip(r.iter().zip(p)) {
                row[..3].copy_from_slice(rr);
                row[3] = pv;
            }
            let m = match usize::try_from(parent).ok().and_then(|k| out.get(k)) {
                Some(pm) => mm4(pm, &m),
                None => m,
            };
            out.push(m);
        }
        out
    }

    fn pose_tracks(src: &super::Src, pose_res: &str) -> Result<Tracks, Bf1943Error> {
        let mut res = Tracks::new();
        for t in anims::tracks(&src.data(pose_res)?, pose_res, true)? {
            res.insert(
                t.name,
                (
                    t.position.first().map(|k| k.1.clone()),
                    t.orientation.first().map(|k| k.1.clone()),
                ),
            );
        }
        Ok(res)
    }

    /// {BFBC2 bone index: bind -> pose} with the tracks of the influence map.
    fn skin(&self, tracks: &Tracks) -> HashMap<usize, M4> {
        let bind = self.world(&Tracks::new());
        let kept: Tracks = tracks
            .iter()
            .filter(|(k, _)| self.influence.contains(*k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let posed = self.world(&kept);
        let mut by: HashMap<&str, M4> = HashMap::new();
        for (i, (b, p)) in bind.iter().zip(&posed).enumerate() {
            if let Some(n) = self.bf.name(i) {
                by.insert(n, mm4(p, &inv4(b)));
            }
        }
        self.bc
            .iter()
            .enumerate()
            .filter_map(|(i, n)| by.get(n.as_str()).map(|m| (i, *m)))
            .collect()
    }
}

/// A block column: float32 values or bytes, `comps` a row.
#[derive(Clone)]
enum Col {
    F(Vec<f32>),
    U(Vec<u8>),
}

struct Cols {
    comps: Vec<usize>,
    v: Vec<Col>,
}

impl Cols {
    fn of(blk: &Block) -> Self {
        let mut comps = Vec::new();
        let mut v = Vec::new();
        for (kind, c, data) in &blk.cols {
            comps.push(*c);
            v.push(if *kind == ColKind::U8 {
                Col::U(data.clone())
            } else {
                Col::F(data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect())
            });
        }
        Self { comps, v }
    }

    fn f(&self, k: usize, what: &str) -> Result<(&[f32], usize), Bf1943Error> {
        match (self.v.get(k), self.comps.get(k)) {
            (Some(Col::F(v)), Some(c)) => Ok((v, *c)),
            _ => fail(format!("{what}: column {k} is not a float column")),
        }
    }

    fn f_mut(&mut self, k: usize, what: &str) -> Result<(&mut Vec<f32>, usize), Bf1943Error> {
        match (self.v.get_mut(k), self.comps.get(k)) {
            (Some(Col::F(v)), Some(c)) => Ok((v, *c)),
            _ => fail(format!("{what}: column {k} is not a float column")),
        }
    }

    fn u(&self, k: usize, what: &str) -> Result<&[u8], Bf1943Error> {
        match (self.v.get(k), self.comps.get(k)) {
            (Some(Col::U(v)), Some(4)) => Ok(v),
            _ => fail(format!("{what}: column {k} is not a 4-byte column")),
        }
    }

    /// `cols[k].astype(dt)` per element, as bytes.
    fn packed(&self, en: &[Element]) -> Result<Vec<Vec<u8>>, Bf1943Error> {
        let mut out = Vec::with_capacity(en.len());
        for (col, e) in self.v.iter().zip(en) {
            let Some((dk, _)) = meshconv::pc_dtype(e.0) else {
                return fail(format!("element format {:#04x}", e.0));
            };
            out.push(match (col, dk) {
                (Col::U(v), ColKind::U8) => v.clone(),
                (Col::F(v), ColKind::F32) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
                (Col::F(v), ColKind::F16) => v
                    .iter()
                    .flat_map(|x| x360_frostbite::mesh::f32_to_f16(*x).to_le_bytes())
                    .collect(),
                _ => return fail("a byte column in a float element (or the reverse)"),
            });
        }
        Ok(out)
    }
}

/// What a LOD's edit reads.
struct EditCtx<'a> {
    lod: usize,
    kinds: &'a [((usize, String), String)],
    lays: &'a HashMap<&'static str, Vec<u8>>,
    first: bool,
    mats: &'a [String],
    names: &'a [String],
    kit: Option<&'a (HashMap<usize, M4>, Vec<usize>)>,
    head: u16,
    face: &'a HashSet<u16>,
}

fn kind_of<'k>(kinds: &'k [((usize, String), String)], lod: usize, part: &str) -> Option<&'k str> {
    kinds
        .iter()
        .find(|((l, p), _)| *l == lod && p == part)
        .map(|(_, k)| k.as_str())
}

/// `edit(parts, cols)` of `port_mesh`: the texture coordinates, then the helmets' bake. Returns the vertices baked.
#[allow(clippy::too_many_lines, reason = "port_mesh's edit and bake_helmets, step for step")]
fn edit_block(m: &mut MeshHeader, members: &[usize], cols: &mut Cols, e: &EditCtx<'_>) -> Result<usize, Bf1943Error> {
    let first_part = latin(&m.parts[members[0]].name);
    let Some(k) = kind_of(e.kinds, e.lod, &first_part) else {
        return fail(format!("{first_part}: KeyError (its layout kind)"));
    };
    let Some((els, _)) = e.lays.get(k).and_then(|l| meshconv::elements(l)) else {
        return fail(format!("{k}: a layout the reader does not read"));
    };
    let what = first_part.as_str();
    if !k.ends_with("zonly") {
        let mut at0: HashMap<u8, usize> = HashMap::new();
        for (j, &(_, u, off, _)) in els.iter().enumerate() {
            if u == 0 {
                at0.insert(off, j);
            }
        }
        let col = |o: u8| {
            at0.get(&o)
                .copied()
                .ok_or_else(|| perr(format!("{what}: KeyError {o}")))
        };
        let (c40, c44, c48) = (col(40)?, col(44)?, col(48)?);
        let (uv, cu) = cols.f(c40, what)?;
        let uv = uv.to_vec();
        let (second, _) = cols.f(c44, what)?;
        let second = second.to_vec();
        let i0 = e.names.iter().position(|n| *n == first_part);
        let mat = i0
            .and_then(|i| e.mats.get(i))
            .map_or_else(String::new, |s| s.to_lowercase());
        let scale = if HEADS.iter().any(|h| leaf(&mat).contains(h)) {
            DETAIL_HEAD
        } else {
            DETAIL
        };
        {
            let (d, c) = cols.f_mut(c44, what)?;
            if c != cu {
                return fail(format!("{what}: coordinates of {cu} and {c} components"));
            }
            for (x, u) in d.iter_mut().zip(&uv) {
                *x = u * scale;
            }
        }
        {
            let (d, c) = cols.f_mut(c48, what)?;
            if c != cu {
                return fail(format!("{what}: coordinates of {cu} and {c} components"));
            }
            let from = if e.first && second.iter().any(|x| *x != 0.0) {
                &second
            } else {
                &uv
            };
            d.copy_from_slice(from);
        }
        if let Some(&c52) = at0.get(&52) {
            let (d, _) = cols.f_mut(c52, what)?;
            d.fill(0.0);
        }
        let c16 = col(16)?;
        let (d, c) = cols.f_mut(c16, what)?;
        if c != 4 {
            return fail(format!("{what}: a grey value of {c} components"));
        }
        for row in d.as_chunks_mut::<4>().0 {
            row.copy_from_slice(&[0.0, 0.0, 0.0, 1.0]);
        }
    }
    let Some((skin, kitj)) = e.kit else { return Ok(0) };
    bake_helmets(m, members, cols, &els, skin, kitj, e.head, e.face)
}

/// `bake_helmets`: the block's vertices weighted to a face bone placed where the kit pose puts them, their face-bone
/// weight moved to Head (added to the parts' palette when it lacks it). Returns the vertices changed.
#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    reason = "bake_helmets, step for step; casts as NumPy's astype"
)]
fn bake_helmets(
    m: &mut MeshHeader,
    members: &[usize],
    cols: &mut Cols,
    els: &[Element],
    skin: &HashMap<usize, M4>,
    kitj: &[usize],
    head: u16,
    face: &HashSet<u16>,
) -> Result<usize, Bf1943Error> {
    let name = latin(&m.parts[members[0]].name);
    let pal = m.parts[members[0]].bones.clone();
    if members.iter().skip(1).any(|&i| m.parts[i].bones != pal) {
        return fail(format!("{name}: one block of vertices, different bone palettes"));
    }
    let mut use_: HashMap<u8, usize> = HashMap::new();
    for (k, &(_, u, _, s)) in els.iter().enumerate() {
        if s == 0 && (1..=6).contains(&u) {
            use_.insert(u, k);
        }
    }
    let get = |u: u8| {
        use_.get(&u)
            .copied()
            .ok_or_else(|| perr(format!("{name}: KeyError {u}")))
    };
    let (cp, ci, cw) = (get(1)?, get(2)?, get(3)?);
    let bi = cols.u(ci, &name)?.to_vec();
    let bw = cols.u(cw, &name)?.to_vec();
    let n = bi.len() / 4;
    if pal.is_empty() {
        return fail(format!("{name}: an empty bone palette"));
    }
    let bones: Vec<u16> = bi.iter().map(|&b| pal[usize::from(b).min(pal.len() - 1)]).collect();
    let hits: Vec<usize> = (0..n)
        .filter(|&v| (0..4).any(|k| face.contains(&bones[4 * v + k]) && bw[4 * v + k] > 0))
        .collect();
    if hits.is_empty() {
        return Ok(0);
    }
    if hits
        .iter()
        .any(|&v| (0..4).any(|k| kitj.contains(&usize::from(bones[4 * v + k])) && bw[4 * v + k] > 0))
    {
        return fail(format!("{name}: a vertex weighted to a face bone and a kit joint"));
    }
    if !pal.contains(&head) {
        for &i in members {
            m.parts[i].bones.push(head);
        }
    }
    let pal = &m.parts[members[0]].bones;
    let hslot = pal.iter().position(|b| *b == head).unwrap_or(0) as u8;
    let eye = eye4();
    let mut mats: Vec<M4> = Vec::with_capacity(hits.len());
    for &v in &hits {
        let mut mm = [[0.0f64; 4]; 4];
        for k in 0..4 {
            let b = bones[4 * v + k];
            let w = f64::from(bw[4 * v + k]) / 255.0;
            let mk = if face.contains(&b) {
                skin.get(&usize::from(b)).unwrap_or(&eye)
            } else {
                &eye
            };
            for (r, rk) in mm.iter_mut().zip(mk) {
                for (x, y) in r.iter_mut().zip(rk) {
                    *x += w * y;
                }
            }
        }
        mats.push(mm);
    }
    let ein = |mm: &M4, p: [f64; 3]| -> [f64; 3] {
        std::array::from_fn(|i| (mm[i][0] * p[0] + mm[i][2] * p[2]) + mm[i][1] * p[1])
    };
    {
        let (pos, c) = cols.f_mut(cp, &name)?;
        for (&v, mm) in hits.iter().zip(&mats) {
            let p = [
                f64::from(pos[c * v]),
                f64::from(pos[c * v + 1]),
                f64::from(pos[c * v + 2]),
            ];
            let r = ein(mm, p);
            for i in 0..3 {
                pos[c * v + i] = (r[i] + mm[i][3]) as f32;
            }
        }
    }
    for u in [4u8, 5, 6] {
        let Some(&k) = use_.get(&u) else { continue };
        let (col, c) = cols.f_mut(k, &name)?;
        for (&v, mm) in hits.iter().zip(&mats) {
            let p = [
                f64::from(col[c * v]),
                f64::from(col[c * v + 1]),
                f64::from(col[c * v + 2]),
            ];
            let r = ein(mm, p);
            let nr = ((r[0] * r[0] + r[1] * r[1]) + r[2] * r[2]).sqrt().max(1e-9);
            for i in 0..3 {
                col[c * v + i] = (r[i] / nr) as f32;
            }
        }
    }
    let mut ni = bi;
    let mut nw = bw;
    for &v in &hits {
        let b = &bones[4 * v..4 * v + 4];
        let w: Vec<i64> = nw[4 * v..4 * v + 4].iter().map(|&x| i64::from(x)).collect();
        let is_face = |k: usize| face.contains(&b[k]) && w[k] > 0;
        let fw: i64 = (0..4).filter(|&k| is_face(k)).map(|k| w[k]).sum();
        let slots: Vec<usize> = (0..4).filter(|&k| w[k] > 0 && b[k] == head).collect();
        let free = match slots.first() {
            Some(&s) => s,
            None => (0..4).find(|&k| is_face(k)).unwrap_or(0),
        };
        let mut w2 = w.clone();
        for (k, x) in w2.iter_mut().enumerate() {
            if is_face(k) {
                *x = 0;
            }
        }
        ni[4 * v + free] = hslot;
        w2[free] += fw;
        for k in 0..4 {
            nw[4 * v + k] = w2[k] as u8;
        }
    }
    cols.v[ci] = Col::U(ni);
    cols.v[cw] = Col::U(nw);
    Ok(hits.len())
}

/// `mesh.relayout(b, old, new, edit)` with the soldiers' edit. Returns the bytes and the vertices baked.
fn relayout_edited(
    b: &[u8],
    old: &[Vec<u8>],
    new: &[Vec<u8>],
    e: &EditCtx<'_>,
) -> Result<(Vec<u8>, usize), Bf1943Error> {
    let o: Vec<&[u8]> = old.iter().map(Vec::as_slice).collect();
    let n: Vec<&[u8]> = new.iter().map(Vec::as_slice).collect();
    let (mut m, blocks, tail) = meshconv::relayout_blocks(b, &o, &n).map_err(|r| perr(format!("relayout: {r:?}")))?;
    let mut done = Vec::with_capacity(blocks.len());
    let mut baked = 0;
    for blk in blocks {
        let mut cols = Cols::of(&blk);
        baked += edit_block(&mut m, &blk.members, &mut cols, e)?;
        let packed = cols.packed(&blk.en)?;
        let refs: Vec<&[u8]> = packed.iter().map(Vec::as_slice).collect();
        let Some(rows) = meshconv::block_rows(blk.n, blk.sn, &blk.en, &refs) else {
            return fail("relayout: an edited column of another size");
        };
        done.push((blk, rows));
    }
    if let Some(t) = tail {
        return fail(format!("relayout: {t:?}"));
    }
    let out = meshconv::relayout_finish(b, m, &n, &done).map_err(|r| perr(format!("relayout: {r:?}")))?;
    Ok((out, baked))
}

// ------------------------------------------------------------------------------------------------ the build

/// One ported soldier mesh.
struct Plan {
    mesh: String,
    source: String,
    kinds: Vec<((usize, String), String)>,
    lods: usize,
    materials: Vec<String>,
    renamed: Vec<(String, String)>,
}

fn parse_set(b: &[u8], big: bool, what: &str) -> Result<meshdata::MeshSet, Bf1943Error> {
    meshdata::parse_set(b, Kind::Skinned, big, None).map_err(|e| perr(format!("{what}: {e:?}")))
}

/// `port_mesh`: the port, the relaid LODs, the kinds and the vertices baked.
#[allow(clippy::too_many_lines, reason = "port_mesh, step for step")]
fn port_mesh(
    ctx: &Ctx<'_>,
    port: &mut Porter<'_>,
    s: &Soldier,
    lays: &HashMap<&'static str, Vec<u8>>,
    kit: &Kit,
) -> Result<(x360_frostbite_shaders::meshport::Ported, Vec<Vec<u8>>, Plan, usize), Bf1943Error> {
    let Some(e) = ctx.src.entry(&format!("{}.res", s.mesh.to_lowercase())) else {
        return fail(format!("{}: KeyError", s.mesh));
    };
    let real = e
        .name
        .get(..e.name.len().saturating_sub(4))
        .unwrap_or_default()
        .to_owned();
    let bs = parse_set(&ctx.src.data(&format!("{}.res", real.to_lowercase()))?, true, &real)?;
    let materials: HashSet<String> = bs
        .lods
        .iter()
        .flat_map(|l| l.sets.iter().flat_map(|(_, shs)| shs.iter().map(|x| latin(x))))
        .collect();
    let rename = |n: &str| -> String {
        let out = new_name(n);
        if materials.contains(n)
            && !out.to_lowercase().contains("/shaders/")
            && let Some((a, b)) = out.rsplit_once('/')
        {
            return format!("{a}/Shaders/{b}");
        }
        out
    };
    let r = port
        .port_renamed(&real, false, &[], Some(&rename))
        .map_err(|e| perr(format!("{real}: {e}")))?;
    let first = s.key.starts_with("1p");
    let k_skin = match s.pose {
        Some(p) => {
            let low = p.to_lowercase();
            let tracks = Kit::pose_tracks(ctx.src, &format!("characters/beach/3p/{low}/{low}_skeletonpose.res"))?;
            let kitj: Vec<usize> = kit
                .bc
                .iter()
                .enumerate()
                .filter(|(_, n)| n.starts_with("kitJoint"))
                .map(|(i, _)| i)
                .collect();
            Some((kit.skin(&tracks), kitj))
        }
        None => None,
    };
    let idx = |n: &str| -> Result<u16, Bf1943Error> {
        kit.bc
            .iter()
            .position(|b| b == n)
            .and_then(|i| u16::try_from(i).ok())
            .ok_or_else(|| perr(format!("ValueError: {n} is not in list")))
    };
    let head = idx("Head")?;
    let face: HashSet<u16> = FACE_BONES.iter().map(|n| idx(n)).collect::<Result<_, _>>()?;
    let set = parse_set(&r.meshset, false, &real)?;
    let mut kinds: Vec<((usize, String), String)> = Vec::new();
    let mut lods = Vec::new();
    let mut baked = 0;
    for (lod, b) in r.lods.iter().enumerate() {
        let m = meshdata::parse_mesh(b, false).map_err(|e| perr(format!("{real}: {e:?}")))?;
        let names: Vec<String> = m.parts.iter().map(|p| latin(&p.name)).collect();
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for (i, pn) in names.iter().enumerate() {
            let zonly = pn.to_lowercase().contains("_zonly");
            let kind: &'static str = match (first, zonly) {
                (true, false) => "1p",
                (true, true) => "1p_zonly",
                (false, false) => "3p",
                (false, true) => "3p_zonly",
            };
            match kinds.iter_mut().find(|((l, p), _)| *l == lod && p == pn) {
                Some(slot) => kind.clone_into(&mut slot.1),
                None => kinds.push(((lod, pn.clone()), kind.to_owned())),
            }
            old.push(
                r.pc_layouts
                    .get(lod)
                    .and_then(|v| v.get(i))
                    .cloned()
                    .ok_or_else(|| perr("IndexError: pc_layouts"))?,
            );
            new.push(lays.get(kind).cloned().unwrap_or_default());
        }
        let mats: Vec<String> = set
            .lods
            .get(lod)
            .and_then(|l| l.sets.first())
            .map_or_else(Vec::new, |(_, shs)| shs.iter().map(|x| latin(x)).collect());
        let ec = EditCtx {
            lod,
            kinds: &kinds,
            lays,
            first,
            mats: &mats,
            names: &names,
            kit: k_skin.as_ref(),
            head,
            face: &face,
        };
        let (data, n) = relayout_edited(b, &old, &new, &ec)?;
        lods.push(data);
        baked += n;
    }
    let plan = Plan {
        mesh: r.meshset_name.clone(),
        source: real.clone(),
        kinds,
        lods: lods.len(),
        materials: r.materials.clone(),
        renamed: r.renamed.clone(),
    };
    Ok((r, lods, plan, baked))
}

/// The `level-00.fbrb` of a stock level (Package over Dist).
pub(super) fn level_bundle(game: &Path, lv: &str) -> Option<String> {
    let mut hit = None;
    for top in [
        game.join("Dist").join("win32").join("levels"),
        game.join("Package").join("levels"),
    ] {
        let Ok(rd) = std::fs::read_dir(&top) else { continue };
        for e in rd.flatten() {
            let p = e.path().join("level-00.fbrb");
            if e.file_name().to_string_lossy().to_lowercase() == lv && p.is_file() {
                hit = Some(p.to_string_lossy().into_owned());
            }
        }
    }
    hit
}

/// `shaderdb.load('level:<lv>', dx)`'s bytes.
pub(super) fn level_db_bytes(game: &Path, lv: &str, dx: u32) -> Result<Vec<u8>, Bf1943Error> {
    use x360_frostbite::fbrb;
    let Some(bundle) = level_bundle(game, lv) else {
        return fail(format!(
            "unknown level {lv}: the game copy has no levels\\{lv}\\level-00.fbrb"
        ));
    };
    let h = fbrb::entries_path(&bundle).map_err(|e| perr(format!("{bundle}: {e}")))?;
    let dbs: Vec<(String, String)> = h
        .entries
        .iter()
        .filter(|e| e.type_name.ends_with("ShaderDatabase") && !e.is_deleted())
        .map(|e| (e.name.clone(), e.type_name.clone()))
        .collect();
    let name = shaderdb::open::pick_database(&bundle, &dbs, dx, None, lv)
        .ok_or_else(|| perr("pick_database"))?
        .map_err(perr)?;
    fbrb::read_path_uncached(&bundle, &[name.as_str()])
        .map_err(|e| perr(format!("{bundle}: {e}")))?
        .into_iter()
        .next()
        .ok_or_else(|| perr(format!("{bundle}: {name} not read")))
}

/// A texture reference: (sampler, cube, name).
pub(super) type TexRef = (u8, u8, String);

/// `S.entry_textures(db, names)`: {entry: its programs' textures (both blocks), each once, sorted}.
fn entry_textures(db: &ShaderDb<'_>, only: Option<&str>) -> Vec<(String, Vec<TexRef>)> {
    let be = db.big_endian;
    let progs = shaderdb::merge::entry_programs(db);
    let mut out = Vec::new();
    for e in &db.entries {
        let name = latin(&e.name);
        if only.is_some_and(|o| o != name) {
            continue;
        }
        let mut found: BTreeSet<TexRef> = BTreeSet::new();
        for &i in progs.get(e.guid).copied().unwrap_or_default() {
            let Some(p) = db.programs.get(usize::from(i)) else {
                continue;
            };
            let Some(r) = shaderdb::query::program_refs(p, be) else {
                continue;
            };
            for k in [r[2], r[3]] {
                let Some(b) = db.params.get(k as usize) else { continue };
                for t in shaderdb::query::block_textures(b, be) {
                    found.insert((t.sampler, t.cube, latin(t.name)));
                }
            }
        }
        out.push((name, found.into_iter().collect()));
    }
    out
}

/// `{sampler: name}` of a list (a later texture of a sampler wins, the sampler's first place kept).
pub(super) fn by_sampler(refs: &[TexRef]) -> Vec<(u8, String)> {
    let mut out: Vec<(u8, String)> = Vec::new();
    for (s, _, n) in refs {
        match out.iter_mut().find(|(k, _)| k == s) {
            Some(slot) => slot.1.clone_from(n),
            None => out.push((*s, n.clone())),
        }
    }
    out
}

/// `part_skinning(b)`: {part: (fa, single-bone)} of a relaid soldier LOD (weights at 12).
fn part_skinning(b: &[u8]) -> Result<Vec<(String, (u8, bool))>, Bf1943Error> {
    let m = meshdata::parse_mesh(b, false).map_err(|e| perr(format!("{e:?}")))?;
    let mut out: Vec<(String, (u8, bool))> = Vec::new();
    for p in &m.parts {
        let stride = usize::from(p.bytes[0]);
        let start = m.data + p.counts[3] as usize;
        let n = p.counts[1] as usize;
        let Some(v) = b.get(start..start + n * stride) else {
            return fail("part_skinning: vertices past the end");
        };
        let single = stride >= 16
            && v.chunks_exact(stride.max(1))
                .all(|r| r[12] == 255 && r[13] == 0 && r[14] == 0 && r[15] == 0);
        let name = latin(&p.name);
        let val = (p.bytes[2], single || n == 0);
        match out.iter_mut().find(|(k, _)| *k == name) {
            Some(slot) => slot.1 = val,
            None => out.push((name, val)),
        }
    }
    Ok(out)
}

/// `skinning.set_part_fa(b, names, fa)`.
fn set_part_fa(b: &[u8], names: &BTreeSet<String>, fa: u8) -> Result<Vec<u8>, Bf1943Error> {
    let mut out = b.to_vec();
    let mut p = 7usize;
    let mut seen = BTreeSet::new();
    let count = b.get(6).copied().unwrap_or(0);
    for _ in 0..count {
        let Some(e) = b.get(p..).and_then(|r| r.iter().position(|&c| c == 0)).map(|k| k + p) else {
            return fail("set_part_fa: a name without its end");
        };
        let name = latin(&b[p..e]);
        p = e + 1 + 16;
        if names.contains(&name) {
            if let Some(x) = out.get_mut(p + 2) {
                *x = fa;
            }
            seen.insert(name);
        }
        p += 4;
        let n = b
            .get(p..p + 2)
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .ok_or_else(|| perr("set_part_fa: cut short"))?;
        p += 2 + 2 * usize::from(n);
    }
    if seen != *names {
        return fail(format!(
            "set_part_fa: no part {:?}",
            names.difference(&seen).collect::<Vec<_>>()
        ));
    }
    Ok(out)
}

/// A soldier's `summary` record.
#[derive(Default)]
struct Summary {
    mesh: String,
    lod_bones: Vec<Vec<String>>,
    reference: String,
    pose: Option<(String, String, String, Vec<String>, Vec<String>, String)>,
}

/// `shader_list`: the clone list's entries and parts; the BF1943 textures used are added to `textures`.
#[allow(clippy::too_many_lines, reason = "shader_list, step for step")]
fn shader_list(
    game: &Path,
    plans: &[(&Soldier, Plan)],
    bf_tex: &[(String, Vec<(u8, String)>)],
    textures: &mut BTreeSet<String>,
    out: &mut Out,
) -> Result<(PyJson, PyJson), Bf1943Error> {
    let datas: Vec<(u32, Vec<u8>)> = [9u32, 10, 11]
        .iter()
        .map(|&dx| level_db_bytes(game, DONOR_LEVEL, dx).map(|d| (dx, d)))
        .collect::<Result<_, _>>()?;
    let dbs: Vec<(u32, ShaderDb<'_>)> = datas
        .iter()
        .map(|(dx, d)| {
            shaderdb::parse(d, if *dx == 11 { 10 } else { *dx }, shaderdb::is_big_endian(d))
                .map(|db| (*dx, db))
                .map_err(|e| perr(format!("{DONOR_LEVEL} Dx{dx}: {e:?}")))
        })
        .collect::<Result<_, _>>()?;
    let Some((_, db9)) = dbs.first() else {
        return fail("no Dx9 database");
    };
    let names: BTreeSet<String> = db9.entries.iter().map(|e| latin(&e.name)).collect();
    let lparts = layout_parts();
    let mut lay_guid: HashMap<(u32, &str, &str), Vec<u8>> = HashMap::new();
    for (dx, db) in &dbs {
        let dp: HashMap<String, &[u8]> = db.parts.iter().map(|p| (latin(&p.name), p.guid)).collect();
        for (kind, part) in &lparts {
            for t in TECHNIQUES {
                let Some(g) = dp.get(&format!("{part}/{t}")) else {
                    return fail(format!("Dx{dx}: {part}/{t} is not in {DONOR_LEVEL}"));
                };
                lay_guid.insert((*dx, kind, t), g.to_vec());
            }
        }
    }
    // each entry's programs: layout -> the skinning kinds compiled for it (key byte 0x33)
    let mut progs: HashMap<u32, HashMap<String, HashMap<Vec<u8>, BTreeSet<u8>>>> = HashMap::new();
    for (dx, db) in &dbs {
        let ep = shaderdb::merge::entry_programs(db);
        let mut per = HashMap::new();
        for e in &db.entries {
            let mut d: HashMap<Vec<u8>, BTreeSet<u8>> = HashMap::new();
            for &i in ep.get(e.guid).copied().unwrap_or_default() {
                let Some(key) = db.keys.get(usize::from(i)) else {
                    continue;
                };
                let (Some(g), Some(&kb)) = (key.get(32..48), key.get(0x33)) else {
                    continue;
                };
                d.entry(g.to_vec()).or_default().insert(kb);
            }
            per.insert(latin(&e.name), d);
        }
        progs.insert(*dx, per);
    }
    let empty: BTreeSet<u8> = BTreeSet::new();
    let kinds_of = |dx: u32, donor: &str, kind: &str, t: &str| -> &BTreeSet<u8> {
        lay_guid
            .get(&(dx, kind, t))
            .and_then(|g| progs.get(&dx).and_then(|p| p.get(donor)).and_then(|d| d.get(g)))
            .unwrap_or(&empty)
    };
    let drawable = |ks: &BTreeSet<u8>, fa: u8, single: bool| ks.contains(&fa) || (fa == 1 && single && ks.contains(&4));
    let mut flips: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let flip_part = |flips: &mut BTreeMap<String, BTreeSet<String>>,
                     donor: &str,
                     lf: &str,
                     part: &str,
                     fa: u8,
                     single: bool,
                     kind: &str|
     -> Result<(), Bf1943Error> {
        let mut flip = false;
        for (dx, _) in &dbs {
            for t in TECHNIQUES {
                let ks = kinds_of(*dx, donor, kind, t);
                if !drawable(ks, fa, single) {
                    return fail(format!(
                        "{lf}: {part} (kind {fa}) has no program of its kind in {donor} on Dx{dx}"
                    ));
                }
                flip |= !ks.contains(&fa);
            }
        }
        if !flip {
            return Ok(());
        }
        for (dx, _) in &dbs {
            for t in TECHNIQUES {
                if !kinds_of(*dx, donor, kind, t).contains(&4) {
                    return fail(format!(
                        "{lf}: {part} is flipped to kind 4 (another Dx version lacks kind {fa}), but {donor} has no \
                         kind-4 program on Dx{dx} ({t})"
                    ));
                }
            }
        }
        flips.entry(lf.to_owned()).or_default().insert(part.to_owned());
        Ok(())
    };
    let mut entries: Vec<PyJson> = Vec::new();
    let mut parts: Vec<PyJson> = Vec::new();
    let mut done: HashMap<String, String> = HashMap::new();
    let o = |kv: Vec<(&str, PyJson)>| PyJson::Obj(kv.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let lp = |k: &str| {
        lparts
            .iter()
            .find(|(x, _)| *x == k)
            .map_or_else(String::new, |(_, p)| p.clone())
    };
    for (s, v) in plans {
        let new = &v.mesh;
        let ms = parse_set(
            out.get(&format!("{new}.res")).map_or(&[][..], Vec::as_slice),
            false,
            new,
        )?;
        let mut need: BTreeMap<String, BTreeSet<(String, u8, bool)>> = BTreeMap::new();
        let mut users: HashMap<String, Vec<(String, String, u8, bool, String)>> = HashMap::new();
        for ((lod, part), kind) in &v.kinds {
            let mats: Vec<String> = ms
                .lods
                .get(*lod)
                .and_then(|l| l.sets.first())
                .map_or_else(Vec::new, |(_, shs)| shs.iter().map(|x| latin(x)).collect());
            let lf = format!("{new}_lod{lod}_data.res");
            let lb = out.get(&lf).cloned().unwrap_or_default();
            let hm = meshdata::parse_mesh(&lb, false).map_err(|e| perr(format!("{lf}: {e:?}")))?;
            let Some(idx) = hm.parts.iter().position(|p| latin(&p.name) == *part) else {
                return fail(format!("{lf}: ValueError {part}"));
            };
            let sk = part_skinning(&lb)?;
            let Some(&(_, (fa, single))) = sk.iter().find(|(k, _)| k == part) else {
                return fail(format!("{lf}: KeyError {part}"));
            };
            let mat = mats
                .get(idx)
                .cloned()
                .ok_or_else(|| perr(format!("{lf}: IndexError")))?;
            need.entry(mat.clone()).or_default().insert((kind.clone(), fa, single));
            users
                .entry(mat)
                .or_default()
                .push((lf.clone(), part.clone(), fa, single, kind.clone()));
            for t in TECHNIQUES {
                parts.push(o(vec![
                    ("part", PyJson::s(format!("{new}_lod{lod}/{part}/{t}"))),
                    ("donor", PyJson::s(format!("{}/{t}", lp(kind)))),
                    ("donor_level", PyJson::s(DONOR_LEVEL)),
                ]));
            }
        }
        for (mat, kinds) in &need {
            let entry = format!("{new}/{mat}");
            let us = users.get(mat).cloned().unwrap_or_default();
            if let Some(d) = done.get(&entry.to_lowercase()).cloned() {
                for (lf, part, fa, single, kind) in &us {
                    flip_part(&mut flips, &d, lf, part, *fa, *single, kind)?;
                }
                continue;
            }
            let lf_ = leaf(mat);
            let pre = format!("{}/", s.mesh.to_lowercase());
            let suf = format!("/{}", lf_.to_lowercase());
            let mine: Vec<(u8, String)> = bf_tex
                .iter()
                .find(|(k, _)| k.ends_with(&suf) && k.starts_with(&pre))
                .map_or_else(Vec::new, |(_, v)| v.clone());
            let mut donor = None;
            let wants: &[&str] = DONORS.iter().find(|(k, _)| *k == lf_).map_or(&[], |(_, v)| v);
            'want: for want in wants {
                let first = want.starts_with("1p:");
                let w = if first { &want[3..] } else { want };
                let folder = if first {
                    "characters/beach/1p/"
                } else {
                    "characters/beach/3p/"
                };
                let tpl = format!("{}/", s.template.to_lowercase());
                let mut cands: Vec<&String> = names
                    .iter()
                    .filter(|n| leaf(n).to_lowercase() == w.to_lowercase() && n.to_lowercase().starts_with(folder))
                    .collect();
                cands.sort_by_key(|n| (!n.to_lowercase().starts_with(&tpl), (*n).clone()));
                for c in cands {
                    let ok = dbs.iter().all(|(dx, _)| {
                        kinds.iter().all(|(kd, fa, single)| {
                            TECHNIQUES
                                .iter()
                                .all(|t| drawable(kinds_of(*dx, c, kd, t), *fa, *single))
                        })
                    });
                    if ok {
                        donor = Some(c.clone());
                        break 'want;
                    }
                }
            }
            let Some(donor) = donor else {
                return fail(format!(
                    "{entry}: no donor among {wants:?} with programs for its parts' layouts and skinning kinds"
                ));
            };
            done.insert(entry.to_lowercase(), donor.clone());
            for (lf, part, fa, single, kind) in &us {
                flip_part(&mut flips, &donor, lf, part, *fa, *single, kind)?;
            }
            let dtex = entry_textures(db9, Some(&donor))
                .into_iter()
                .next()
                .map_or_else(Vec::new, |(_, v)| by_sampler(&v));
            let mut have: Vec<(&str, String)> = Vec::new();
            for (_, t) in &mine {
                if let Some(rl) = role(t)
                    && !have.iter().any(|(k, _)| *k == rl)
                {
                    have.push((rl, t.clone()));
                }
            }
            if !have.iter().any(|(k, _)| *k == "color") {
                let plain: Vec<&String> = mine
                    .iter()
                    .map(|(_, t)| t)
                    .filter(|t| role(t).is_none() && !t.to_lowercase().starts_with("textures/sky/"))
                    .collect();
                let set: BTreeSet<&String> = plain.iter().copied().collect();
                if set.len() == 1
                    && let Some(p) = plain.first()
                {
                    have.push(("color", (*p).clone()));
                }
            }
            let mut tex: Vec<(String, PyJson)> = Vec::new();
            for (_, t) in &dtex {
                let Some(rl) = role(t) else { continue };
                if tex.iter().any(|(k, _)| k == t) {
                    continue;
                }
                if let Some((_, h)) = have.iter().find(|(k, _)| *k == rl) {
                    textures.insert(h.clone());
                    tex.push((t.clone(), PyJson::s(texture_name(h))));
                } else if rl != "color"
                    && let Some((_, f, _)) = FLAT.iter().find(|(k, _, _)| *k == rl)
                {
                    tex.push((t.clone(), PyJson::s(*f)));
                }
            }
            let n_tex = tex.len();
            entries.push(o(vec![
                ("donor_level", PyJson::s(DONOR_LEVEL)),
                ("donor", PyJson::s(&donor)),
                ("new", PyJson::s(&entry)),
                ("textures", PyJson::Obj(tex)),
            ]));
            out.say(format!(
                "  {} ({}) <- {} ({}); {n_tex} textures by role",
                leaf(&entry),
                leaf(new),
                leaf(&donor),
                donor.split('/').nth(3).unwrap_or("")
            ));
        }
    }
    for (lf, names) in &flips {
        let d = out.get(lf).cloned().unwrap_or_default();
        let d = set_part_fa(&d, names, 4)?;
        out.write(lf, d);
        out.say(format!(
            "  {}: {} single-bone parts drawn as kind 4 (their materials' only programs): {names:?}",
            leaf(lf),
            names.len()
        ));
    }
    Ok((PyJson::List(entries), PyJson::List(parts)))
}

static LODVALS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"<field name="(LodDistance\d|Lod\dEnabled|MinScreenArea)">([^<]+)</field>"#).ok());
static LODCOUNT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(<field name="LodCount">)\d+(</field>)"#).ok());
static LODSET: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"ref="[^"]+" name="LodSettings""#).ok());
static SURFACE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"<complex>\s*<field name="Name">([^<]*)</field>\s*<field ref="([^"]+)" name="Shader" />\s*</complex>"#)
        .ok()
});
static SURF_IND: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"\n(\t+)<array name="SurfaceShaders">\s*<complex>"#).ok());
static SHADER_SET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"<instance guid="([^"]+)" type="Render.MeshShaderSetAsset""#).ok());
static HIDABLE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?s)<array name="HidableMeshParts"(?: />|>.*?</array>)"#).ok());
static HID_MESH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"ref="characters/beach/3p/[^"]+" name="WeaponMesh""#).ok());
static HID_ITEM: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?s)\s*<complex>\s*<field ref="[^"]+" name="WeaponMesh" />.*?</complex>"#).ok());
static BONE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<field name="BoneName">([^<]+)</field>"#).ok());

fn rx(r: &LazyLock<Option<Regex>>) -> Result<&Regex, Bf1943Error> {
    r.as_ref().ok_or_else(|| perr("a pattern that does not compile"))
}

/// The `soldiers` root (`soldiers.build`) into `out`. `game`: the stock game copy (`sp_01`'s shader databases).
///
/// # Errors
/// See the steps (the Python's `SystemExit`s).
#[allow(clippy::too_many_lines, reason = "soldiers.build, step for step")]
pub fn build(ctx: &Ctx<'_>, game: &Path, out: &mut Out) -> Result<(), Bf1943Error> {
    let mut port = Porter::new(ctx.src, ctx.ix);
    let kit = Kit::new(ctx)?;
    let mut lays: HashMap<&'static str, Vec<u8>> = HashMap::new();
    for (k, part) in layout_parts() {
        let Some(rec) = ctx.ix.layout(&format!("{part}/standard").to_lowercase()) else {
            return fail(format!("{part}: no layout in the game copy index"));
        };
        lays.insert(k, rec.to_vec());
    }
    // BF1943 entry -> {sampler: texture}, from its levels' Dx9 databases
    let mut bf_tex: Vec<(String, Vec<(u8, String)>)> = Vec::new();
    {
        use x360_frostbite_shaders::meshport::Source as _;
        let mut keys: Vec<String> = ctx
            .src
            .keys()
            .into_iter()
            .filter(|k| {
                k.starts_with("levels/")
                    && ctx
                        .src
                        .entry(k)
                        .is_some_and(|e| e.kind.as_deref() == Some("Dx9ShaderDatabase"))
            })
            .map(str::to_owned)
            .collect();
        keys.sort();
        let mut seen: HashSet<String> = HashSet::new();
        for key in keys {
            let d = ctx.src.data(&key)?;
            let db = shaderdb::parse(&d, 9, shaderdb::is_big_endian(&d)).map_err(|e| perr(format!("{key}: {e:?}")))?;
            for (n, refs) in entry_textures(&db, None) {
                let low = n.to_lowercase();
                if low.starts_with("characters/") && seen.insert(low.clone()) {
                    bf_tex.push((low, by_sampler(&refs)));
                }
            }
        }
    }
    let all = soldiers();
    let mut lodset: Vec<(String, String)> = Vec::new();
    let mut summary: Vec<Summary> = Vec::new();
    let mut plans: Vec<(&Soldier, Plan)> = Vec::new();
    for s in &all {
        let (r, lods, plan, baked) = port_mesh(ctx, &mut port, s, &lays, &kit)?;
        let new = r.meshset_name.clone();
        for (lod, b) in lods.iter().enumerate() {
            out.write(&format!("{new}_lod{lod}_data.res"), b.clone());
        }
        out.write(&format!("{new}.res"), r.meshset.clone());
        let ms = parse_set(&r.meshset, false, &new)?;
        let ls_new = latin(&ms.lod_settings);
        let old_ls = plan.renamed.iter().find(|(_, n)| *n == ls_new).map(|(o, _)| o.clone());
        if let Some(old) = old_ls {
            if !lodset.iter().any(|(n, _)| *n == ls_new) {
                lodset.push((ls_new.clone(), old));
            }
        } else if !ls_new.is_empty() && ctx.game_read(&format!("{}.dbx", ls_new.to_lowercase())).is_none() {
            return fail(format!("{new}: its LOD settings {ls_new} are in neither game copy"));
        }
        let parts: usize = lods
            .iter()
            .map(|b| meshdata::parse_mesh(b, false).map_or(0, |m| m.parts.len()))
            .sum();
        out.say(format!(
            "{}: {new}: {} LODs, {parts} parts re-laid, {baked} face-bone vertices baked onto Head",
            s.key,
            lods.len()
        ));
        let lod_bones = ms
            .lods
            .iter()
            .map(|l| {
                l.bones.as_ref().map_or_else(Vec::new, |(ids, _)| {
                    ids.iter()
                        .map(|&i| kit.bc.get(i as usize).cloned().unwrap_or_default())
                        .collect()
                })
            })
            .collect();
        summary.push(Summary {
            mesh: new,
            lod_bones,
            ..Summary::default()
        });
        plans.push((s, plan));
    }
    // LOD settings partitions
    for (new, old) in &lodset {
        let x = xml(&ctx.src.data(&format!("{}.dbx", old.to_lowercase()))?, old)?;
        let mut vals: Vec<(String, String)> = Vec::new();
        for c in rx(&LODVALS)?.captures_iter(&x) {
            match vals.iter_mut().find(|(f, _)| *f == c[1]) {
                Some(slot) => c[2].clone_into(&mut slot.1),
                None => vals.push((c[1].to_owned(), c[2].to_owned())),
            }
        }
        let dst = anims::edit(ctx, "characters/lod_settings_charactergeneral", new, &[], out)?;
        let mut y = dbxedit_xml(&dst, new)?;
        for (f, v) in &vals {
            let r = re(&format!(r#"(<field name="{}">)[^<]+(</field>)"#, regex::escape(f)))?;
            y = r
                .replace_all(&y, |c: &regex::Captures<'_>| format!("{}{v}{}", &c[1], &c[2]))
                .into_owned();
        }
        let d = import_like(&y, &dst, new)?;
        out.write(&format!("{new}.dbx"), d);
        out.say(format!("  LOD settings {new}: {vals:?}"));
    }
    // mesh asset partitions
    for ((s, plan), sm) in plans.iter().zip(summary.iter_mut()) {
        let new = sm.mesh.clone();
        let dst = anims::edit(ctx, &s.template.to_lowercase(), &new, &[], out)?;
        let mut y = dbxedit_xml(&dst, &new)?;
        let bfx = xml(&ctx.src.data(&format!("{}.dbx", s.mesh.to_lowercase()))?, &s.mesh)?;
        let n_lods = plan.lods;
        y = rx(&LODCOUNT)?
            .replace_all(&y, |c: &regex::Captures<'_>| format!("{}{n_lods}{}", &c[1], &c[2]))
            .into_owned();
        let ms = parse_set(
            out.get(&format!("{new}.res")).map_or(&[][..], Vec::as_slice),
            false,
            &new,
        )?;
        let ls = latin(&ms.lod_settings);
        let lref = if ls.is_empty() {
            "null".to_owned()
        } else if let Some(d) = out.get(&format!("{ls}.dbx")) {
            ref_of(d, &ls)?
        } else {
            anims::reference(ctx, &ls.to_lowercase(), None)?
        };
        y = rx(&LODSET)?
            .replace_all(&y, NoExpand(&format!(r#"ref="{lref}" name="LodSettings""#)))
            .into_owned();
        let items: Vec<(String, String)> = rx(&SURFACE)?
            .captures_iter(&bfx)
            .map(|c| (c[1].to_owned(), c[2].to_owned()))
            .collect();
        let ind = rx(&SURF_IND)?
            .captures(&y)
            .map(|c| c[1].to_owned())
            .ok_or_else(|| perr(format!("{new}: no SurfaceShaders array")))?;
        let mut body = String::new();
        for (nm, rf) in &items {
            let (path, g) = rf.rsplit_once('/').unwrap_or((rf.as_str(), ""));
            let pl = leaf(path);
            let real = plan.materials.iter().find(|mm| leaf(&mm.to_lowercase()) == pl);
            let target = real.cloned().unwrap_or_else(|| new_name(path)).to_lowercase();
            let _ = write!(
                body,
                "\n{ind}\t<complex>\n{ind}\t\t<field name=\"Name\">{nm}</field>\n{ind}\t\t<field ref=\"{target}/{g}\" name=\"Shader\" />\n{ind}\t</complex>"
            );
        }
        let arr = re(&format!(
            r#"(?s)<array name="SurfaceShaders">\s*<complex>.*?\n{}</array>"#,
            regex::escape(&ind)
        ))?;
        let repl = format!("<array name=\"SurfaceShaders\">{body}\n{ind}</array>");
        y = arr.replacen(&y, 1, NoExpand(&repl)).into_owned();
        let d = import_like(&y, &dst, &new)?;
        out.write(&format!("{new}.dbx"), d.clone());
        let z = xml(&d, &new)?;
        if !z.contains(&format!(">{new}<")) || z.matches(r#"name="Shader""#).count() != items.len() {
            return fail(format!("{new}: mesh asset check failed"));
        }
        let sg = rx(&SHADER_SET)?
            .captures(&z)
            .map(|c| c[1].to_uppercase())
            .ok_or_else(|| perr(format!("{new}: no MeshShaderSetAsset")))?;
        let mut s2 = ms;
        let set_name = to_latin(&format!("{new}/{sg}"));
        for l in &mut s2.lods {
            for (n, _) in &mut l.sets {
                n.clone_from(&set_name);
            }
        }
        out.write(
            &format!("{new}.res"),
            meshdata::write_set(&s2, Kind::Skinned).map_err(|e| perr(format!("{new}: {e:?}")))?,
        );
        sm.reference = ref_of(&d, &new)?;
    }
    // skeleton poses and kit joints trees
    let mut posed: HashMap<String, (String, String)> = HashMap::new();
    for ((s, _), sm) in plans.iter().zip(summary.iter_mut()) {
        let (Some(pose_key), Some(tree)) = (s.pose, s.tree) else {
            continue;
        };
        if !posed.contains_key(pose_key) {
            let pl = pose_key.to_lowercase();
            let bfpose = format!("characters/beach/3p/{pl}/{pl}_skeletonpose");
            let new_pose = format!("Animations/WW2/Soldiers/{pose_key}_SkeletonPose");
            let data = x360_frostbite::granny::convert::to_pc(
                &ctx.src.data(&format!("{bfpose}.res"))?,
                Some(&ctx.soldier_map),
            )
            .map_err(|e| perr(format!("{bfpose}: {}", e.0)))?;
            out.write(&format!("{new_pose}.res"), data);
            let pdst = anims::edit(ctx, &bfpose, &new_pose, &[], out)?;
            let pref = ref_of(&pdst, &new_pose)?;
            let tree_old = format!("{KJ}/{tree}");
            let tree_new = format!("Characters/AnimTree/KitJoints/WW2_{pose_key}_KitJointsAnimTree");
            let stock_pose = anims::reference(ctx, &bfpose, None)?;
            let tdst = anims::edit(
                ctx,
                &tree_old,
                &tree_new,
                &[format!("replace={stock_pose}|{pref}")],
                out,
            )?;
            if !xml(&tdst, &tree_new)?.contains(&pref) {
                return fail(format!("{tree_new}: its animation is not the new pose"));
            }
            out.write(&format!("{tree_new}.res"), ctx.stock(&format!("{tree_old}.res"))?);
            let tref = ref_of(&tdst, &tree_new)?;
            let n_tracks = Kit::pose_tracks(ctx.src, &format!("{bfpose}.res"))?.len();
            out.say(format!(
                "  pose {new_pose} ({n_tracks} tracks), kit joints tree {tree_new}"
            ));
            posed.insert(pose_key.to_owned(), (pref, tref));
        }
        let (pref, tref) = posed.get(pose_key).cloned().unwrap_or_default();
        let Some(kit_data) = s.kit else {
            return fail(format!("{}: a soldier with a kit pose has its kit data", s.key));
        };
        let bp = xml(&ctx.src.data(&format!("{kit_data}.dbx"))?, kit_data)?;
        let hid = rx(&HIDABLE)?
            .find(&bp)
            .map(|m| m.as_str().to_owned())
            .ok_or_else(|| perr(format!("{kit_data}: no HidableMeshParts")))?;
        let hid = rx(&HID_MESH)?
            .replace_all(&hid, NoExpand(&format!(r#"ref="{}" name="WeaponMesh""#, sm.reference)))
            .into_owned();
        let bones: HashSet<&String> = sm.lod_bones.iter().flatten().collect();
        let mut dropped: Vec<String> = Vec::new();
        let bone_re = rx(&BONE)?;
        let mut kept = String::new();
        let mut last = 0;
        for m in rx(&HID_ITEM)?.find_iter(&hid) {
            kept.push_str(&hid[last..m.start()]);
            last = m.end();
            let b = bone_re
                .captures(m.as_str())
                .map(|c| c[1].to_owned())
                .ok_or_else(|| perr("a hidable part without a bone"))?;
            if bones.contains(&b) {
                kept.push_str(m.as_str());
            } else {
                dropped.push(b);
            }
        }
        kept.push_str(&hid[last..]);
        let hb: Vec<String> = bone_re.captures_iter(&kept).map(|c| c[1].to_owned()).collect();
        if !dropped.is_empty() {
            out.say(format!(
                "  {}: hidable parts on kit joints the mesh does not use, left out: {dropped:?}",
                s.key
            ));
        }
        sm.pose = Some((pref, tref, kept, hb, dropped, s.sp.unwrap_or_default().to_owned()));
    }
    // textures, flat maps and the shader clone list
    for (_, name, bgra) in FLAT {
        out.write(&format!("{name}.res"), flat_texture(bgra));
    }
    let mut textures: BTreeSet<String> = BTreeSet::new();
    let (entries, parts) = shader_list(game, &plans, &bf_tex, &mut textures, out)?;
    for s in &all {
        let pre = format!("{}/", s.mesh.to_lowercase());
        for (k, v) in &bf_tex {
            if k.starts_with(&pre) {
                textures.extend(v.iter().map(|(_, t)| t.clone()));
            }
        }
    }
    for t in &textures {
        let k = format!("{}.res", t.to_lowercase());
        let o = texture_name(t);
        if o == *t && ctx.game_read(&k).is_some() {
            continue;
        }
        let d = x360_frostbite::texture::convert(&ctx.src.data(&k)?).map_err(|e| perr(format!("{t}: {e:?}")))?;
        out.write(&format!("{o}.res"), d);
    }
    let o = |kv: Vec<(&str, PyJson)>| PyJson::Obj(kv.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    out.write(
        "shaders_soldiers.json",
        o(vec![("entries", entries), ("parts", parts)]).dump(1).into_bytes(),
    );
    let mut sj = Vec::new();
    for ((s, _), sm) in plans.iter().zip(&summary) {
        let mut v = vec![
            ("mesh", PyJson::s(&sm.mesh)),
            (
                "lod_bones",
                PyJson::List(sm.lod_bones.iter().map(|l| PyJson::strs(l)).collect()),
            ),
            ("ref", PyJson::s(&sm.reference)),
        ];
        if let Some((p, t, hid, hb, dropped, sp)) = &sm.pose {
            v.extend([
                ("pose", PyJson::s(p)),
                ("kitjoints", PyJson::s(t)),
                ("hidable", PyJson::s(hid)),
                ("hidable_bones", PyJson::strs(hb)),
                ("hidable_dropped", PyJson::strs(dropped)),
                ("sp", PyJson::s(sp)),
            ]);
        }
        sj.push((s.key.to_owned(), o(v)));
    }
    let pj: Vec<(String, PyJson)> = plans
        .iter()
        .map(|(s, p)| {
            (
                s.key.to_owned(),
                o(vec![
                    ("mesh", PyJson::s(&p.mesh)),
                    ("source", PyJson::s(&p.source)),
                    (
                        "kinds",
                        PyJson::Obj(
                            p.kinds
                                .iter()
                                .map(|((l, n), k)| (format!("{l}/{n}"), PyJson::s(k)))
                                .collect(),
                        ),
                    ),
                    ("lods", PyJson::Int(i64::try_from(p.lods).unwrap_or(0))),
                    ("materials", PyJson::strs(&p.materials)),
                ]),
            )
        })
        .collect();
    out.write(
        "soldiers.json",
        o(vec![("soldiers", PyJson::Obj(sj)), ("plans", PyJson::Obj(pj))])
            .dump(1)
            .into_bytes(),
    );
    out.say("soldiers: the soldiers root");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_names() {
        assert_eq!(role("Characters/Beach/3P/Us_Shared/US_Body_Normal"), Some("normal"));
        assert_eq!(role("Characters/Beach/3P/Us_Shared/US_Body_Camo_Mask"), None);
        assert_eq!(role("x/Jap_Head_AO"), Some("ao"));
        assert_eq!(role("x/eyeball_01"), Some("color"));
        assert_eq!(
            texture_name("Characters/Beach/3P/Us_Shared/US_Body_AO"),
            "Characters/WW2/3P/Us_Shared/Textures/US_Body_AO"
        );
        assert_eq!(
            texture_name("Textures/Metal/MetalPaint_t02_Nm"),
            "Textures/Metal/MetalPaint_t02_Nm"
        );
        assert_eq!(flat_texture([1, 2, 3, 4]).len(), 32 + 60 + 84);
    }

    #[test]
    fn inverse_of_an_affine() {
        let m: M4 = [
            [0.0, -1.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 2.0],
            [0.0, 0.0, 1.0, 3.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let p = mm4(&m, &inv4(&m));
        assert_eq!(p, eye4());
    }
}
