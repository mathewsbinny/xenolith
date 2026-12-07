//! A decoded Xenos program as HLSL for BFBC2's Dx10 / Dx11 renderers (shader model 4 / 5): a port of
//! `bfbc2-shader-tools/xenos_hlsl.py`'s `translate` (the semantics, the engine constants, the fix-ups: its
//! docstrings). The text is `xenos_hlsl.py`'s, byte for byte; the errors are its `TranslateError`s with their
//! messages ([`TranslateError::Translate`]), and where the Python would stop on another exception (an empty
//! material value, a sampler fix with format fields other than `{}`, a constant name that is not an ASCII
//! identifier) [`TranslateError::Unsupported`] says so: the bindings then run the Python, which raises its own.
//!
//! ```
//! use x360_xenos_shader::{hlsl, xenos};
//! # let mut b = vec![0u8; 0x24 + 32 + 4 * 6];
//! # let put = |b: &mut Vec<u8>, o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_be_bytes());
//! # put(&mut b, 0, 0x102a_1100); put(&mut b, 4, 0x24 + 32); put(&mut b, 8, 24); put(&mut b, 0x18, 0x24);
//! # put(&mut b, 0x24 + 4, 24); put(&mut b, 0x24 + 32, 0x0000_1001); put(&mut b, 0x24 + 36, 0x2000);
//! let sh = xenos::parse(&b, Some(true))?;           // a pixel shader: one `exec_end` of one ALU instruction
//! let text = hlsl::translate(&sh, &hlsl::Interface::new(vec![]))?;
//! assert!(text.starts_with("// translated from Xbox 360 (Xenos) microcode\n"));
//! assert!(text.contains("PSOut main(V2P i, bool frontFace : SV_IsFrontFace) {"));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use rayon::prelude::*;
use thiserror::Error;

use crate::pyrepr::float_repr;
use crate::xenos::{Alu, Cf, CfKind, CfType, Dest, Fetch, FetchKind, File, Instr, InstrKind, Operand, Shader};

/// [`Interface::pc_emitter_depth`]: the engine-written view-projection rows a console emitter's vertex shader takes
/// `g_kz` / `g_kw` from.
const EMITTER_ROWS: [&str; 4] = [
    "g_parentViewProjTransformLeft",
    "g_parentViewProjTransformUp",
    "g_parentViewProjTransformFwd",
    "g_parentViewProjTransformTrans",
];
/// [`Interface::pc_emitter_depth`]: `g_kz` / `g_kw` from [`EMITTER_ROWS`] (clip z = kz * clip w + kw).
const EMITTER_KZKW: &str =
    "// SHD-01: the projection's kz / kw (clip z = kz * clip w + kw) from the clip z and w rows of the
// view-projection the PC engine writes (it writes no g_kz / g_kw: 0x00BBA3A0)
float4 xprojKz() {
    float3 w = float3(g_parentViewProjTransformLeft.w, g_parentViewProjTransformUp.w, g_parentViewProjTransformFwd.w);
    float3 z = float3(g_parentViewProjTransformLeft.z, g_parentViewProjTransformUp.z, g_parentViewProjTransformFwd.z);
    return (dot(z, w) / max(dot(w, w), 1e-30)).xxxx;
}
float4 xprojKw() {
    return (g_parentViewProjTransformTrans.z - xprojKz().x * g_parentViewProjTransformTrans.w).xxxx;
}";
/// `FLT_MAX`.
pub const FLT_MAX: &str = "3.402823466e+38";
const SHADOW: &str = "outdoorLightShadowmapTexture";
/// The Xbox's EDRAM tiling constant (screen position -> normalized UV of a resolved target).
const XENON_TILING: &str = "xenonTilingScaleAndOffsetNormalized";
/// The resolved depth buffer an emitter / the water reads (screen-sized: its size is `1 / invScreenSize`).
const DEPTH_TEXTURE: &str = "texture_DepthBuffer";
/// `PROBE_X0`, `PROBE_Y0`, `PROBE_W`, `PROBE_H`: the debug bit-bar block.
pub const PROBE: (i32, i32, i32, i32) = (60, 100, 26, 20);
/// `INSTANCE_SEMANTICS`.
pub const INSTANCE_SEMANTICS: [u32; 3] = [13, 14, 15];
const INSTANCE_PRELUDE: &str = "    float4 instW[4], instWVP[4];
    [unroll] for (int k = 0; k < 3; k++)
        instW[k] = vin.inst0 * worldMatrix[k].x + vin.inst1 * worldMatrix[k].y + vin.inst2 * worldMatrix[k].z
                 + float4(0.0, 0.0, 0.0, worldMatrix[k].w);
    instW[3] = float4(0.0, 0.0, 0.0, 1.0);
    [unroll] for (int j = 0; j < 4; j++)
        instWVP[j] = viewProjMatrix[j].x * instW[0] + viewProjMatrix[j].y * instW[1] + viewProjMatrix[j].z * instW[2]
                   + float4(0.0, 0.0, 0.0, viewProjMatrix[j].w);";

/// `HELPERS`: the functions every translation starts with.
pub const HELPERS: &str = r#"float3 tsizeLod(Texture2D t, float lod) {
    uint w, h, n;
    t.GetDimensions(0, w, h, n);
    uint m = (uint)clamp(floor(lod + 0.5), 0.0, float(n - 1));
    t.GetDimensions(m, w, h, n);
    return float3(w, h, m);
}

float4 xcube(float3 d) {
    float3 a = abs(d);
    if (a.z >= a.x && a.z >= a.y) return float4(-d.y, d.z < 0.0 ? -d.x : d.x, 2.0 * d.z, d.z < 0.0 ? 5.0 : 4.0);
    if (a.y >= a.x) return float4(d.y < 0.0 ? -d.z : d.z, d.x, 2.0 * d.y, d.y < 0.0 ? 3.0 : 2.0);
    return float4(-d.y, d.x < 0.0 ? d.z : -d.z, 2.0 * d.x, d.x < 0.0 ? 1.0 : 0.0);
}
// Xenos multiplies as Direct3D 9 does: 0 * anything = 0 (also 0 * inf, 0 * NaN), unlike IEEE (Xenia's
// "legacy multiply"); shaders rely on it when they normalise zero vectors
float4 xmul(float4 a, float4 b) { return (a == 0.0 || b == 0.0) ? 0.0 : a * b; }
float xmul1(float a, float b) { return (a == 0.0 || b == 0.0) ? 0.0 : a * b; }
float xdot4(float4 a, float4 b) { float4 m = xmul(a, b); return m.x + m.y + m.z + m.w; }
float xmax4(float4 v) { return max(max(v.x, v.y), max(v.z, v.w)); }
float xlog(float a) { float t = a == 1.0 ? 0.0 : log2(a); return isinf(t) && t < 0.0 ? -3.402823466e+38 : t; }
float xrcp(float a) { return a == 1.0 ? 1.0 : 1.0 / a; }
float xrcpc(float a) { float t = xrcp(a); return isinf(t) ? (t < 0.0 ? -3.402823466e+38 : 3.402823466e+38) : t; }
float xrcpf(float a) { float t = xrcp(a); return isinf(t) ? (t < 0.0 ? -0.0 : 0.0) : t; }
float xrsq(float a) { return a == 1.0 ? 1.0 : rsqrt(a); }
float xrsqc(float a) { float t = xrsq(a); return isinf(t) ? (t < 0.0 ? -3.402823466e+38 : 3.402823466e+38) : t; }
float xrsqf(float a) { float t = xrsq(a); return isinf(t) ? (t < 0.0 ? -0.0 : 0.0) : t; }
// Native BFBC2 PC object shaders pack near/middle/far cascades into top-left,
// top-right and bottom-left quadrants, with a 255/256 guard scale.
float2 xshadowuv(float3 consoleCoord) {
    float cascade = clamp(floor(consoleCoord.z * 3.0), 0.0, 2.0);
    float2 tile = cascade < 0.5 ? float2(0.0, 0.0) :
                  (cascade < 1.5 ? float2(0.5, 0.0) : float2(0.0, 0.5));
    return (consoleCoord.xy - 0.5) * (0.5 * (255.0 / 256.0)) + 0.25 + tile;
}
float2 tdim(Texture2D t) { uint w, h; t.GetDimensions(w, h); return float2(w, h); }
float3 xcubefetch(float3 c) {
    // tfetchCube's (s, t, face) - s, t in 1..2 from the cube op's sequence - as a direction (Direct3D's face
    // conventions, which the cube op follows: Xenia ucode.h kCube)
    float sc = (c.x - 1.5) * 2.0, tc = (c.y - 1.5) * 2.0;
    int f = (int)round(c.z);
    if (f == 0) return float3(1.0, -tc, -sc);
    if (f == 1) return float3(-1.0, -tc, sc);
    if (f == 2) return float3(sc, 1.0, tc);
    if (f == 3) return float3(sc, -1.0, -tc);
    if (f == 4) return float3(sc, -tc, 1.0);
    return float3(-sc, -tc, -1.0);
}
float4 xsrgb(float4 c) { float3 l = saturate(c.rgb); return float4(l <= 0.0031308 ? l * 12.92 : 1.055 * pow(l, 1.0 / 2.4) - 0.055, c.a); }"#;

/// Why a program has no translation.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TranslateError {
    /// `xenos_hlsl.TranslateError` with its message.
    #[error("{0}")]
    Translate(String),
    /// Where `xenos_hlsl.py` would stop on another exception: the caller runs the Python.
    #[error("not translated here: {0}")]
    Unsupported(&'static str),
}

type Result<T> = std::result::Result<T, TranslateError>;

fn terr(m: impl Into<String>) -> TranslateError {
    TranslateError::Translate(m.into())
}

/// `ENGINE_SIZE`: an engine constant's natural size in float4 registers.
#[must_use]
pub fn engine_size(name: &str) -> Option<u32> {
    Some(match name {
        "viewMatrix"
        | "viewProjMatrix"
        | "worldViewProjMatrix"
        | "worldMatrix"
        | "outdoorLightShadowTransform0"
        | "outdoorLightShadowTransform1"
        | "outdoorLightShadowTransform2" => 4,
        "viewportZMinMax"
        | "cameraPos"
        | "time"
        | "invScreenSize"
        | "pointLightPos0"
        | "pointLightColor0"
        | "pointLightRadius0"
        | "outdoorLightDir"
        | "outdoorLightHemisphereDir"
        | "outdoorLightKeyColor"
        | "outdoorLightKeySpecularColorAndHemisphereVisibility"
        | "outdoorLightTopColor"
        | "outdoorLightBottomColor"
        | "outdoorLightShadowmapSizeAndInvSize"
        | "transparentStartAndEndAndClamp" => 1,
        "boneMatrices" | "boneVectors" => 180,
        _ => return None,
    })
}

