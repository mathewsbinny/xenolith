//! What Direct3D 9 needs beyond the translator's shader-model-3 text: DICE's Dx9 terrain patch position contract,
//! and the interpolator packing SM3's ten pixel-shader inputs force.

use std::collections::{BTreeMap, HashMap, HashSet};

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

/// Return the canonical numeric literal string if `expr` is a simple scalar float/int literal
/// (e.g. `0.0`, `1.0`, `-1.0`, `0.5f`).
fn scalar_literal(expr: &str) -> Option<String> {
    let t = expr.trim().trim_end_matches(['f', 'F']);
    if t.is_empty() {
        return None;
    }
    if t.parse::<f64>().is_ok() {
        Some(if t.contains('.') || t.contains('e') || t.contains('E') {
            t.to_string()
        } else {
            format!("{t}.0")
        })
    } else {
        None
    }
}

/// Splits a top-level comma-separated argument list (ignoring commas inside nested `(...)`).
fn split_top_level_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

/// Decomposes a vector RHS expression (`floatN(a, b, ...)` or `expr.swiz`) into per-channel scalar RHS strings
/// matching `dest_comps` (e.g. `['x', 'y', 'z', 'w']`).
fn decompose_vec_rhs(rhs: &str, dest_comps: &[char]) -> Option<Vec<String>> {
    let t = rhs.trim();
    let n = dest_comps.len();
    for prefix in [format!("float{n}("), "float4(".to_owned()] {
        if let Some(inner) = t.strip_prefix(&prefix).and_then(|s| s.strip_suffix(')')) {
            let args = split_top_level_args(inner);
            if args.len() == n {
                return Some(args.into_iter().map(str::to_owned).collect());
            }
            if args.len() == 1 && n > 1 {
                return Some(vec![args[0].to_owned(); n]);
            }
        }
    }
    // Simple `var.swiz` (e.g. `r0.xyzw` or `r3.xy`) with no operators.
    if let Some((base, swiz)) = t.rsplit_once('.')
        && !base.is_empty()
        && base.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && swiz.len() == n
        && swiz.chars().all(|c| matches!(c, 'x' | 'y' | 'z' | 'w'))
    {
        return Some(swiz.chars().map(|c| format!("{base}.{c}")).collect());
    }
    None
}

fn comp_idx(c: char) -> usize {
    match c {
        'x' => 0,
        'y' => 1,
        'z' => 2,
        _ => 3,
    }
}

