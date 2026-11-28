//! What Direct3D 9 needs beyond the translator's shader-model-3 text: DICE's Dx9 terrain patch position contract,
//! and the interpolator packing SM3's ten pixel-shader inputs force.

use std::collections::HashSet;

use regex::Regex;

type Res<T> = Result<T, String>;

/// DICE's Dx9 terrain patch position (`MainBuffer`): the grid in `v0` (x, z), the height in `v1.x` as
/// `v1.x * 0.5 + 0.5` (SHORT4N), placed by `posScale` / `posOffset` and projected by `viewProjMatrix` - read from
/// the disassembly of DICE's own Dx9 patch vertex shaders (`mp_012gr`: `mad r0.y, v1.x, c4.x, c4.x`,
/// `mad r0.xyz, r0, c9, c10`, four `dp4 o0`). The translated shader's own height fetch is replaced by the same
/// value ([`x360_xenos_shader::hlsl::Interface::fetch_override`]).
///
/// # Errors
/// The translated shader lacks what the contract reads.
pub fn patch_position(v: &str) -> Res<String> {
    for need in ["vin.t0", "posScale", "posOffset", "viewProjMatrix"] {
        if !v.contains(need) {
            return Err(format!("TranslateError: Dx9 patch VS missing {need}"));
        }
    }
    let mut s = v.to_owned();
    if !s.contains("t1 : TEXCOORD1;") {
        let Some(a) = s.find("struct VIn {") else {
            return Err("TranslateError: Dx9 patch VS without inputs".into());
        };
        s.insert_str(a + "struct VIn {".len(), "\n    float4 t1 : TEXCOORD1;");
    }
    Ok(s.replacen(
        "    return o;",
        "\n    float2 pcGrid = float2(vin.t0.xy);\n    float pcHeight = vin.t1.x * 0.5 + 0.5;\n    float3 pcWorld = float3(pcGrid.x, pcHeight, pcGrid.y) * posScale.xyz + posOffset.xyz;\n    float4 pcPoint = float4(pcWorld, 1.0);\n    o.pos = float4(dot(pcPoint, viewProjMatrix[0]), dot(pcPoint, viewProjMatrix[1]),\n                   dot(pcPoint, viewProjMatrix[2]), dot(pcPoint, viewProjMatrix[3]));\n    return o;",
        1,
    ))
}

#[allow(clippy::unwrap_used, reason = "constant patterns")]
fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

/// SM3 allows ten pixel-shader inputs (`v0`-`v9`). A translation with more `TEXCOORD` interpolators is packed:
/// every component the pixel shader reads and the vertex shader writes (not as a literal zero) is given a place in
/// `p0`..`p9`, written at the vertex shader's end and read back at the pixel shader's start. More than 40 such
/// components are refused (never dropped).
///
/// # Errors
/// More than 40 live components, or text this does not recognise.
pub fn pack_interpolators(vsrc: &str, psrc: &str) -> Res<(String, String)> {
    let v2p = re(r"struct V2P \{([^}]*)\};");
    let Some(m) = v2p.captures(vsrc) else {
        return Ok((vsrc.into(), psrc.into()));
    };
    let field = re(r"float4\s+t(\d+)\s*:\s*TEXCOORD(\d+)\s*;");
    let t_idxs: Vec<u32> = field.captures_iter(&m[1]).filter_map(|c| c[1].parse().ok()).collect();
    if t_idxs.len() <= 10 {
        return Ok((vsrc.into(), psrc.into()));
    }
    let sig = re(r"\w+\s+main\s*\(\s*V2P\s+(\w+)[^)]*\)\s*\{");
    let Some(sm) = sig.captures(psrc) else {
        return Err("TranslateError: SM3 packing: no pixel shader signature".into());
    };
    let pname = sm[1].to_owned();
    let used_re = re(&format!(r"\b{}\.t(\d+)(\.[xyzw]+)?", regex::escape(&pname)));
    let mut used: Vec<(u32, char)> = Vec::new();
    let mut seen = HashSet::new();
    for c in used_re.captures_iter(psrc) {
        let ti: u32 = c[1].parse().unwrap_or(0);
        let comps = c.get(2).map_or("xyzw", |g| &g.as_str()[1..]);
        for ch in comps.chars() {
            if seen.insert((ti, ch)) {
                used.push((ti, ch));
            }
        }
    }
    let mut written = HashSet::new();
    for c in re(r"\bo\.t(\d+)\.([xyzw])\s*=\s*([^;]+);").captures_iter(vsrc) {
        if !matches!(c[3].trim(), "0.0" | "0" | "-0.0" | "0.0f") {
            written.insert((c[1].parse::<u32>().unwrap_or(0), c[2].chars().next().unwrap_or('x')));
        }
    }
    for c in re(r"\bo\.t(\d+)\s*=").captures_iter(vsrc) {
        let ti: u32 = c[1].parse().unwrap_or(0);
        for ch in "xyzw".chars() {
            written.insert((ti, ch));
        }
    }
    let live: Vec<(u32, char)> = used.into_iter().filter(|s| written.contains(s)).collect();
    if live.len() > 40 {
        return Err(format!(
            "TranslateError: SM3 packing: {} live interpolator components (40 fit)",
            live.len()
        ));
    }
    let n = live.len().div_ceil(4).max(1);
    let decls: String = (0..n).map(|k| format!("\n    float4 p{k} : TEXCOORD{k};")).collect();
    let comps = ['x', 'y', 'z', 'w'];
    // vertex shader: o.t<k> -> local _t<k>, packed before `return o;`
    let mut nv = v2p
        .replace(
            vsrc,
            format!("struct V2P {{\n    float4 pos : POSITION;{decls}\n}};").as_str(),
        )
        .into_owned();
    let init: String = t_idxs
        .iter()
        .map(|t| format!("\n    float4 _t{t} = float4(0.0, 0.0, 0.0, 0.0);"))
        .collect();
    nv = nv.replacen("    V2P o = (V2P)0;", &format!("    V2P o = (V2P)0;{init}"), 1);
    nv = re(r"\bo\.t(\d+)\b").replace_all(&nv, "_t$1").into_owned();
    let packs: String = live
        .iter()
        .enumerate()
        .map(|(k, (t, c))| format!("    o.p{}.{} = _t{t}.{c};\n", k / 4, comps[k % 4]))
        .collect();
    nv = nv.replacen("    return o;", &format!("{packs}    return o;"), 1);
    // pixel shader: unpacked into local _t<k> at the start
    let mut np = v2p
        .replace(psrc, format!("struct V2P {{{decls}\n}};").as_str())
        .into_owned();
    let mut unpack: String = t_idxs
        .iter()
        .map(|t| format!("\n    float4 _t{t} = float4(0.0, 0.0, 0.0, 0.0);"))
        .collect();
    for (k, (t, c)) in live.iter().enumerate() {
        unpack.push_str(&format!("\n    _t{t}.{c} = {pname}.p{}.{};", k / 4, comps[k % 4]));
    }
    let Some(sm2) = sig.find(&np) else {
        return Err("TranslateError: SM3 packing: no pixel shader signature".into());
    };
    let (head, body) = np.split_at(sm2.end());
    let body = re(&format!(r"\b{}\.t(\d+)\b", regex::escape(&pname))).replace_all(body, "_t$1");
    np = format!("{head}{unpack}{body}");
    Ok((nv, np))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "the tests' own fixtures")]