fn instanced_name(name: &str) -> Option<&'static str> {
    match name {
        "worldMatrix" => Some("instW"),
        "worldViewProjMatrix" => Some("instWVP"),
        _ => None,
    }
}

/// `xenos_hlsl.Interface`: what the PC side provides. The bindings fill it from the Python object; a material
/// value is its rows (a flat tuple of numbers is one row, as `xenos_hlsl` reads it).
#[derive(Debug, Clone, PartialEq)]
pub struct Interface {
    /// `interpolators`: TEXCOORD usage indexes shared by the VS and PS.
    pub interpolators: Vec<i64>,
    /// `vs_inputs`: usage index -> HLSL type.
    pub vs_inputs: Vec<(i64, String)>,
    /// `material`: name -> rows.
    pub material: HashMap<String, Vec<Vec<f64>>>,
    /// `sampler_fix`: sampler register -> swizzle, or a wrapping expression with `{}`.
    pub sampler_fix: HashMap<i64, String>,
    /// `colour_scale`.
    pub colour_scale: f64,
    /// `instanced`.
    pub instanced: bool,
    /// `bones_as_world`.
    pub bones_as_world: bool,
    /// `material_regs`: register -> values.
    pub material_regs: HashMap<i64, Vec<f64>>,
    /// `pc_shadow_atlas`.
    pub pc_shadow_atlas: bool,
    /// `sampler_registers`.
    pub sampler_registers: HashMap<i64, i64>,
    /// `named_vs`.
    pub named_vs: HashMap<i64, String>,
    /// `named_ps`.
    pub named_ps: HashMap<i64, String>,
    /// `fetch_registers`.
    pub fetch_registers: HashMap<i64, i64>,
    /// `trace_nan` (debug).
    pub trace_nan: bool,
    /// `probe` (debug): None when empty.
    pub probe: Option<Vec<String>>,
    /// Shader model 3 (Direct3D 9, `vs_3_0` / `ps_3_0`) instead of 4 / 5: `sampler2D` / `samplerCUBE` on the
    /// fetch's own register, `tex2D*` sampling, `POSITION` / `VPOS` / `VFACE` / `COLOR` semantics, float vertex
    /// inputs, and Direct3D 9's own multiply (0 x anything is 0 in the hardware: no `xmul` select).
    pub sm3: bool,
    /// Shader model 3: each 2D texture's (width, height, mip levels) by sampler register, from the texture the
    /// program binds there; SM3 cannot ask a texture its size, so an unnormalized or point fetch of a texture not
    /// listed is refused (never guessed).
    pub texture_dims: HashMap<i64, (u32, u32, u32)>,
    /// A fetch from the named texture (`texture_<name>`) replaced by this expression (a float4): the Dx9 terrain
    /// patch's height, which DICE's Dx9 renderer streams as a vertex input instead of a vertex texture.
    pub fetch_override: HashMap<String, String>,
    /// Vertex inputs (usage indices) the PC side has no element for (a stream the engine does not feed: BFBC1's
    /// undergrowth stream 2, which DICE's layouts and programs do not have): a fetch of one reads zero.
    pub absent_inputs: Vec<i64>,
    /// Vertex inputs (usage indices) the PC layout does not hold but makes from others: a fetch of one reads this
    /// float4 expression of the declared inputs (`vin.t<n>`) instead - a binormal from the normal, the tangent and
    /// the position's w where a vertex was re-laid in a layout without one.
    pub derived_inputs: Vec<(i64, String)>,
    /// Shader model 3 pixel shaders (SC1b-2b, the Dx9 terrain patches fxc cannot fit in 32 temporaries): a 2D
    /// fetch inside a branch samples with `tex2Dgrad`, its gradients computed once from the interpolated
    /// coordinates (`ddx` / `ddy` at the top) and carried through the code's linear arithmetic, so fxc may branch
    /// over a layer instead of flattening every layer's fetches into one block (it decides: an explicit `[branch]`
    /// lets it sink the `ddx` into the branch, X4014); a fetch whose coordinate is not linear in the interpolators
    /// keeps `tex2D`.
    pub grad_from_base: bool,
    /// SHD-01 (default on): the console emitters' depth unprojection on the PC's terms. A console emitter
    /// unprojects with the projection's `g_kz` / `g_kw` (view z = `g_kw / (d - g_kz)`, the vertex shader from the
    /// particle's own clip z / w, the pixel shader from the resolved depth buffer as `g_kw / ((1 - g_kz) - d)`);
    /// BFBC2's PC engine never writes either (0x00BBA3A0 registers every other emitter constant, not these) and binds
    /// `DepthBuffer` as linear view depth. So the vertex shader takes `g_kz` / `g_kw` from the clip z and w rows of
    /// the view-projection the engine does write (`g_parentViewProjTransform*`: clip z = kz * clip w + kw), and the
    /// pixel shader reads `g_kz` = `g_kw` = 1 with the depth texel `z` as `-1 / z`, so its own formula gives `z` back.
    pub pc_emitter_depth: bool,
}

impl Interface {
    /// `Interface(interpolators)` with every other field at its default.
    #[must_use]
    pub fn new(interpolators: Vec<i64>) -> Self {
        Self {
            interpolators,
            vs_inputs: Vec::new(),
            material: HashMap::new(),
            sampler_fix: HashMap::new(),
            colour_scale: 1.0,
            instanced: false,
            bones_as_world: false,
            material_regs: HashMap::new(),
            pc_shadow_atlas: false,
            sampler_registers: HashMap::new(),
            named_vs: HashMap::new(),
            named_ps: HashMap::new(),
            fetch_registers: HashMap::new(),
            trace_nan: false,
            probe: None,
            sm3: false,
            texture_dims: HashMap::new(),
            fetch_override: HashMap::new(),
            absent_inputs: Vec::new(),
            derived_inputs: Vec::new(),
            grad_from_base: false,
            pc_emitter_depth: true,
        }
    }
}

/// `_f`: a number as HLSL (NaN 0, infinities +-`FLT_MAX`, else Python's repr with a `.0` on whole numbers).
#[must_use]
pub fn hlsl_float(v: f64) -> String {
    if v.is_nan() {
        return "0.0".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { FLT_MAX.into() } else { format!("-{FLT_MAX}") };
    }
    float_repr(v)
}

fn floats(v: &[f64]) -> String {
    v.iter().map(|&x| hlsl_float(x)).collect::<Vec<_>>().join(", ")
}

fn py_true(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

/// `str.format(e)` for a sampler fix: `{{`, `}}` and one `{}`; anything else is the Python's to raise.
fn format_fix(fix: &str, e: &str) -> Result<String> {
    let mut out = String::with_capacity(fix.len() + e.len());
    let mut used = false;
    let mut it = fix.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' => match it.next() {
                Some('{') => out.push('{'),
                Some('}') if !used => {
                    out.push_str(e);
                    used = true;
                }
                _ => return Err(TranslateError::Unsupported("a sampler fix with other format fields")),
            },
            '}' => {
                if it.next() == Some('}') {
                    out.push('}');
                } else {
                    return Err(TranslateError::Unsupported("a sampler fix with a single '}'"));
                }
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

fn is_identifier(s: &str) -> Option<bool> {
    if !s.is_ascii() {
        return None;
    }
    let mut b = s.bytes();
    Some(
        b.next().is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
            && b.all(|c| c == b'_' || c.is_ascii_alphanumeric()),
    )
}

/// The text being assembled: each line followed by a newline (`'\n'.join(lines) + '\n'`).
struct Text(String);

impl Text {
    fn push(&mut self, line: impl AsRef<str>) {
        self.0.push_str(line.as_ref());
        self.0.push('\n');
    }

    fn extend<S: AsRef<str>>(&mut self, lines: impl IntoIterator<Item = S>) {
        for l in lines {
            self.push(l);
        }
    }

    fn append(&mut self, lines: &mut Vec<String>) {
        self.extend(lines.drain(..));
    }
}

struct Sampler {
    tex: String,
    typ: &'static str,
    name: String,
}

/// The longest expression [`Grad`] keeps (a longer one makes the value unknown).
const GRAD_CAP: usize = 240;

/// [`Interface::grad_from_base`]: a value's screen-space derivative as a linear form over the interpolated
/// coordinates' components, and its value where it is uniform.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Grad {
    /// (interpolator usage index, component) -> coefficient (an HLSL expression of uniforms); `None`: not linear.
    co: Option<BTreeMap<(u32, u8), String>>,
    /// The value as an expression of uniforms, where it is uniform and known.
    val: Option<String>,
}

impl Grad {
    const fn unknown() -> Self {
        Self { co: None, val: None }
    }

    fn uniform(v: Option<String>) -> Self {
        Self {
            co: Some(BTreeMap::new()),
            val: v.filter(|s| s.len() <= GRAD_CAP),
        }
    }

    fn of(co: BTreeMap<(u32, u8), String>, val: Option<String>) -> Self {
        if co.values().any(|c| c.len() > GRAD_CAP) {
            return Self::unknown();
        }
        Self {
            co: Some(co),
            val: val.filter(|s| s.len() <= GRAD_CAP),
        }
    }

    fn is_uniform(&self) -> bool {
        self.co.as_ref().is_some_and(BTreeMap::is_empty)
    }

    fn neg(self) -> Self {
        Self {
            co: self
                .co
                .map(|m| m.into_iter().map(|(k, c)| (k, format!("(-{c})"))).collect()),
            val: self.val.map(|v| format!("(-{v})")),
        }
    }

    /// A function of a uniform value (uniform again); of a varying one, not linear.
    fn func(&self, f: &str) -> Self {
        if self.is_uniform() {
            Self::uniform(self.val.as_ref().map(|v| format!("{f}({v})")))
        } else {
            Self::unknown()
        }
    }

    /// A piecewise-constant function (`floor`, `trunc`): no derivative; its value where uniform.
    fn steps(&self, f: &str) -> Self {
        Self::uniform(if self.is_uniform() {
            self.val.as_ref().map(|v| format!("{f}({v})"))
        } else {
            None
        })
    }

    /// `frac`: the derivative of its argument (the wrap is a step), its value where uniform.
    fn frac(self) -> Self {
        let val = self.val.filter(|_| self.co.as_ref().is_some_and(BTreeMap::is_empty));
        Self {
            val: val.map(|v| format!("frac({v})")),
            co: self.co,
        }
    }

    fn add(a: &Self, b: &Self, sub: bool) -> Self {
        let (Some(x), Some(y)) = (&a.co, &b.co) else {
            return Self::unknown();
        };
        let mut m = x.clone();
        for (k, c) in y {
            let c = if sub { format!("(-{c})") } else { c.clone() };
            m.entry(*k).and_modify(|e| *e = format!("({e} + {c})")).or_insert(c);
        }
        let op = if sub { '-' } else { '+' };
        let val = match (&a.val, &b.val) {
            (Some(p), Some(q)) if m.is_empty() => Some(format!("({p} {op} {q})")),
            _ => None,
        };
        Self::of(m, val)
    }

    fn mul(a: &Self, b: &Self) -> Self {
        if a.is_uniform() && b.is_uniform() {
            return Self::uniform(match (&a.val, &b.val) {
                (Some(p), Some(q)) => Some(format!("({p} * {q})")),
                _ => None,
            });
        }
        let (k, v) = if a.is_uniform() {
            (&a.val, b)
        } else if b.is_uniform() {
            (&b.val, a)
        } else {
            return Self::unknown();
        };
        let (Some(k), Some(m)) = (k, &v.co) else {
            return Self::unknown();
        };
        Self::of(m.iter().map(|(i, c)| (*i, format!("({c} * {k})"))).collect(), None)
    }

    /// The derivative along x (`dx`) or y of a linear form as HLSL, from the per-component `gx` / `gy` names;
    /// records the components used.
    fn derivative(m: &BTreeMap<(u32, u8), String>, dx: bool, used: &mut BTreeSet<(u32, u8)>) -> String {
        if m.is_empty() {
            return "0.0".into();
        }
        let d = if dx { "gx" } else { "gy" };
        let terms: Vec<String> = m
            .iter()
            .map(|(&(u, c), k)| {
                used.insert((u, c));
                format!("{k} * {d}{u}{}", grad_comp(c))
            })
            .collect();
        format!("({})", terms.join(" + "))
    }
}

fn grad_comp(c: u8) -> char {
    ['x', 'y', 'z', 'w'].get(usize::from(c)).copied().unwrap_or('x')
}

fn comp_index(c: char) -> Option<u8> {
    "xyzw".find(c).and_then(|i| u8::try_from(i).ok())
}

struct Emitter<'a> {
    sh: &'a Shader,
    iface: &'a Interface,
    ps: bool,
    lines: String,
    depth: usize,
    cmap: HashMap<i64, String>,
    globals: Vec<String>,
    named: Vec<String>,
    statics: Vec<String>,
    textures: Vec<String>,
    used_regs: HashSet<i64>,
    samplers: HashMap<i64, Sampler>,
    vfetch_element: HashMap<u32, u32>,
    block_pred: Option<bool>,
    pred_written: bool,
    pending_a0: Option<String>,
    cube_dir_set: bool,
    need_world: bool,
    cube_given: Option<bool>,
    /// [`Interface::grad_from_base`]: each temp component's [`Grad`], the previous scalar's, the interpolator
    /// components whose `ddx` / `ddy` the fetches use.
    grad: bool,
    gst: HashMap<(u32, u8), Grad>,
    gps: Grad,
    grad_used: BTreeSet<(u32, u8)>,
    /// [`Interface::pc_emitter_depth`] in a pixel shader that names `g_kz` / `g_kw`: its `DepthBuffer` texel `z`
    /// is read as `-1 / z`.
    console_depth: bool,
}