/// Computes the exact set of `(t_idx, ch)` interpolator components read by `psrc`.
///
/// `x360_xenos_shader::hlsl` initializes pixel-shader registers at the top of `main` with
/// `r<R> = <pname>.t<U>;` (unswizzled). Treating that bare copy as reading all 4 channels defeats
/// dead-component elimination on every real shader. Instead, we trace each `r<R>` forward through
/// `psrc` and only mark `(U, ch)` live when `r<R>` is read while channel `ch` still holds `<pname>.t<U>`.
fn collect_ps_used_components(psrc: &str, pname: &str) -> Vec<(u32, char)> {
    let init_re = re(&format!(r"^\s*r(\d+)\s*=\s*{}\.t(\d+)\s*;\s*$", regex::escape(pname)));
    let direct_re = re(&format!(r"\b{}\.t(\d+)(\.[xyzw]+)?", regex::escape(pname)));
    let lhs_reg_re = re(r"^\s*r(\d+)(?:\.([xyzw]+))?\s*=");
    let rhs_reg_re = re(r"\br(\d+)(?:\.([xyzw]+))?\b");

    let mut used: Vec<(u32, char)> = Vec::new();
    let mut seen: HashSet<(u32, char)> = HashSet::new();
    let mut mark = |ti: u32, ch: char| {
        if seen.insert((ti, ch)) {
            used.push((ti, ch));
        }
    };

    // r_idx -> (t_idx, [x_alive, y_alive, z_alive, w_alive])
    let mut alive: HashMap<u32, (u32, [bool; 4])> = HashMap::new();
    let mut branch_depth = 0usize;
    let mut in_main = false;

    for line in psrc.lines() {
        let trimmed = line.trim();
        if !in_main {
            if trimmed.contains("main(") || trimmed.contains("main (") {
                in_main = true;
            }
            continue;
        }
        if trimmed.starts_with("if ")
            || trimmed.starts_with("if(")
            || trimmed.starts_with("else")
            || trimmed.starts_with("for ")
            || trimmed.starts_with("for(")
            || trimmed.starts_with("while ")
            || trimmed.starts_with("while(")
        {
            branch_depth += 1;
        }

        // 1. Register initialization `r<R> = <pname>.t<U>;`
        if branch_depth == 0
            && let Some(c) = init_re.captures(line)
        {
            let r_idx: u32 = c[1].parse().unwrap_or(0);
            let t_idx: u32 = c[2].parse().unwrap_or(0);
            alive.insert(r_idx, (t_idx, [true; 4]));
            continue;
        }

        // 2. Any other direct `<pname>.t<U>` read (e.g. `ddx(i.t3.x)`).
        for c in direct_re.captures_iter(line) {
            let ti: u32 = c[1].parse().unwrap_or(0);
            let comps = c.get(2).map_or("xyzw", |g| &g.as_str()[1..]);
            for ch in comps.chars() {
                mark(ti, ch);
            }
        }

        // 3. Inspect reads on the RHS (or full line if not an assignment to `r<R>`).
        let lhs_cap = lhs_reg_re.captures(line);
        let read_part = if let Some(ref lc) = lhs_cap {
            &line[lc.get(0).map_or(0, |m| m.end())..]
        } else {
            line
        };
        for rc in rhs_reg_re.captures_iter(read_part) {
            let r_idx: u32 = rc[1].parse().unwrap_or(0);
            if let Some(&(ti, mask)) = alive.get(&r_idx) {
                let comps = rc.get(2).map_or("xyzw", |g| g.as_str());
                for ch in comps.chars() {
                    if mask[comp_idx(ch)] {
                        mark(ti, ch);
                    }
                }
            }
        }

        // 4. Unconditional overwrite kills the overwritten channels of `r<R>`.
        if branch_depth == 0
            && let Some(lc) = lhs_cap
        {
            let r_idx: u32 = lc[1].parse().unwrap_or(0);
            if let Some(entry) = alive.get_mut(&r_idx) {
                let comps = lc.get(2).map_or("xyzw", |g| g.as_str());
                for ch in comps.chars() {
                    entry.1[comp_idx(ch)] = false;
                }
                if !entry.1.iter().any(|&b| b) {
                    alive.remove(&r_idx);
                }
            }
        }

        if trimmed.starts_with('}') && branch_depth > 0 {
            branch_depth -= 1;
        }
    }

    used
}