mod tests {
    use super::*;

    #[test]
    fn a_patch_gets_the_streamed_height() {
        let v = "struct VIn {\n    float4 t0 : TEXCOORD0;\n};\nV2P main(VIn vin) {\n    float4 x = posScale + posOffset + viewProjMatrix[0] + vin.t0;\n    return o;\n}";
        let s = patch_position(v).unwrap();
        assert!(s.contains("float4 t1 : TEXCOORD1;"));
        assert!(s.contains("float pcHeight = vin.t1.x * 0.5 + 0.5;"));
    }

    #[test]
    fn eleven_interpolators_pack_into_what_the_ps_reads() {
        let fields: String = (0..11).map(|k| format!("    float4 t{k} : TEXCOORD{k};\n")).collect();
        let v = format!(
            "struct V2P {{\n    float4 pos : POSITION;\n{fields}}};\nV2P main(VIn vin) {{\n    V2P o = (V2P)0;\n{}    return o;\n}}",
            (0..11)
                .map(|k| format!("    o.t{k}.x = vin.t0.x;\n"))
                .collect::<String>()
        );
        let p =
            format!("struct V2P {{\n{fields}}};\nPSOut main(V2P i) {{\n    r0 = i.t0.x + i.t10.x;\n    return po;\n}}");
        let (nv, np) = pack_interpolators(&v, &p).unwrap();
        assert!(nv.contains("o.p0.x = _t0.x;") && nv.contains("o.p0.y = _t10.x;"));
        assert!(np.contains("_t10.x = i.p0.y;") && np.contains("r0 = _t0.x + _t10.x;"));
        assert!(!np.contains("TEXCOORD1;"));
    }

    #[test]
    fn too_many_live_components_are_refused() {
        let fields: String = (0..11).map(|k| format!("    float4 t{k} : TEXCOORD{k};\n")).collect();
        let v = format!(
            "struct V2P {{\n    float4 pos : POSITION;\n{fields}}};\nV2P main(VIn vin) {{\n    V2P o = (V2P)0;\n{}    return o;\n}}",
            (0..11).map(|k| format!("    o.t{k} = vin.t0;\n")).collect::<String>()
        );
        let reads: String = (0..11).map(|k| format!("i.t{k} + ")).collect();
        let p = format!("struct V2P {{\n{fields}}};\nPSOut main(V2P i) {{\n    r0 = {reads}0.0;\n    return po;\n}}");
        assert!(pack_interpolators(&v, &p).is_err());
    }
}