impl<'a> Emitter<'a> {
    fn new(sh: &'a Shader, iface: &'a Interface) -> Self {
        Self {
            sh,
            iface,
            ps: sh.is_pixel,
            lines: String::with_capacity(16 * 1024),
            depth: 1,
            cmap: HashMap::new(),
            globals: Vec::new(),
            named: Vec::new(),
            statics: Vec::new(),
            textures: Vec::new(),
            used_regs: HashSet::new(),
            samplers: HashMap::new(),
            vfetch_element: HashMap::new(),
            block_pred: None,
            pred_written: false,
            pending_a0: None,
            cube_dir_set: false,
            need_world: false,
            cube_given: None,
            grad: iface.grad_from_base && iface.sm3 && sh.is_pixel,
            gst: HashMap::new(),
            gps: Grad::uniform(Some("0.0".into())),
            grad_used: BTreeSet::new(),
            console_depth: false,
        }
    }

    /// [`Interface::pc_emitter_depth`]: the expression for a console emitter's `g_kz` / `g_kw` (none for any other
    /// name, or a vertex shader without the engine's view-projection rows to take them from).
    fn emitter_depth_constant(&mut self, nm: &str) -> Option<String> {
        if !self.iface.pc_emitter_depth || !matches!(nm, "g_kz" | "g_kw") {
            return None;
        }
        if self.ps {
            // the depth texel z is read as -1 / z (fetch): kw / ((1 - kz) - d) = 1 / (0 + 1 / z) = z
            self.console_depth = true;
            return Some("float4(1.0, 1.0, 1.0, 1.0)".to_owned());
        }
        if !EMITTER_ROWS
            .iter()
            .all(|r| self.iface.named_vs.values().any(|v| v == r))
        {
            return None;
        }
        for r in EMITTER_ROWS {
            let decl = format!("float4 {r};");
            if !self.named.contains(&decl) {
                self.named.push(decl);
            }
        }
        if !self.statics.iter().any(|s| s == EMITTER_KZKW) {
            self.statics.push(EMITTER_KZKW.to_owned());
        }
        Some(if nm == "g_kz" { "xprojKz()" } else { "xprojKw()" }.to_owned())
    }

    /// Opens an `if` (`line` ends in `{`).
    fn open_if(&mut self, line: &str) {
        self.w(line);
        self.depth += 1;
    }

    fn close_if(&mut self) {
        self.depth -= 1;
        self.w("}");
    }

    /// The [`Grad`] of an operand's component `comp` (a swizzle letter).
    fn g_operand(&self, o: &Operand, comp: char) -> Grad {
        let Some(ci) = comp_index(comp) else {
            return Grad::unknown();
        };
        if o.rel.is_some() {
            return Grad::unknown();
        }
        let mut g = if o.file == File::Temp {
            self.gst
                .get(&(o.index, ci))
                .cloned()
                .unwrap_or_else(|| Grad::uniform(Some("0.0".into())))
        } else {
            let base = self
                .cmap
                .get(&i64::from(o.index))
                .cloned()
                .unwrap_or_else(|| "float4(0.0, 0.0, 0.0, 0.0)".into());
            Grad::uniform(Some(format!("{base}.{comp}")))
        };
        if o.abs {
            g = g.func("abs");
        }
        if o.negate {
            g = g.neg();
        }
        g
    }

    /// The [`Grad`] of component `c` of a vector instruction's result.
    fn g_vector(&self, ins: &Alu, c: usize) -> Grad {
        let ops = &ins.vector_operands;
        let arg = |i: usize| -> Grad {
            ops.get(i).map_or_else(Grad::unknown, |o| {
                let ch = o.swizzle().chars().nth(c).unwrap_or('x');
                self.g_operand(o, ch)
            })
        };
        let same = ops.len() == 2 && ops.first() == ops.get(1);
        match ins.vector_op() {
            "add" => Grad::add(&arg(0), &arg(1), false),
            "mul" => Grad::mul(&arg(0), &arg(1)),
            "mad" => Grad::add(&Grad::mul(&arg(0), &arg(1)), &arg(2), false),
            "max" | "min" if same => arg(0),
            "frc" => arg(0).frac(),
            "floor" => arg(0).steps("floor"),
            "trunc" => arg(0).steps("trunc"),
            _ if (0..ops.len()).all(|i| arg(i).is_uniform()) => Grad::uniform(None),
            _ => Grad::unknown(),
        }
    }

    /// The [`Grad`] of a scalar instruction's result.
    fn g_scalar(&self, ins: &Alu) -> Grad {
        let op = ins.scalar_op();
        let ops = &ins.scalar_operands;
        let comps = |o: &Operand| o.components.clone().unwrap_or_default();
        let (a, b, same) = if let [o0, o1] = ops.as_slice() {
            let (c0, c1) = (comps(o0), comps(o1));
            let a = self.g_operand(o0, c0.chars().next().unwrap_or('x'));
            let b = self.g_operand(o1, c1.chars().next().unwrap_or('x'));
            (a, b, o0 == o1 && c0 == c1)
        } else if let Some(o) = ops.first() {
            let cs: Vec<char> = comps(o).chars().collect();
            let a = self.g_operand(o, cs.first().copied().unwrap_or('x'));
            let b = cs.get(1).map_or_else(Grad::unknown, |&c1| self.g_operand(o, c1));
            (a, b, cs.len() == 2 && cs.first() == cs.get(1))
        } else {
            return Grad::unknown();
        };
        let ps = &self.gps;
        match op {
            "retain_prev" => ps.clone(),
            "adds" | "addsc" => Grad::add(&a, &b, false),
            "adds_prev" => Grad::add(&a, ps, false),
            "subs" | "subsc" => Grad::add(&a, &b, true),
            "subs_prev" => Grad::add(&a, ps, true),
            "muls" | "mulsc" => Grad::mul(&a, &b),
            "muls_prev" => Grad::mul(&a, ps),
            "maxs" | "mins" if same => a,
            "frcs" => a.frac(),
            "floors" => a.steps("floor"),
            "truncs" => a.steps("trunc"),
            "rcp" | "rcpc" | "rcpf" | "rsq" | "rsqc" | "rsqf" => {
                a.func(&format!("x{}{}", op.get(..3).unwrap_or(""), op.get(3..).unwrap_or("")))
            }
            _ if a.is_uniform() && (b.is_uniform() || ops.len() < 2) => Grad::uniform(None),
            _ => Grad::unknown(),
        }
    }

    /// Records the [`Grad`]s an ALU instruction's destinations take (both computed from the state before it).
    fn g_alu(&mut self, ins: &Alu) {
        let vec: Option<Vec<(usize, Grad)>> = (!ins.vector_nop).then(|| {
            (0..4)
                .filter(|&c| ins.vector_dest.write.chars().nth(c).is_some_and(|ch| ch != '_'))
                .map(|c| (c, self.g_vector(ins, c)))
                .collect()
        });
        let sca = (!ins.scalar_nop).then(|| self.g_scalar(ins));
        let put = |d: &Dest, c: usize, g: Grad, gst: &mut HashMap<(u32, u8), Grad>| {
            if d.file != File::Temp || d.rel.is_some() {
                return;
            }
            let g = match d.write.chars().nth(c).unwrap_or('_') {
                '_' => return,
                '0' => Grad::uniform(Some("0.0".into())),
                '1' => Grad::uniform(Some("1.0".into())),
                _ if d.saturate => g.func("saturate"),
                _ => g,
            };
            if let Ok(ci) = u8::try_from(c) {
                gst.insert((d.index.unwrap_or(0), ci), g);
            }
        };
        let mut gst = std::mem::take(&mut self.gst);
        if let Some(v) = vec {
            for (c, g) in v {
                put(&ins.vector_dest, c, g, &mut gst);
            }
        }
        if let Some(s) = sca {
            for c in 0..4 {
                put(&ins.scalar_dest, c, s.clone(), &mut gst);
            }
            self.gps = s;
        }
        self.gst = gst;
    }