/// SM3 allows ten pixel-shader inputs (`v0`-`v9`, 40 scalar components).
///
/// `SCR7a` packing pipeline when `V2P` has >10 `TEXCOORD` vectors:
/// 1. **Dead-component elimination**: only components read by the PS and written by the VS survive.
/// 2. **Constants to PS**: components whose sole VS assignment is a scalar literal (`0.0`, `1.0`,
///    `-1.0`, etc.) are materialized directly in the PS (`_t<k>.<c> = <lit>;`) without consuming
///    an interpolator slot.
/// 3. **VS output deduplication**: components that receive the exact same RHS expression in the VS
///    (with no intervening mutation of the referenced register) share a single packed `pK.c` slot
///    and unpack to both `_t<k>.<c>` locals in the PS.
///
/// More than 40 unique non-constant live components are refused (never dropped).
///
/// # Errors
/// More than 40 unique live components, or text this does not recognise.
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
    let used = collect_ps_used_components(psrc, &pname);

    // Track VS writes per (t_idx, comp):
    // - `write_count`: how many times written (only single-assignment components are safe to fold/dedupe)
    // - `last_rhs`: RHS expression if written as a single scalar assignment `o.tK.c = expr;`
    // - `last_line`: line index of that assignment (to verify no intervening register mutation)
    let single_re = re(r"^\s*o\.t(\d+)\.([xyzw])\s*=\s*([^;]+);");
    let swiz_re = re(r"^\s*o\.t(\d+)\.([xyzw]{2,4})\s*=\s*([^;]+);");
    let whole_re = re(r"^\s*o\.t(\d+)\s*=\s*([^;]+);");
    let reg_write_re = re(r"^\s*(r\d+)\b[^=]*=");
    let reg_ref_re = re(r"\b(r\d+)\b");

    let mut written = HashSet::new();
    let mut write_count: HashMap<(u32, char), usize> = HashMap::new();
    let mut last_rhs: HashMap<(u32, char), (String, usize)> = HashMap::new();
    let mut reg_last_write: HashMap<String, usize> = HashMap::new();
    let mut in_branch_depth = 0usize;

    for (line_idx, line) in vsrc.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("if ")
            || trimmed.starts_with("if(")
            || trimmed.starts_with("for ")
            || trimmed.starts_with("while ")
        {
            in_branch_depth += 1;
        }
        if let Some(c) = reg_write_re.captures(line) {
            reg_last_write.insert(c[1].to_string(), line_idx);
        }
        if let Some(c) = single_re.captures(line) {
            let ti: u32 = c[1].parse().unwrap_or(0);
            let ch = c[2].chars().next().unwrap_or('x');
            let rhs = c[3].trim().to_string();
            let key = (ti, ch);
            *write_count.entry(key).or_insert(0) += 1;
            written.insert(key);
            if in_branch_depth == 0 {
                last_rhs.insert(key, (rhs, line_idx));
            } else {
                last_rhs.remove(&key);
            }
        } else if let Some(c) = swiz_re.captures(line) {
            let ti: u32 = c[1].parse().unwrap_or(0);
            let comps: Vec<char> = c[2].chars().collect();
            let decomp = if in_branch_depth == 0 {
                decompose_vec_rhs(&c[3], &comps)
            } else {
                None
            };
            for (idx, &ch) in comps.iter().enumerate() {
                let key = (ti, ch);
                *write_count.entry(key).or_insert(0) += 1;
                written.insert(key);
                if let Some(ref parts) = decomp {
                    last_rhs.insert(key, (parts[idx].clone(), line_idx));
                } else {
                    last_rhs.remove(&key);
                }
            }
        } else if let Some(c) = whole_re.captures(line) {
            let ti: u32 = c[1].parse().unwrap_or(0);
            let comps = ['x', 'y', 'z', 'w'];
            let decomp = if in_branch_depth == 0 {
                decompose_vec_rhs(&c[2], &comps)
            } else {
                None
            };
            for (idx, &ch) in comps.iter().enumerate() {
                let key = (ti, ch);
                *write_count.entry(key).or_insert(0) += 1;
                written.insert(key);
                if let Some(ref parts) = decomp {
                    last_rhs.insert(key, (parts[idx].clone(), line_idx));
                } else {
                    last_rhs.remove(&key);
                }
            }
        }
        if trimmed.starts_with('}') && in_branch_depth > 0 {
            in_branch_depth -= 1;
        }
    }

    // Partition PS-used components into:
    // - `const_in_ps`: (t_idx, ch) -> literal string (never consumes a TEXCOORD slot)
    // - `packed_slots`: unique packed slots `0..K`, each sourced from one canonical `(t_idx, ch)`
    // - `unpack_map`: every non-constant live `(t_idx, ch)` -> packed slot index `0..K`
    let mut const_in_ps: BTreeMap<(u32, char), String> = BTreeMap::new();
    let mut packed_slots: Vec<(u32, char)> = Vec::new();
    let mut unpack_map: Vec<((u32, char), usize)> = Vec::new();
    // Dedupe key: (rhs_expr, max_reg_write_line_before_assignment) -> packed slot index
    let mut expr_to_slot: HashMap<(String, usize), usize> = HashMap::new();

    for key in used {
        if !written.contains(&key) {
            continue;
        }
        let is_single_uncond = write_count.get(&key).copied() == Some(1) && last_rhs.contains_key(&key);
        if is_single_uncond && let Some((rhs, line_idx)) = last_rhs.get(&key) {
            if let Some(lit) = scalar_literal(rhs) {
                if lit != "0.0" {
                    const_in_ps.insert(key, lit);
                }
                // `0.0` is already the `_t<k>` default initializer; non-zero literal emitted in PS.
                continue;
            }
            // Safe to deduplicate if no register referenced by `rhs` is written after `line_idx`
            // (which guarantees the expression has the same value at both export sites).
            let mut max_w = 0usize;
            let mut stable = true;
            for rc in reg_ref_re.captures_iter(rhs) {
                if let Some(&wline) = reg_last_write.get(&rc[1]) {
                    if wline > *line_idx {
                        stable = false;
                        break;
                    }
                    max_w = max_w.max(wline);
                }
            }
            if stable {
                let dkey = (rhs.clone(), max_w);
                if let Some(&slot) = expr_to_slot.get(&dkey) {
                    unpack_map.push((key, slot));
                    continue;
                }
                let slot = packed_slots.len();
                packed_slots.push(key);
                unpack_map.push((key, slot));
                expr_to_slot.insert(dkey, slot);
                continue;
            }
        }
        let slot = packed_slots.len();
        packed_slots.push(key);
        unpack_map.push((key, slot));
    }

    if packed_slots.len() > 40 {
        return Err(format!(
            "TranslateError: SM3 packing: {} live interpolator components (40 fit)",
            packed_slots.len()
        ));
    }
    let n = packed_slots.len().div_ceil(4).max(1);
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
    let packs: String = packed_slots
        .iter()
        .enumerate()
        .map(|(k, (t, c))| format!("    o.p{}.{} = _t{t}.{c};\n", k / 4, comps[k % 4]))
        .collect();
    nv = nv.replacen("    return o;", &format!("{packs}    return o;"), 1);
    // pixel shader: unpacked into local _t<k> at the start, plus folded constants
    let mut np = v2p
        .replace(psrc, format!("struct V2P {{{decls}\n}};").as_str())
        .into_owned();
    let mut unpack: String = t_idxs
        .iter()
        .map(|t| format!("\n    float4 _t{t} = float4(0.0, 0.0, 0.0, 0.0);"))
        .collect();
    for ((t, c), lit) in &const_in_ps {
        unpack.push_str(&format!("\n    _t{t}.{c} = {lit};"));
    }
    for ((t, c), slot) in &unpack_map {
        unpack.push_str(&format!("\n    _t{t}.{c} = {pname}.p{}.{};", slot / 4, comps[slot % 4]));
    }
    let Some(sm2) = sig.find(&np) else {
        return Err("TranslateError: SM3 packing: no pixel shader signature".into());
    };
    let (head, body) = np.split_at(sm2.end());
    let body = re(&format!(r"\b{}\.t(\d+)\b", regex::escape(&pname))).replace_all(body, "_t$1");
    np = format!("{head}{unpack}{body}");
    Ok((nv, np))
}