    fn w(&mut self, s: impl AsRef<str>) {
        for _ in 0..self.depth {
            self.lines.push_str("    ");
        }
        self.lines.push_str(s.as_ref());
        self.lines.push('\n');
    }

    // ------------------------------------------------------------------------------------------- declarations
    fn constants(&mut self) -> Result<()> {
        let mut declared: HashSet<String> = HashSet::new();
        for c in self.sh.constants() {
            if !c.regset.is("float4") {
                continue;
            }
            let reg = i64::from(c.reg);
            let count = i64::from(c.count);
            if self.iface.sm3
                && matches!(
                    c.name.as_str(),
                    "outdoorLightShadowTransform1" | "outdoorLightShadowTransform2"
                )
            {
                // BFBC2's Dx9 renderer has one shadow transform: DICE's 21,342 mp_012gr Dx9 vertex programs read
                // outdoorLightShadowTransform0 (15,016) and never 1 or 2 (Dx10: 7,508 each); the console's cascades
                // 1 and 2 read the PC's single one
                if declared.insert("outdoorLightShadowTransform0".to_owned()) {
                    self.globals.push("float4 outdoorLightShadowTransform0[4];".to_owned());
                }
                for k in 0..count {
                    self.cmap.insert(reg + k, format!("outdoorLightShadowTransform0[{k}]"));
                }
                continue;
            }
            if let Some(size) = engine_size(&c.name) {
                let n = size.max(u32::from(c.count));
                let inst = if self.iface.instanced {
                    instanced_name(&c.name)
                } else {
                    None
                };
                if inst.is_some() {
                    for need in ["worldMatrix", "viewProjMatrix"] {
                        if declared.insert(need.to_owned()) {
                            self.globals.push(format!("float4 {need}[4];"));
                        }
                    }
                } else if declared.insert(c.name.clone()) {
                    self.globals.push(format!("float4 {}[{n}];", c.name));
                }
                for k in 0..count {
                    let e = match inst {
                        Some(i) => format!("{i}[{k}]"),
                        None => format!("{}[{k}]", c.name),
                    };
                    self.cmap.insert(reg + k, e);
                }
                continue;
            }
            if c.name == XENON_TILING {
                // the Xbox's pixel position -> normalized screen UV of its tiled EDRAM resolves (a soft particle's or
                // the water's depth read: uv = vpos * scale + offset); a PC render target is untiled, so the scale
                // is the engine's invScreenSize and the offset zero (DICE's PC emitters / water read invScreenSize)
                let decl = "float4 invScreenSize;".to_owned();
                if !self.named.contains(&decl) && !self.globals.iter().any(|g| g.starts_with("float4 invScreenSize")) {
                    self.named.push(decl);
                }
                for k in 0..count {
                    self.cmap
                        .insert(reg + k, "float4(invScreenSize.xy, 0.0, 0.0)".to_owned());
                }
                continue;
            }
            let mut vals: Option<Vec<Vec<f64>>> = self.iface.material.get(&c.name).cloned();
            if vals.is_none() && c.name == "colorScale" {
                vals = Some(vec![vec![self.iface.colour_scale; 4]]);
            }
            let regs = &self.iface.material_regs;
            if vals.is_none() && c.name == "constants" && (0..count).any(|k| regs.contains_key(&(reg + k))) {
                vals = Some(
                    (0..count)
                        .map(|k| regs.get(&(reg + k)).cloned().unwrap_or_else(|| vec![0.0; 4]))
                        .collect(),
                );
                let unset: Vec<i64> = (0..count).filter(|k| !regs.contains_key(&(reg + k))).collect();
                if !unset.is_empty() {
                    self.statics.push(format!(
                        "// material constant {}: no value given for {unset:?}, 0",
                        c.name
                    ));
                }
            }
            let vals = if let Some(v) = vals {
                v
            } else {
                self.statics
                    .push(format!("// material constant {}: no value given, 0", c.name));
                vec![vec![0.0; 4]; count as usize]
            };
            if vals.is_empty() {
                return Err(TranslateError::Unsupported("an empty material value"));
            }
            let named = if self.ps {
                &self.iface.named_ps
            } else {
                &self.iface.named_vs
            };
            for k in 0..count {
                if let Some(nm) = named.get(&(reg + k)) {
                    match is_identifier(nm) {
                        Some(true) if engine_size(nm).is_none() => {}
                        // the message holds Python's repr of the name: plain quotes for printable ASCII only
                        Some(_) if nm.bytes().all(|c| (0x20..0x7f).contains(&c) && !b"'\"\\".contains(&c)) => {
                            return Err(terr(format!("engine-named constant '{nm}': not a usable name")));
                        }
                        _ => return Err(TranslateError::Unsupported("an engine-named constant Python must name")),
                    }
                    if let Some(e) = self.emitter_depth_constant(nm) {
                        self.cmap.insert(reg + k, e);
                        continue;
                    }
                    let decl = format!("float4 {nm};");
                    if !self.named.contains(&decl) {
                        self.named.push(decl);
                    }
                    self.cmap.insert(reg + k, nm.clone());
                    continue;
                }
                let zero = [0.0; 4];
                let v: &[f64] = vals.get(k as usize).map_or(&zero, Vec::as_slice);
                let nm = format!("m_{}_{k}", c.name);
                self.statics
                    .push(format!("static const float4 {nm} = float4({});", floats(v)));
                self.cmap.insert(reg + k, nm);
            }
        }
        let mut lits: Vec<&(i64, [f32; 4])> = self.sh.literals.iter().collect();
        lits.sort_by_key(|l| l.0);
        for (reg, v) in lits {
            let nm = format!("lit{reg}");
            let v: Vec<f64> = v.iter().map(|&x| f64::from(x)).collect();
            self.statics
                .push(format!("static const float4 {nm} = float4({});", floats(&v)));
            self.cmap.insert(*reg, nm);
        }
        for c in self.sh.constants() {
            if !c.regset.is("sampler") {
                continue;
            }
            let name = c.name.clone();
            let tex = format!("texture_{}", name.strip_prefix("sampler_").unwrap_or(&name));
            let typ = if c.type_.type_.is("samplerCube") {
                "TextureCube"
            } else if c.type_.type_.is("sampler3D") {
                "Texture3D"
            } else if c.type_.type_.is("sampler1D") {
                "Texture1D"
            } else {
                "Texture2D"
            };
            if self.iface.sm3 {
                let st = if typ == "TextureCube" {
                    "samplerCUBE"
                } else {
                    "sampler2D"
                };
                // SM3 samples through s0 - s15: the register `sampler_registers` gives (compacted), else its own
                // (one the compaction left out - not fetched, or a Dx9 patch's dropped normal map - past s15 is
                // declared without a register: fxc binds it only if read)
                match self.iface.sampler_registers.get(&i64::from(c.reg)).copied() {
                    Some(r) => self.textures.push(format!("{st} {tex} : register(s{r});")),
                    None if c.reg >= 16 && !self.iface.sampler_registers.is_empty() => {
                        self.textures.push(format!("{st} {tex};"));
                    }
                    None => self.textures.push(format!("{st} {tex} : register(s{});", c.reg)),
                }
            } else {
                self.textures.push(format!("{typ} {tex} : register(t{});", c.reg));
            }
            self.samplers.insert(i64::from(c.reg), Sampler { tex, typ, name });
        }
        Ok(())
    }

    // ------------------------------------------------------------------------------------------- operands
    fn constant(&mut self, idx: u32, rel: Option<&str>) -> Result<String> {
        let idx = i64::from(idx);
        if let Some(rel) = rel {
            if rel != "a0" {
                return Err(terr(format!("loop-relative constant addressing (c[{idx}+{rel}])")));
            }
            for c in self.sh.constants() {
                let reg = i64::from(c.reg);
                if c.regset.is("float4")
                    && reg <= idx
                    && idx < reg + i64::from(c.count)
                    && engine_size(&c.name).is_some()
                {
                    if self.iface.bones_as_world
                        && (c.name == "boneMatrices" || c.name == "boneVectors")
                        && (c.type_.cls.is("matrix_rows") || c.type_.cls.is("matrix_columns"))
                        && idx - reg < 3
                    {
                        self.need_world = true;
                        let m = if self.iface.instanced { "instW" } else { "worldMatrix" };
                        return Ok(format!("{m}[{}]", idx - reg));
                    }
                    return Ok(format!("{}[a0 + {}]", c.name, idx - reg));
                }
            }
            return Err(terr(format!(
                "relative constant addressing c[{idx}+a0] outside an engine array"
            )));
        }
        Ok(self
            .cmap
            .get(&idx)
            .cloned()
            .unwrap_or_else(|| "float4(0.0, 0.0, 0.0, 0.0)".into()))
    }

    fn reg(&mut self, i: u32) -> String {
        self.used_regs.insert(i64::from(i));
        format!("r{i}")
    }

    fn operand(&mut self, o: &Operand, swz: Option<&str>) -> Result<String> {
        let base = if o.file == File::Temp {
            if o.rel.is_some() {
                return Err(terr("relative temp addressing is not supported"));
            }
            self.reg(o.index)
        } else {
            self.constant(o.index, o.rel)?
        };
        let s = swz.unwrap_or_else(|| o.swizzle());
        let mut e = format!("{base}.{s}");
        if o.abs {
            e = format!("abs({e})");
        }
        if o.negate {
            e = format!("(-{e})");
        }
        Ok(e)
    }

    // ------------------------------------------------------------------------------------------- ALU
    #[allow(clippy::too_many_lines)]
    fn vector(&mut self, ins: &Alu) -> Result<String> {
        let op = ins.vector_op();
        let mut a = Vec::with_capacity(ins.vector_operands.len());
        for o in &ins.vector_operands {
            a.push(self.operand(o, None)?);
        }
        let g = |i: usize| a.get(i).map_or("", String::as_str);
        let cmp2 = |op: &str| match op {
            "eq" | "seq" | "cndeq" => "==",
            "gt" | "sgt" | "cndgt" => ">",
            "ge" | "sge" | "cndge" => ">=",
            _ => "!=",
        };
        Ok(match op {
            "add" => format!("({} + {})", g(0), g(1)),
            "mul" => format!("xmul({}, {})", g(0), g(1)),
            "max" => format!("max({}, {})", g(0), g(1)),
            "min" => format!("min({}, {})", g(0), g(1)),
            "seq" | "sgt" | "sge" | "sne" => format!("float4(({}) {} ({}))", g(0), cmp2(op), g(1)),
            "frc" => format!("frac({})", g(0)),
            "trunc" => format!("trunc({})", g(0)),
            "floor" => format!("floor({})", g(0)),
            "mad" => format!("(xmul({}, {}) + {})", g(0), g(1), g(2)),
            "cndeq" | "cndge" | "cndgt" => format!("xsel(({}) {} 0.0, {}, {})", g(0), cmp2(op), g(1), g(2)),
            "dp4" => format!("xdot4({}, {}).xxxx", g(0), g(1)),
            "dp3" => format!("xdot4(float4(({}).xyz, 0.0), float4(({}).xyz, 0.0)).xxxx", g(0), g(1)),
            "dp2add" => format!(
                "(xdot4(float4(({}).xy, 0.0, 0.0), float4(({}).xy, 0.0, 0.0)) + ({}).x).xxxx",
                g(0),
                g(1),
                g(2)
            ),
            "cube" => {
                let l = format!("cubeDir = float3(({0}).z, ({0}).w, ({0}).x);", g(0));
                self.w(l);
                "xcube(cubeDir)".into()
            }
            "max4" => format!("xmax4({})", g(0)),
            "setp_eq_push" | "setp_ne_push" | "setp_gt_push" | "setp_ge_push" => {
                let cmp = cmp2(op.get(5..7).unwrap_or(""));
                let l = format!("p0_next = (({}).w == 0.0 && ({}).w {cmp} 0.0);", g(0), g(1));
                self.w(l);
                self.pred_written = true;
                format!(
                    "((({0}).x == 0.0 && ({1}).x {cmp} 0.0) ? 0.0 : ({0}).x + 1.0).xxxx",
                    g(0),
                    g(1)
                )
            }
            "kill_eq" | "kill_gt" | "kill_ge" | "kill_ne" => {
                let cmp = cmp2(op.get(5..).unwrap_or(""));
                let l = format!("if (any(({}) {cmp} ({}))) discard;", g(0), g(1));
                self.w(l);
                format!("float4(any(({}) {cmp} ({})).xxxx)", g(0), g(1))
            }
            "dst" => format!("float4(1.0, ({0}).y * ({1}).y, ({0}).z, ({1}).w)", g(0), g(1)),
            "maxa" => {
                self.pending_a0 = Some(format!("a0 = (int)clamp(floor(({}).w + 0.5), -256.0, 255.0);", g(0)));
                format!("max({}, {})", g(0), g(1))
            }
            _ => return Err(terr(format!("vector op {op}"))),
        })
    }

    #[allow(clippy::too_many_lines)]
    fn scalar(&mut self, ins: &Alu) -> Result<String> {
        let op = ins.scalar_op();
        let ops = &ins.scalar_operands;
        if op == "retain_prev" {
            return Ok("ps".into());
        }
        if ops.is_empty() {
            if op == "setp_clr" {
                self.w("p0_next = false;");
                self.pred_written = true;
                return Ok(FLT_MAX.into());
            }
            return Err(terr(format!("scalar op {op}")));
        }
        let comps = |o: &Operand| o.components.clone().unwrap_or_default();
        let (a, b): (String, Option<String>) = if let [o0, o1] = ops.as_slice() {
            let a = self.operand(o0, Some(&comps(o0)))?;
            let b = self.operand(o1, Some(&comps(o1)))?;
            (a, Some(b))
        } else {
            let o = ops.first().ok_or(TranslateError::Unsupported("scalar operands"))?;
            let cs: Vec<char> = comps(o).chars().collect();
            let c0 = cs.first().map_or_default(char::to_string);
            let a = self.operand(o, Some(&c0))?;
            let b = match cs.get(1) {
                Some(c1) => Some(self.operand(o, Some(&c1.to_string()))?),
                None => None,
            };
            (a, b)
        };
        let b = b.as_deref().unwrap_or("None");
        let cmp = |s: &str| match s {
            "eq" | "seqs" | "one" => "==",
            "gt" | "sgts" => ">",
            "ge" | "sges" => ">=",
            _ => "!=",
        };
        Ok(match op {
            "adds" | "addsc" => format!("({a} + {b})"),
            "adds_prev" => format!("({a} + ps)"),
            "muls" | "mulsc" => format!("xmul1({a}, {b})"),
            "muls_prev" => format!("xmul1({a}, ps)"),
            "muls_prev2" => format!(
                "((ps == -{FLT_MAX} || !isfinite(ps) || !isfinite({b}) || {b} <= 0.0) ? -{FLT_MAX} : xmul1({a}, ps))"
            ),
            "maxs" => format!("max({a}, {b})"),
            "mins" => format!("min({a}, {b})"),
            "seqs" | "sgts" | "sges" | "snes" => format!("(({a}) {} 0.0 ? 1.0 : 0.0)", cmp(op)),
            "frcs" => format!("frac({a})"),
            "truncs" => format!("trunc({a})"),
            "floors" => format!("floor({a})"),
            "exp" => format!("exp2({a})"),
            "logc" => format!("xlog({a})"),
            "log" => format!("(({a}) == 1.0 ? 0.0 : log2({a}))"),
            "rcp" | "rcpc" | "rcpf" | "rsq" | "rsqc" | "rsqf" => {
                format!("x{}{}({a})", op.get(..3).unwrap_or(""), op.get(3..).unwrap_or(""))
            }
            "maxas" | "maxasf" => {
                let rnd = if op == "maxas" { " + 0.5" } else { "" };
                self.pending_a0 = Some(format!("a0 = (int)clamp(floor({a}{rnd}), -256.0, 255.0);"));
                format!("max({a}, {b})")
            }
            "subs" | "subsc" => format!("({a} - {b})"),
            "subs_prev" => format!("({a} - ps)"),
            "setp_eq" | "setp_ne" | "setp_gt" | "setp_ge" => {
                let c = cmp(op.get(5..).unwrap_or(""));
                self.w(format!("p0_next = ({a}) {c} 0.0;"));
                self.pred_written = true;
                format!("(({a}) {c} 0.0 ? 0.0 : 1.0)")
            }
            "setp_inv" => {
                self.w(format!("p0_next = ({a}) == 1.0;"));
                self.pred_written = true;
                format!("(({a}) == 1.0 ? 0.0 : (({a}) == 0.0 ? 1.0 : ({a})))")
            }
            "setp_pop" => {
                self.w(format!("p0_next = ({a}) - 1.0 <= 0.0;"));
                self.pred_written = true;
                format!("(({a}) - 1.0 <= 0.0 ? 0.0 : ({a}) - 1.0)")
            }
            "setp_rstr" => {
                self.w(format!("p0_next = ({a}) == 0.0;"));
                self.pred_written = true;
                format!("(({a}) == 0.0 ? 0.0 : ({a}))")
            }
            "kills_eq" | "kills_gt" | "kills_ge" | "kills_ne" | "kills_one" => {
                let c = cmp(op.get(6..).unwrap_or(""));
                let rhs = if op == "kills_one" { "1.0" } else { "0.0" };
                self.w(format!("if (({a}) {c} {rhs}) discard;"));
                format!("(({a}) {c} {rhs} ? 1.0 : 0.0)")
            }
            "sqrt" => format!("sqrt({a})"),
            "sin" => format!("sin({a})"),
            "cos" => format!("cos({a})"),
            _ => return Err(terr(format!("scalar op {op}"))),
        })
    }

    fn out_name(d: &Dest) -> Result<String> {
        let idx = d.index.map_or_else(|| "None".to_owned(), |i| i.to_string());
        match d.file.name() {
            "oPos" => Ok("o.pos".into()),
            "o" => Ok(format!("o.t{idx}")),
            "oC" => Ok(format!("oC{idx}")),
            f => Err(terr(format!("export to {f}"))),
        }
    }

    fn write(&mut self, dest: &Dest, value: &str, is_vector: bool) -> Result<()> {
        let target = if dest.file == File::Temp {
            if dest.rel.is_some() {
                return Err(terr("relative destination"));
            }
            self.reg(dest.index.unwrap_or(0))
        } else {
            Self::out_name(dest)?
        };
        for (c, ch) in "xyzw".chars().zip(dest.write.chars()) {
            match ch {
                '_' => {}
                '0' | '1' => self.w(format!("{target}.{c} = {ch}.0;")),
                _ => {
                    let mut src = if is_vector {
                        format!("{value}.{c}")
                    } else {
                        value.to_owned()
                    };
                    if dest.saturate {
                        src = format!("saturate({src})");
                    }
                    self.w(format!("{target}.{c} = {src};"));
                }
            }
        }
        Ok(())
    }

    fn alu(&mut self, address: u32, ins: &Alu) -> Result<()> {
        if self.grad {
            self.g_alu(ins);
        }
        self.pred_written = false;
        self.pending_a0 = None;
        let k = address;
        let vec = if ins.vector_nop { None } else { Some(self.vector(ins)?) };
        let sca = if ins.scalar_nop { None } else { Some(self.scalar(ins)?) };
        if let Some(v) = &vec {
            self.w(format!("float4 v{k} = {v};"));
            if self.iface.trace_nan {
                self.w(format!(
                    "if (firstNan < 0.0 && any(isnan(v{k}) || isinf(v{k}))) firstNan = {k}.0;"
                ));
            }
        }
        if let Some(s) = &sca {
            self.w(format!("float s{k} = {s};"));
            if self.iface.trace_nan {
                self.w(format!(
                    "if (firstNan < 0.0 && (isnan(s{k}) || isinf(s{k}))) firstNan = {k}.5;"
                ));
            }
        }
        if let Some(a0) = self.pending_a0.take() {
            self.w(a0);
        }
        if vec.is_some() {
            self.write(&ins.vector_dest, &format!("v{k}"), true)?;
        }
        if sca.is_some() {
            self.write(&ins.scalar_dest, &format!("s{k}"), false)?;
            self.w(format!("ps = s{k};"));
        }
        if self.pred_written {
            self.w("p0 = p0_next;");
        }
        Ok(())
    }