/// `SCR8a`: annotate non-discard `if (...) {` layer blocks in a SM3.0 pixel shader with `[branch]`
/// so `fxc` compiles terrain/layer blocks sequentially instead of flattening them simultaneously
/// across all 32 SM3 temporary registers (`X4505`).
#[must_use]
pub fn force_branch_layers(psrc: &str) -> String {
    let mut out = String::with_capacity(psrc.len() + 256);
    for line in psrc.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("if (")
            && trimmed.trim_end().ends_with('{')
            && !trimmed.contains("discard")
            && !trimmed.contains("[branch]")
        {
            let indent_len = line.len() - trimmed.len();
            out.push_str(&line[..indent_len]);
            out.push_str("[branch] ");
            out.push_str(trimmed);
        } else {
            out.push_str(line);
        }
    }
    out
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
                .map(|k| format!("    o.t{k}.x = vin.t0.x + {k}.0;\n"))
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
    fn scr8a_force_branch_layers_annotates_block_ifs_only() {
        let ps = "PSOut main(V2P i) {\n    if (p0 == true) {\n        r0 = r1;\n    }\n    if (any(r0 < 0.0)) discard;\n    return po;\n}\n";
        let out = force_branch_layers(ps);
        assert!(out.contains("    [branch] if (p0 == true) {"));
        assert!(out.contains("    if (any(r0 < 0.0)) discard;"));
        assert!(!out.contains("[branch] if (any("));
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

    #[test]
    fn scr7a_packs_44_components_via_constants_to_ps_and_vs_output_dedup() {
        // 11 vectors (44 components):
        // - t0..t8 (36 components) are unique live values
        // - t9.xyzw are constant literals (1.0, -1.0, 0.5, 0.0) -> moved directly to PS (0 slots)
        // - t10.xyzw duplicate t0.x..w (`r0.x`..`r0.w`) -> share t0's 4 packed slots (0 extra slots)
        // Total packed slots = 36 <= 40 (would have been 43 and failed before SCR7a!).
        let fields: String = (0..11).map(|k| format!("    float4 t{k} : TEXCOORD{k};\n")).collect();
        let mut writes = String::from("    r0 = vin.t0;\n");
        for k in 0..9 {
            for (ci, ch) in ['x', 'y', 'z', 'w'].iter().enumerate() {
                writes.push_str(&format!("    o.t{k}.{ch} = r{k}.{ch} + {ci}.0;\n"));
            }
        }
        writes.push_str("    o.t9.x = 1.0;\n    o.t9.y = -1.0;\n    o.t9.z = 0.5f;\n    o.t9.w = 0.0;\n");
        for (ci, ch) in ['x', 'y', 'z', 'w'].iter().enumerate() {
            writes.push_str(&format!("    o.t10.{ch} = r0.{ch} + {ci}.0;\n"));
        }
        let v = format!(
            "struct V2P {{\n    float4 pos : POSITION;\n{fields}}};\nV2P main(VIn vin) {{\n    V2P o = (V2P)0;\n{writes}    return o;\n}}"
        );
        let reads: String = (0..11).map(|k| format!("i.t{k} + ")).collect();
        let p = format!("struct V2P {{\n{fields}}};\nPSOut main(V2P i) {{\n    r0 = {reads}0.0;\n    return po;\n}}");
        let (nv, np) = pack_interpolators(&v, &p).unwrap();
        // Constants materialized directly in PS:
        assert!(np.contains("_t9.x = 1.0;"));
        assert!(np.contains("_t9.y = -1.0;"));
        assert!(np.contains("_t9.z = 0.5;"));
        // Deduplicated t10 shares t0's packed register p0:
        assert!(np.contains("_t0.x = i.p0.x;") && np.contains("_t10.x = i.p0.x;"));
        // Only 9 packed vectors (p0..p8) needed:
        assert!(nv.contains("float4 p8 : TEXCOORD8;"));
        assert!(!nv.contains("TEXCOORD9"));
    }

    #[test]
    fn scr7b_traces_unswizzled_ps_reg_inits_for_per_channel_liveness() {
        // 11 interpolators (44 components) initialized as bare `r<k> = i.t<k>;` (as hlsl.rs emits),
        // where PS only reads `.xy` of t9 and t10 -> 40 live components fit in 10 TEXCOORDs.
        let fields: String = (0..11).map(|k| format!("    float4 t{k} : TEXCOORD{k};\n")).collect();
        let writes: String = (0..11).map(|k| format!("    o.t{k} = vin.t0;\n")).collect();
        let v = format!(
            "struct V2P {{\n    float4 pos : POSITION;\n{fields}}};\nV2P main(VIn vin) {{\n    V2P o = (V2P)0;\n{writes}    return o;\n}}"
        );
        let inits: String = (0..11).map(|k| format!("    r{k} = i.t{k};\n")).collect();
        let mut body = String::new();
        for k in 0..9 {
            body.push_str(&format!("    r12 = r12 + r{k};\n"));
        }
        body.push_str("    r12.xy = r12.xy + r9.xy + r10.xy;\n");
        let p = format!("struct V2P {{\n{fields}}};\nPSOut main(V2P i) {{\n{inits}{body}    return po;\n}}");
        let (nv, _np) = pack_interpolators(&v, &p).unwrap();
        assert!(nv.contains("float4 p9 : TEXCOORD9;"));
        assert!(!nv.contains("TEXCOORD10"));
    }
}