    // ------------------------------------------------------------------------------------------- fetch
    #[allow(clippy::too_many_lines)]
    fn fetch(&mut self, address: u32, ins: &Fetch) -> Result<()> {
        let t = match &ins.kind {
            FetchKind::Vertex(_) => {
                let el = self
                    .vfetch_element
                    .get(&address)
                    .copied()
                    .ok_or_else(|| terr(format!("vfetch at {address} has no vertex element")))?;
                if let Some((_, expr)) = self.iface.derived_inputs.iter().find(|(u, _)| *u == i64::from(el)) {
                    let expr = expr.clone();
                    self.fetch_write(ins, &expr);
                    return Ok(());
                }
                if self.iface.absent_inputs.contains(&i64::from(el)) {
                    self.fetch_write(ins, "float4(0.0, 0.0, 0.0, 0.0)");
                    return Ok(());
                }
                self.fetch_write(ins, &format!("float4(vin.t{el})"));
                return Ok(());
            }
            FetchKind::Texture(t) => t,
        };
        let op = ins.op.as_str();
        if op == "setTexLOD" {
            let r = self.reg(ins.src);
            let c = t.src_swizzle.chars().next().map_or_default(String::from);
            self.w(format!("texLod = {r}.{c};"));
            return Ok(());
        }
        if !t.has_dest {
            return Ok(());
        }
        let ci = i64::from(t.const_index);
        let reg = self.iface.fetch_registers.get(&ci).copied().unwrap_or(ci);
        let Some(s) = self.samplers.get(&reg) else {
            return Err(terr(format!(
                "fetch from tf{reg}: no sampler s{reg} in the constant table"
            )));
        };
        let (tex, typ, name) = (s.tex.clone(), s.typ, s.name.clone());
        if let Some(expr) = self.iface.fetch_override.get(&tex) {
            let expr = expr.clone();
            self.w(format!("float4 f{address} = {expr};"));
            self.fetch_write(ins, &format!("f{address}"));
            return Ok(());
        }
        let sm3 = self.iface.sm3;
        let dims = self.iface.texture_dims.get(&reg).copied();
        // SM3: DICE's Dx9 shaders take the shadow map's size from the engine constant (id 37), as here
        let shadow_size: Option<String> = (sm3 && name == SHADOW).then(|| {
            let pre = "float4 outdoorLightShadowmapSizeAndInvSize";
            match self.globals.iter().find(|g| g.starts_with(pre)) {
                Some(g) if g.as_bytes().get(pre.len()) == Some(&b'[') => {
                    "outdoorLightShadowmapSizeAndInvSize[0]".to_owned()
                }
                Some(_) => "outdoorLightShadowmapSizeAndInvSize".to_owned(),
                None => {
                    self.globals.push(format!("{pre};"));
                    "outdoorLightShadowmapSizeAndInvSize".to_owned()
                }
            }
        });
        // SM3: the depth buffer is screen-sized, its size 1 / invScreenSize (DICE's Dx9 emitters read invScreenSize)
        let screen_size: Option<String> = (sm3 && tex == DEPTH_TEXTURE && shadow_size.is_none()).then(|| {
            let decl = "float4 invScreenSize;".to_owned();
            if !self.named.contains(&decl) && !self.globals.iter().any(|g| g.starts_with("float4 invScreenSize")) {
                self.named.push(decl);
            }
            "(1.0 / invScreenSize.xy)".to_owned()
        });
        let shadow_size = shadow_size.or_else(|| screen_size.map(|s| format!("float2{s}")));
        let tdim = |what: &str| -> Result<String> {
            if !sm3 {
                return Ok(format!("tdim({tex})"));
            }
            if let Some(sz) = &shadow_size {
                return Ok(format!("{sz}.xy"));
            }
            dims.map(|(w, h, _)| format!("float2({w}.0, {h}.0)")).ok_or_else(|| {
                terr(format!(
                    "SM3: {what} of {tex} needs its size, and the texture is not known"
                ))
            })
        };
        let sampler = format!(
            "sampler{}",
            self.iface.sampler_registers.get(&reg).copied().unwrap_or(1)
        );
        let r = self.reg(ins.src);
        let mut src = format!("{r}.{}", t.src_swizzle);
        if typ != "Texture2D" && typ != "TextureCube" {
            return Err(terr(format!("{typ} sampling is not supported")));
        }
        if t.use_register_gradients {
            return Err(terr("texture fetch with explicit gradients is not supported"));
        }
        if t.unnormalized {
            if typ != "Texture2D" {
                return Err(terr("unnormalized cube sampling is not supported"));
            }
            src = format!("({src} / {})", tdim("an unnormalized fetch")?);
        }
        let explicit_lod = t.use_register_lod || !t.use_computed_lod || !self.ps;
        let lod = if t.use_register_lod {
            format!("(texLod + {})", hlsl_float(t.lod_bias))
        } else {
            hlsl_float(t.lod_bias)
        };
        if name == SHADOW && self.iface.pc_shadow_atlas {
            if t.unnormalized {
                return Err(terr("PC shadow atlas requires normalized console coordinates"));
            }
            let swizzle: String = (0..3)
                .map(|k| {
                    ['x', 'y', 'z', 'w']
                        .get(((t.src_swizzle_raw >> (2 * k)) & 3) as usize)
                        .copied()
                        .unwrap_or('x')
                })
                .collect();
            src = format!("xshadowuv({r}.{swizzle})");
        }
        let (o0, o1) = (hlsl_float(t.offset_x), hlsl_float(t.offset_y));
        if op.starts_with("getWeights") {
            let d = tdim("getWeights")?;
            self.w(format!(
                "float4 f{address} = float4(frac({src} * {d} - 0.5 + float2({o0}, {o1})), 0.0, 0.0);"
            ));
            self.fetch_write(ins, &format!("f{address}"));
            return Ok(());
        }
        if !op.starts_with("tfetch") {
            return Err(terr(format!("fetch op {op}")));
        }
        // Interface::grad_from_base: a 2D fetch with a computed LOD inside a branch, its coordinate linear in the
        // interpolators: tex2Dgrad with the gradients carried from the top (the LOD bias scales them)
        let grad_args: Option<(String, String)> =
            if self.grad && typ == "Texture2D" && !explicit_lod && !t.unnormalized && self.depth > 1 {
                let sw: Vec<char> = t.src_swizzle.chars().collect();
                let form = |k: usize| {
                    let ci = sw.get(k).and_then(|&ch| comp_index(ch))?;
                    self.gst
                        .get(&(ins.src, ci))
                        .cloned()
                        .unwrap_or_else(|| Grad::uniform(Some("0.0".into())))
                        .co
                };
                match (form(0), form(1)) {
                    (Some(u), Some(v)) => {
                        let scale = if t.lod_bias == 0.0 {
                            String::new()
                        } else {
                            format!(" * {}", hlsl_float(2f64.powf(t.lod_bias)))
                        };
                        let mut used = std::mem::take(&mut self.grad_used);
                        let gx = format!(
                            "float2({}, {}){scale}",
                            Grad::derivative(&u, true, &mut used),
                            Grad::derivative(&v, true, &mut used)
                        );
                        let gy = format!(
                            "float2({}, {}){scale}",
                            Grad::derivative(&u, false, &mut used),
                            Grad::derivative(&v, false, &mut used)
                        );
                        self.grad_used = used;
                        Some((gx, gy))
                    }
                    _ => None,
                }
            } else {
                None
            };
        let ps = self.ps;
        let sample = |coord: &str| {
            if sm3 {
                let cube = typ == "TextureCube";
                let (f, sw) = if cube { ("texCUBE", "xyz") } else { ("tex2D", "xy") };
                let pad = if cube { "" } else { ", 0.0" };
                return if explicit_lod || !ps {
                    let l = if explicit_lod { lod.clone() } else { "0.0".into() };
                    format!("{f}lod({tex}, float4(({coord}).{sw}{pad}, {l}))")
                } else if t.lod_bias != 0.0 {
                    format!(
                        "{f}bias({tex}, float4(({coord}).{sw}{pad}, {}))",
                        hlsl_float(t.lod_bias)
                    )
                } else {
                    format!("{f}({tex}, ({coord}).{sw})")
                };
            }
            if explicit_lod {
                format!("{tex}.SampleLevel({sampler}, {coord}, {lod})")
            } else if t.lod_bias != 0.0 {
                format!("{tex}.SampleBias({sampler}, {coord}, {})", hlsl_float(t.lod_bias))
            } else {
                format!("{tex}.Sample({sampler}, {coord})")
            }
        };
        let mut e = if typ == "TextureCube" {
            let coord = if self.cube_dir_set {
                format!("xcubefetch({r}.{})", t.src_swizzle)
            } else {
                src.clone()
            };
            sample(&coord)
        } else if name == SHADOW || (t.mag_filter == "point" && t.min_filter == "point") {
            if sm3 {
                let dim = format!("fetchDim{address}");
                let l = if explicit_lod { lod.clone() } else { "0.0".into() };
                if let Some(size) = &shadow_size {
                    self.w(format!("float3 {dim} = float3({size}.xy, 0.0);"));
                } else {
                    let (w, h, n) = dims.ok_or_else(|| {
                        terr(format!(
                            "SM3: a point fetch of {tex} needs its size, and the texture is not known"
                        ))
                    })?;
                    self.w(format!("float3 {dim} = xsizeLod(float3({w}.0, {h}.0, {n}.0), {l});"));
                }
                format!(
                    "tex2Dlod({tex}, float4((clamp(floor(({src}).xy * {dim}.xy + float2({o0}, {o1})), 0.0, {dim}.xy - 1.0) + 0.5) / {dim}.xy, 0.0, {dim}.z))"
                )
            } else if explicit_lod {
                let dim = format!("fetchDim{address}");
                self.w(format!("float3 {dim} = tsizeLod({tex}, {lod});"));
                format!(
                    "{tex}.Load(int3(clamp(floor({src} * {dim}.xy + float2({o0}, {o1})), 0.0, {dim}.xy - 1.0), {dim}.z))"
                )
            } else {
                format!(
                    "{tex}.Load(int3(clamp(floor({src} * tdim({tex}) + float2({o0}, {o1})), 0.0, tdim({tex}) - 1.0), 0))"
                )
            }
        } else {
            let coord = if t.offset_x == 0.0 && t.offset_y == 0.0 {
                src.clone()
            } else {
                format!("({src} + float2({o0}, {o1}) / {})", tdim("an offset fetch")?)
            };
            match &grad_args {
                Some((gx, gy)) => format!("tex2Dgrad({tex}, ({coord}).xy, {gx}, {gy})"),
                None => sample(&coord),
            }
        };
        if let Some(fix) = self.iface.sampler_fix.get(&reg).filter(|f| !f.is_empty()) {
            e = if fix.contains("{}") {
                format_fix(fix, &e)?
            } else {
                format!("({e}).{fix}")
            };
        }
        if self.console_depth && tex == DEPTH_TEXTURE {
            // Interface::pc_emitter_depth: the PC's linear view depth z as the value the console's unprojection
            // (with g_kz = g_kw = 1) turns back into z
            e = format!("(-1.0 / max(({e}), 1e-6))");
        }
        self.w(format!("float4 f{address} = {e};"));
        self.fetch_write(ins, &format!("f{address}"));
        Ok(())
    }

    fn fetch_write(&mut self, ins: &Fetch, val: &str) {
        if self.grad {
            // a fetched value (a mask, an indirection page) is constant across a quad's pixels as far as a
            // coordinate built on it goes: no derivative, value not known
            for (c, ch) in (0u8..).zip(ins.dst_swizzle.chars()) {
                if ch != '_' && ch != '?' {
                    self.gst.insert((ins.dst, c), Grad::uniform(None));
                }
            }
        }
        let target = self.reg(ins.dst);
        for (c, ch) in "xyzw".chars().zip(ins.dst_swizzle.chars()) {
            match ch {
                '_' | '?' => {}
                '0' | '1' => self.w(format!("{target}.{c} = {ch}.0;")),
                _ => self.w(format!("{target}.{c} = {val}.{ch};")),
            }
        }
    }

    // ------------------------------------------------------------------------------------------- control flow
    fn instr(&mut self, ins: &Instr) -> Result<()> {
        let (predicated, cond) = match &ins.kind {
            InstrKind::Alu(a) => (a.predicated, a.pred_condition),
            InstrKind::Fetch(f) => (f.predicated, f.pred_condition),
        };
        let pred = predicated && self.block_pred != Some(cond);
        if pred {
            self.open_if(&format!("if (p0 == {}) {{", py_true(cond)));
        }
        match &ins.kind {
            InstrKind::Alu(a) => self.alu(ins.address, a)?,
            InstrKind::Fetch(f) => self.fetch(ins.address, f)?,
        }
        if pred {
            self.close_if();
        }
        Ok(())
    }

    fn cfs(&mut self, lst: &[Cf], start: usize, end: usize) -> Result<()> {
        let sh = self.sh;
        let mut i = start;
        while i < end {
            let Some(cf) = lst.get(i) else { break };
            let op = cf.op();
            match op {
                "exec" | "exec_end" | "cond_exec_pred" | "cond_exec_pred_end" => {
                    let (is_end, condition) = match cf.kind {
                        CfKind::Exec { is_end, condition, .. } => (is_end, condition.unwrap_or(0) != 0),
                        _ => (false, false),
                    };
                    let pred_block = op.starts_with("cond_exec_pred");
                    if pred_block {
                        self.open_if(&format!("if (p0 == {}) {{", py_true(condition)));
                        self.block_pred = Some(condition);
                    } else {
                        self.block_pred = None;
                    }
                    for &k in cf.instructions.as_deref().unwrap_or(&[]) {
                        if let Some(ins) = sh.instructions.get(k) {
                            self.instr(ins)?;
                        }
                    }
                    if pred_block {
                        self.close_if();
                    }
                    self.block_pred = None;
                    if is_end && i != lst.len() - 1 && lst.iter().skip(i + 1).any(|c| c.op() != "alloc") {
                        return Err(terr("exec_end before the last CF"));
                    }
                    i += 1;
                }
                "alloc" | "nop" => i += 1,
                "cond_jmp" => {
                    let CfKind::Jump {
                        address,
                        type_,
                        condition,
                        ..
                    } = cf.kind
                    else {
                        return Err(TranslateError::Unsupported("a jump without its fields"));
                    };
                    let cond = match type_ {
                        CfType::Unconditional => "false".to_owned(),
                        CfType::Predicated => format!("p0 != {}", py_true(condition != 0)),
                        CfType::Conditional => return Err(terr("bool-constant jump")),
                    };
                    let t = lst.iter().position(|c| c.index == address);
                    let t = match t {
                        Some(t) if t > i && t <= end => t,
                        _ => return Err(terr(format!("jump to cf {address} is not a nested forward jump"))),
                    };
                    self.open_if(&format!("if ({cond}) {{"));
                    self.cfs(lst, i + 1, t)?;
                    self.close_if();
                    i = t;
                }
                _ => return Err(terr(format!("control flow {op} is not supported"))),
            }
        }
        Ok(())
    }

    fn has_non_nested_forward_jumps(lst: &[Cf]) -> bool {
        fn check(lst: &[Cf], start: usize, end: usize) -> std::result::Result<(), bool> {
            let mut i = start;
            while i < end {
                let Some(cf) = lst.get(i) else { break };
                if cf.op() == "cond_jmp"
                    && let CfKind::Jump { address, .. } = cf.kind
                {
                    match lst.iter().position(|c| c.index == address) {
                        Some(t) if t > i && t <= end => {
                            check(lst, i + 1, t)?;
                            i = t;
                            continue;
                        }
                        Some(t) if t > i => return Err(true),
                        _ => return Err(false),
                    }
                }
                i += 1;
            }
            Ok(())
        }
        // Only a shader whose every jump the forward emitter takes (forward, not on a bool constant): any other
        // keeps the nested emitter, so it fails with the same error as before.
        let all_forward = lst.iter().enumerate().all(|(i, cf)| match cf.kind {
            CfKind::Jump { address, type_, .. } if cf.op() == "cond_jmp" => {
                !matches!(type_, CfType::Conditional)
                    && lst.iter().position(|c| c.index == address).is_some_and(|t| t > i)
            }
            _ => true,
        });
        all_forward && matches!(check(lst, 0, lst.len()), Err(true))
    }

    /// Forward-only CFG emitter for shaders with overlapping forward jumps (e.g. if/else blocks).
    /// Emits `int _cf = 0;` with `if (_cf <= k)` guards so any forward jump `k -> t` (`t > k`)
    /// is mathematically exact without loops (spec XSH-CF-1). The blocks it takes are the nested emitter's:
    /// a `cond_exec` on a bool constant is refused as there (`control flow cond_exec is not supported`), not run
    /// unconditionally.
    fn cfs_forward(&mut self, lst: &[Cf]) -> Result<()> {
        let sh = self.sh;
        self.w("int _cf = 0;");
        for (i, cf) in lst.iter().enumerate() {
            let op = cf.op();
            match op {
                "exec" | "exec_end" | "cond_exec_pred" | "cond_exec_pred_end" => {
                    let (is_end, condition) = match cf.kind {
                        CfKind::Exec { is_end, condition, .. } => (is_end, condition.unwrap_or(0) != 0),
                        _ => (false, false),
                    };
                    if is_end && i != lst.len() - 1 && lst.iter().skip(i + 1).any(|c| c.op() != "alloc") {
                        return Err(terr("exec_end before the last CF"));
                    }
                    self.w(format!("if (_cf <= {i}) {{"));
                    self.depth += 1;
                    let pred_block = op.starts_with("cond_exec_pred");
                    if pred_block {
                        self.w(format!("if (p0 == {}) {{", py_true(condition)));
                        self.depth += 1;
                        self.block_pred = Some(condition);
                    } else {
                        self.block_pred = None;
                    }
                    for &k in cf.instructions.as_deref().unwrap_or(&[]) {
                        if let Some(ins) = sh.instructions.get(k) {
                            self.instr(ins)?;
                        }
                    }
                    if pred_block {
                        self.depth -= 1;
                        self.w("}");
                    }
                    self.block_pred = None;
                    self.depth -= 1;
                    self.w("}");
                }
                "alloc" | "nop" => {}
                "cond_jmp" => {
                    let CfKind::Jump {
                        address,
                        type_,
                        condition,
                        ..
                    } = cf.kind
                    else {
                        return Err(TranslateError::Unsupported("a jump without its fields"));
                    };
                    let t = match lst.iter().position(|c| c.index == address) {
                        Some(t) if t > i => t,
                        _ => return Err(terr(format!("jump to cf {address} is not a nested forward jump"))),
                    };
                    let jump_cond = match type_ {
                        CfType::Unconditional => "true".to_owned(),
                        CfType::Predicated => format!("p0 == {}", py_true(condition != 0)),
                        CfType::Conditional => return Err(terr("bool-constant jump")),
                    };
                    self.w(format!("if (_cf <= {i} && ({jump_cond})) {{ _cf = {t}; }}"));
                }
                _ => return Err(terr(format!("control flow {op} is not supported"))),
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------------------------------- whole shader
    fn run(mut self) -> Result<String> {
        let sh = self.sh;
        self.block_pred = None;
        self.cube_dir_set = self.cube_given.unwrap_or_else(|| {
            sh.instructions
                .iter()
                .any(|i| matches!(&i.kind, InstrKind::Alu(a) if a.vector_op() == "cube" && !a.vector_nop))
        });
        self.constants()?;
        if self.grad {
            for it in &sh.header.interpolators {
                for c in 0..4u8 {
                    let form = BTreeMap::from([((it.usage_index, c), "1.0".to_owned())]);
                    self.gst.insert((it.reg, c), Grad::of(form, None));
                }
            }
            if sh.header.sc_output_screen_xy() {
                for c in 0..4u8 {
                    self.gst.insert((sh.header.param_gen_pos(), c), Grad::unknown());
                }
            }
        }
        if !self.ps {
            for el in &sh.header.vertex_elements {
                if el.usage != "TEXCOORD" {
                    return Err(terr(format!("vertex input usage {}", el.usage)));
                }
                self.vfetch_element.insert(el.fetch_address, el.usage_index);
            }
        }
        if Self::has_non_nested_forward_jumps(&sh.cf) {
            self.cfs_forward(&sh.cf)?;
        } else {
            self.cfs(&sh.cf, 0, sh.cf.len())?;
        }
        let body = std::mem::take(&mut self.lines);
        self.assemble(&body)
    }

    #[allow(clippy::too_many_lines)]
    fn assemble(mut self, body: &str) -> Result<String> {
        let (sh, iface) = (self.sh, self.iface);
        let mut out = Text(String::with_capacity(body.len() + HELPERS.len() + 4096));
        out.push("// translated from Xbox 360 (Xenos) microcode");
        out.push("#define xsel(c, a, b) ((c) ? (a) : (b))");
        if iface.sm3 {
            out.push(sm3_helpers());
        } else {
            out.push(HELPERS);
        }
        if self.need_world || (!self.ps && iface.instanced) {
            for need in ["worldMatrix", "viewProjMatrix"] {
                let p = format!("float4 {need}[");
                if !self.globals.iter().any(|g| g.starts_with(&p)) {
                    self.globals.push(format!("float4 {need}[4];"));
                }
            }
        }
        out.append(&mut self.globals);
        out.append(&mut self.named);
        out.append(&mut self.statics);
        out.append(&mut self.textures);
        let mut slots: Vec<i64> = iface.sampler_registers.values().copied().chain([1]).collect();
        slots.sort_unstable();
        slots.dedup();
        if iface.sm3 {
            slots.clear();
        }
        for slot in slots {
            if !(0..16).contains(&slot) {
                return Err(terr("Sampler register outside the PC range"));
            }
            out.push(format!("SamplerState sampler{slot} : register(s{slot});"));
        }
        let inter = &iface.interpolators;
        out.push("struct V2P {");
        if !iface.sm3 {
            out.push("    float4 pos : SV_Position;");
        } else if !self.ps {
            out.push("    float4 pos : POSITION;");
        } else if inter.is_empty() {
            out.push("    float4 unused : TEXCOORD0;");
        }
        out.extend(inter.iter().map(|k| format!("    float4 t{k} : TEXCOORD{k};")));
        out.push("};");
        let mut regs: Vec<i64> = self
            .used_regs
            .iter()
            .copied()
            .chain(0..i64::from(sh.header.num_temp_regs))
            .collect();
        regs.sort_unstable();
        regs.dedup();
        let mut decl0 = String::from("    float4 ");
        decl0.push_str(
            &regs
                .iter()
                .map(|i| format!("r{i} = 0.0"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        decl0.push(';');
        let decl = [
            decl0,
            "    float ps = 0.0; bool p0 = false; bool p0_next = false; int a0 = 0; float texLod = 0.0;".into(),
            "    float firstNan = -1.0;".into(),
            "    float3 cubeDir = float3(0.0, 0.0, 1.0);".into(),
        ];
        let h = &sh.header;
        if self.ps {
            let outs: Vec<u32> = (0..4).filter(|k| h.outputs() >> k & 1 != 0).collect();
            let mut s = String::from("struct PSOut {");
            for k in &outs {
                let sem = if iface.sm3 { "COLOR" } else { "SV_Target" };
                let _ = write!(s, " float4 c{k} : {sem}{k};");
            }
            s.push_str(" };");
            out.push(s);
            if !iface.sm3 {
                out.push("PSOut main(V2P i, bool frontFace : SV_IsFrontFace) {");
            } else if h.sc_output_screen_xy() {
                out.push("PSOut main(V2P i, float2 vpos : VPOS, float vface : VFACE) {");
            } else {
                out.push("PSOut main(V2P i) {");
            }
            out.extend(decl);
            out.extend(outs.iter().map(|k| format!("    float4 oC{k} = 0.0;")));
            for it in &h.interpolators {
                if !inter.contains(&i64::from(it.usage_index)) {
                    return Err(terr(format!(
                        "PS reads TEXCOORD{}, the VS does not write it",
                        it.usage_index
                    )));
                }
                out.push(format!("    r{} = i.t{};", it.reg, it.usage_index));
            }
            // Interface::grad_from_base: the interpolated coordinates' gradients, once, in uniform control flow
            for &(u, c) in &self.grad_used {
                let ch = grad_comp(c);
                out.push(format!(
                    "    float gx{u}{ch} = ddx(i.t{u}.{ch}); float gy{u}{ch} = ddy(i.t{u}.{ch});"
                ));
            }
            if h.sc_output_screen_xy() {
                let n = h.param_gen_pos();
                if iface.sm3 {
                    out.push(format!("    r{n} = float4(floor(vpos), 0.0, 0.0);"));
                    out.push(format!("    if (vface < 0.0) r{n}.x = -abs(r{n}.x);"));
                } else {
                    out.push(format!("    r{n} = float4(floor(i.pos.xy), 0.0, 0.0);"));
                    out.push(format!(
                        "    if (!frontFace) r{n}.x = asfloat(asuint(r{n}.x) | 0x80000000u);"
                    ));
                }
            }
            out.0.push_str(body);
            out.push("    PSOut po;");
            if iface.trace_nan {
                out.push("    oC0 = float4(firstNan, 0.0, 0.0, 1.0);   // debug: first instruction giving NaN / inf");
            }
            if let Some(probe) = &iface.probe {
                let (x0, y0, pw, ph) = PROBE;
                out.push(format!(
                    "    float probeVals[{}] = {{ {} }};",
                    probe.len(),
                    probe.join(", ")
                ));
                out.push(format!(
                    "    int2 pc = int2((i.pos.xy - float2({x0}, {y0})) / float2({pw}, {ph}));"
                ));
                out.push(format!(
                    "    if (pc.x >= 0 && pc.x < 32 && pc.y >= 0 && pc.y < {})",
                    probe.len()
                ));
                out.push(
                    "        oC0 = ((asuint(probeVals[pc.y]) >> (31 - pc.x)) & 1) ? float4(2.0, 0.0, 2.0, 1.0) : float4(0.0, 2.0, 0.0, 1.0);");
            }
            out.extend(outs.iter().map(|k| format!("    po.c{k} = oC{k};")));
            out.push("    return po;");
        } else {
            out.push("struct VIn {");
            let mut inputs: Vec<&(i64, String)> = iface.vs_inputs.iter().collect();
            inputs.sort();
            out.extend(inputs.iter().map(|(k, typ)| {
                let typ = if iface.sm3 { "float4" } else { typ.as_str() };
                format!("    {typ} t{k} : TEXCOORD{k};")
            }));
            if iface.instanced {
                out.extend(
                    INSTANCE_SEMANTICS
                        .iter()
                        .enumerate()
                        .map(|(j, s)| format!("    float4 inst{j} : TEXCOORD{s};")),
                );
            }
            out.push("};");
            out.push("V2P main(VIn vin) {");
            out.extend(decl);
            if iface.instanced {
                out.push(INSTANCE_PRELUDE);
            }
            out.push("    V2P o = (V2P)0;");
            for it in &h.interpolators {
                if !inter.contains(&i64::from(it.usage_index)) {
                    return Err(terr(format!(
                        "VS writes TEXCOORD{}, not in the interface",
                        it.usage_index
                    )));
                }
            }
            out.0.push_str(body);
            out.push("    return o;");
        }
        out.push("}");
        Ok(out.0)
    }
}

/// [`HELPERS`] for shader model 3: no `GetDimensions` (sizes come from [`Interface::texture_dims`]; `xsizeLod`
/// gives a level's size and number as `tsizeLod` does), and Direct3D 9's own multiply, which gives 0 for 0 x
/// anything in the hardware (the rule `xmul` emulates on shader model 4 / 5).
#[must_use]
pub fn sm3_helpers() -> String {
    let mut h = HELPERS.to_owned();
    if let (Some(a), Some(b)) = (h.find("float3 tsizeLod("), h.find("float4 xcube(")) {
        h.replace_range(a..b, "");
    }
    h = h.replace(
        "float2 tdim(Texture2D t) { uint w, h; t.GetDimensions(w, h); return float2(w, h); }\n",
        "",
    );
    h = h.replace(
        "float4 xmul(float4 a, float4 b) { return (a == 0.0 || b == 0.0) ? 0.0 : a * b; }",
        "float4 xmul(float4 a, float4 b) { return a * b; }",
    );
    h = h.replace(
        "float xmul1(float a, float b) { return (a == 0.0 || b == 0.0) ? 0.0 : a * b; }",
        "float xmul1(float a, float b) { return a * b; }",
    );
    // ps_3_0 / vs_3_0 allow no infinite literal (X4579): fxc folds a reciprocal of a constant 0 (BF1943's terrain
    // patches: an unused layer's scale) into one. Xenos gives +-inf there; the largest float stands in, as the
    // translator writes every infinite constant (`hlsl_float`) - SC1b-2
    h = h.replace(
        "float xrcp(float a) { return a == 1.0 ? 1.0 : 1.0 / a; }",
        "float xrcp(float a) { return a == 1.0 ? 1.0 : (a == 0.0 ? 3.402823466e+38 : 1.0 / a); }",
    );
    h = h.replace(
        "float xrsq(float a) { return a == 1.0 ? 1.0 : rsqrt(a); }",
        "float xrsq(float a) { return a == 1.0 ? 1.0 : (a == 0.0 ? 3.402823466e+38 : rsqrt(a)); }",
    );
    // the flushing forms still give 0 for 0 (rcpf / rsqf: inf -> 0)
    h = h.replace(
        "float xrcpf(float a) { float t = xrcp(a); return isinf(t) ? (t < 0.0 ? -0.0 : 0.0) : t; }",
        "float xrcpf(float a) { float t = a == 0.0 ? 0.0 : xrcp(a); return isinf(t) ? (t < 0.0 ? -0.0 : 0.0) : t; }",
    );
    h = h.replace(
        "float xrsqf(float a) { float t = xrsq(a); return isinf(t) ? (t < 0.0 ? -0.0 : 0.0) : t; }",
        "float xrsqf(float a) { float t = a == 0.0 ? 0.0 : xrsq(a); return isinf(t) ? (t < 0.0 ? -0.0 : 0.0) : t; }",
    );
    h.push_str(
        "\nfloat3 xsizeLod(float3 whn, float lod) { float m = clamp(floor(lod + 0.5), 0.0, whn.z - 1.0); \
         return float3(max(float2(1.0, 1.0), floor(whn.xy / exp2(m))), m); }",
    );
    h
}

/// `translate(sh, iface)`: the program as HLSL with entry point `main`.
///
/// # Errors
/// [`TranslateError`]: the Python's `TranslateError`s, or [`TranslateError::Unsupported`] where it would raise
/// another exception.
pub fn translate(sh: &Shader, iface: &Interface) -> Result<String> {
    Emitter::new(sh, iface).run()
}

/// [`translate`] of a program whose instruction list is not its own: a tree a caller handed over (the bindings'
/// `xenos_tree_program`), whose `instructions` hold only the instructions its CFs run, with `cube_dir_set` (any vector
/// `cube` among the tree's own `instructions`, which the fetches' cube coordinates depend on) given.
///
/// # Errors
/// As [`translate`].
pub fn translate_given(sh: &Shader, iface: &Interface, cube_dir_set: bool) -> Result<String> {
    let mut e = Emitter::new(sh, iface);
    e.cube_given = Some(cube_dir_set);
    e.run()
}

/// [`translate`] of many programs on all cores, in input order.
#[must_use]
pub fn translate_all(items: &[(&Shader, &Interface)]) -> Vec<Result<String>> {
    items.par_iter().map(|(sh, iface)| translate(sh, iface)).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "the tests' own fixtures")]
mod tests {
    use super::*;

    fn base(u: u32, c: u8) -> Grad {
        Grad::of(BTreeMap::from([((u, c), "1.0".to_owned())]), None)
    }

    #[test]
    fn grad_carries_linear_arithmetic() {
        let k = Grad::uniform(Some("lit1.x".into()));
        // (t5.x * k + t5.x) - frac keeps the derivative, floor drops it
        let a = Grad::add(&Grad::mul(&base(5, 0), &k), &base(5, 0), false).frac();
        let m = a.co.clone().unwrap();
        assert_eq!(m.get(&(5, 0)).map(String::as_str), Some("((1.0 * lit1.x) + 1.0)"));
        assert!(base(5, 0).steps("floor").is_uniform());
        // a product of two varying values is not linear; a fetched (piecewise-constant, unknown) factor neither
        assert_eq!(Grad::mul(&base(5, 0), &base(5, 1)).co, None);
        assert_eq!(Grad::mul(&base(5, 0), &Grad::uniform(None)).co, None);
        let mut used = BTreeSet::new();
        assert_eq!(Grad::derivative(&m, true, &mut used), "(((1.0 * lit1.x) + 1.0) * gx5x)");
        assert!(used.contains(&(5, 0)));
        assert_eq!(Grad::derivative(&BTreeMap::new(), false, &mut used), "0.0");
    }
}
