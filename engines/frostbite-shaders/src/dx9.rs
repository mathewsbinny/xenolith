//! What Direct3D 9 needs beyond the translator's shader-model-3 text: DICE's Dx9 terrain patch position contract,
//! and the interpolator packing SM3's ten pixel-shader inputs force.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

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

/// The functions [`ps_live_lanes`] treats as lane-wise: lane `c` of the result reads lane `c` of each operand.
const LANEWISE: [&str; 22] = [
    "xmul", "xmul1", "max", "min", "abs", "saturate", "frac", "floor", "trunc", "ceil", "round", "sign", "xsel",
    "float4", "sqrt", "rsqrt", "exp2", "log2", "xlog", "xrcp", "xrsq", "lerp",
];

/// `RX-BC1-7`: the interpolator lanes a translated SM3 pixel shader reads, lane by lane: a backward liveness pass
/// over its straight-line text (an assignment kills only outside a conditional block; a block's condition and
/// everything it reads count), where a lane-wise `float4` expression ([`LANEWISE`], swizzles of one or four lanes)
/// reads lane `c` of its operands for its own lane `c` and any other expression reads every lane it names.
/// `None` for text it does not read (a loop): the caller keeps [`collect_ps_used_components`].
fn ps_live_lanes(psrc: &str, pname: &str) -> Option<BTreeSet<(u32, char)>> {
    let refs = re(&format!(
        r"(?:^|[^\w.])({}\.t\d+|r\d+|v\d+|s\d+|f\d+|fetchDim\d+|ps|p0_next|p0|a0)\b(?:\.([xyzw]{{1,4}}))?",
        regex::escape(pname)
    ));
    let call = re(r"([A-Za-z_]\w*)\s*\(");
    let decl = re(r"^(?:float4|float) ((?:v|s|f|fetchDim)\d+) = (.*);$");
    let assign = re(r"^(r\d+|ps|p0_next|p0|a0)(?:\.([xyzw]{1,4}))? = (.*);$");
    let scalar = |n: &str| n.starts_with('s') || matches!(n, "ps" | "p0" | "p0_next" | "a0");
    let lanes = "xyzw";
    let lane_ix = |c: char| lanes.find(c).unwrap_or(0);
    // every lane a text names
    let all = |e: &str, out: &mut BTreeSet<(String, char)>| {
        for m in refs.captures_iter(e) {
            let n = m[1].to_owned();
            if scalar(&n) {
                out.insert((n, 'x'));
            } else {
                for c in m.get(2).map_or(lanes, |g| g.as_str()).chars() {
                    out.insert((n.clone(), c));
                }
            }
        }
    };
    // lane `c` of a lane-wise text; None where a swizzle of two or three lanes leaves it unclear
    let one = |e: &str, c: char| -> Option<Vec<(String, char)>> {
        let mut v = Vec::new();
        for m in refs.captures_iter(e) {
            let n = m[1].to_owned();
            match m.get(2).map(|g| g.as_str()) {
                _ if scalar(&n) => v.push((n, 'x')),
                None => v.push((n, c)),
                Some(s) if s.len() == 1 => v.push((n, s.chars().next().unwrap_or('x'))),
                Some(s) if s.len() == 4 => v.push((n, s.chars().nth(lane_ix(c)).unwrap_or('x'))),
                Some(_) => return None,
            }
        }
        Some(v)
    };
    let lanewise = |e: &str| !e.contains(").") && call.captures_iter(e).all(|m| LANEWISE.contains(&&m[1]));
    let lines: Vec<&str> = psrc.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.contains(" main(") || l.contains(" main ("))?;
    let mut stmts: Vec<(usize, bool, &str)> = Vec::new();
    let mut depth = 0usize;
    for l in &lines[start + 1..] {
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("for") || t.starts_with("while") || t.starts_with("do") || t.contains("[loop]") {
            return None;
        }
        if t.ends_with('{') {
            if t.starts_with('}') {
                stmts.push((depth.saturating_sub(1), true, t));
            } else {
                stmts.push((depth, true, t));
                depth += 1;
            }
            continue;
        }
        if t == "}" || t == "};" {
            if depth == 0 {
                break; // the end of `main`
            }
            depth -= 1;
            continue;
        }
        stmts.push((depth, false, t));
    }
    let mut live: BTreeSet<(String, char)> = BTreeSet::new();
    for &(d, cond, t) in stmts.iter().rev() {
        if cond {
            all(t, &mut live);
            continue;
        }
        if let Some(m) = decl.captures(t) {
            let n = &m[1];
            let want: Vec<char> = if scalar(n) {
                vec!['x']
            } else {
                lanes.chars().filter(|&c| live.contains(&(n.to_owned(), c))).collect()
            };
            if want.is_empty() || (scalar(n) && !live.contains(&(n.to_owned(), 'x'))) {
                continue;
            }
            let e = &m[2];
            if !scalar(n) && lanewise(e) && want.iter().all(|&c| one(e, c).is_some()) {
                for &c in &want {
                    live.extend(one(e, c).unwrap_or_default());
                }
            } else {
                all(e, &mut live);
            }
            continue;
        }
        if let Some(m) = assign.captures(t) {
            let n = m[1].to_owned();
            let ls: Vec<char> = if scalar(&n) {
                vec!['x']
            } else {
                m.get(2).map_or(lanes, |g| g.as_str()).chars().collect()
            };
            let lv: Vec<char> = ls.iter().copied().filter(|&c| live.contains(&(n.clone(), c))).collect();
            if lv.is_empty() {
                continue;
            }
            if d == 0 {
                for &c in &lv {
                    live.remove(&(n.clone(), c));
                }
            }
            let e = &m[3];
            if ls.len() > 1 && lanewise(e) && lv.iter().all(|&c| one(e, c).is_some()) {
                for &c in &lv {
                    live.extend(one(e, c).unwrap_or_default());
                }
            } else {
                all(e, &mut live);
            }
            continue;
        }
        // the outputs, a discard, anything else: every lane it names
        all(t, &mut live);
    }
    let pre = format!("{pname}.t");
    Some(
        live.into_iter()
            .filter_map(|(n, c)| n.strip_prefix(&pre).and_then(|k| k.parse().ok()).map(|k| (k, c)))
            .collect(),
    )
}

/// The value number of `-x` ([`vs_export_values`]): a literal's negation, `neg:<n>` for a number, and back.
fn negated(x: &str) -> String {
    if let Some(n) = x.strip_prefix("neg:") {
        n.to_owned()
    } else if let Some(l) = x.strip_prefix("lit:") {
        match l.strip_prefix('-') {
            Some(p) => format!("lit:{p}"),
            None if l.parse::<f64>().is_ok_and(|v| v == 0.0) => x.to_owned(),
            None => format!("lit:-{l}"),
        }
    } else {
        format!("neg:{x}")
    }
}

/// `f(..).sw` with `sw` four lanes and `f(..)` one call (its first `(` closed by its last `)`): `(f(..), sw)`.
fn whole_call_swizzle(e: &str) -> Option<(&str, &str)> {
    let (head, sw) = e.rsplit_once(").")?;
    if sw.len() != 4 || !sw.chars().all(|c| matches!(c, 'x' | 'y' | 'z' | 'w')) {
        return None;
    }
    let base = &e[..=head.len()];
    let open = base.find('(')?;
    if !base[..open].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let mut depth = 0i32;
    for (i, ch) in base.char_indices().skip(open) {
        depth += i32::from(ch == '(') - i32::from(ch == ')');
        if depth == 0 && i + 1 != base.len() {
            return None;
        }
    }
    (depth == 0).then_some((base, sw))
}

/// One export lane's value on each path through the vertex shader ([`vs_export_values`]): a literal (`lit:<v>`) or
/// an interned value number. Two lanes with equal values on every path hold the same value at every vertex.
type PathValues = Vec<String>;

/// `-|a| > 0` is false for every `a` (NaN too): the Xenos idiom for a zero (`float4((-abs(a)) > (zero))`, or the
/// scalar `((-abs(a)) > 0.0 ? 1.0 : 0.0)`), with `zero` a literal or a `lit<N>` swizzle of zero lanes.
fn zero_idiom(e: &str, lits: &HashMap<String, [f64; 4]>) -> bool {
    let inner = e
        .strip_prefix("float4(")
        .and_then(|s| s.strip_suffix(')'))
        .or_else(|| e.strip_prefix('(').and_then(|s| s.strip_suffix(" ? 1.0 : 0.0)")));
    let Some(inner) = inner else { return false };
    let mut depth = 0i32;
    let mut split = None;
    for (i, ch) in inner.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            '>' if depth == 0 && inner[..i].ends_with(' ') && inner[i + 1..].starts_with(' ') => {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let Some(i) = split else { return false };
    let (l, r) = (inner[..i].trim(), inner[i + 1..].trim());
    let neg_abs = l.starts_with("((-abs(") && l.ends_with(")))") && {
        let body = &l[7..l.len() - 3];
        let mut d = 0i32;
        body.chars().all(|c| {
            d += i32::from(c == '(') - i32::from(c == ')');
            d >= 0
        }) && d == 0
    };
    let mut z = r;
    while let Some(s) = z.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        z = s.trim();
    }
    let zero = scalar_literal(z).is_some_and(|v| v.parse::<f64>().is_ok_and(|x| x == 0.0))
        || z.split_once('.').is_some_and(|(n, sw)| {
            lits.get(n)
                .is_some_and(|v| !sw.is_empty() && sw.chars().all(|c| v.get(comp_idx(c)).is_some_and(|x| *x == 0.0)))
        });
    neg_abs && zero
}

/// `RX-BC1-7`: the value of each `o.t<k>.<c>` a translated SM3 vertex shader exports, on every path through it. The
/// translator's text is straight-line `if (_cf <= N) {` blocks, forward jumps (`if (_cf <= N && (p0 == b)) { _cf = K;
/// }`) and predicated `if (p0 == b) {` blocks; every path is run (a fork per predicate value it tests, at most
/// `MAX_PATHS`) with value numbering: a register lane holds the number of what was last written to it, `max(x, x)`
/// is the console's move, and an expression is numbered by its text with every register lane it reads replaced by
/// that lane's number (`vN` / `sN` are written once, so their names stand). `None` for text it does not read (a loop,
/// a backward jump): the caller keeps the single-assignment analysis.
fn vs_export_values(vsrc: &str) -> Option<HashMap<(u32, char), PathValues>> {
    const MAX_PATHS: usize = 64;
    let lit_re = re(r"static const float4 (lit\d+) = float4\(([^)]*)\);");
    let mut lits: HashMap<String, [f64; 4]> = HashMap::new();
    for m in lit_re.captures_iter(vsrc) {
        let v: Vec<f64> = m[2].split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if let [a, b, c, d] = v[..] {
            lits.insert(m[1].to_owned(), [a, b, c, d]);
        }
    }
    let lines: Vec<&str> = vsrc.lines().collect();
    let start = lines.iter().position(|l| l.starts_with("V2P main("))?;
    let body: Vec<&str> = lines[start + 1..]
        .iter()
        .map(|l| l.trim())
        .filter(|t| {
            !t.is_empty()
                && !t.starts_with("float4 r0 ")
                && !t.starts_with("float ps ")
                && !t.starts_with("float firstNan")
                && !t.starts_with("float3 cubeDir")
                && !t.starts_with("V2P o ")
                && !t.starts_with("int _cf ")
        })
        .collect();
    let jump = re(r"(?m)^\s*if \(_cf <= (\d+) && \(p0 == (true|false)\)\) \{ _cf = (\d+); \}$");
    let block = re(r"^if \(_cf <= (\d+)\) \{$");
    let pblock = re(r"^if \(p0 == (true|false)\) \{$");
    let decl = re(r"^float4? ([vs]\d+) = (.*);$");
    // the console's move, `max(a, a)`: four lanes, one lane (a scalar `sN`) or the scalar `ps`
    let mov =
        re(r"^max\((\(?-?)(r\d+|ps)(?:\.([xyzw]{4}|[xyzw]))?\)?, (\(?-?)(r\d+|ps)(?:\.([xyzw]{4}|[xyzw]))?\)?\)$");
    let assign = re(r"^(o\.t(\d+)|o\.pos|r\d+|ps|a0|p0_next|p0)(?:\.([xyzw]{1,4}))? = (.*);$");
    let lane_of = re(r"^([vs]\d+)(?:\.([xyzw]{1,4}))?$");
    let reg_copy = re(r"^(r\d+|ps)(?:\.([xyzw]{1,4}))?$");
    let reg = re(r"\b(r\d+|ps|a0|p0_next|p0)\b(?:\.([xyzw]{1,4}))?");
    for m in jump.captures_iter(vsrc) {
        let (at, to): (u32, u32) = (m[1].parse().ok()?, m[3].parse().ok()?);
        if to <= at {
            return None;
        }
    }
    let mut intern: HashMap<String, usize> = HashMap::new();
    // per value number: does it vary from vertex to vertex (it reads `vin`, or a number that does)
    let mut vary: Vec<bool> = Vec::new();
    let number = re(r"#(\d+)");
    // one path under `assume` (a predicate value number -> its value); Err(number) asks for a fork on it. A path whose
    // `o.pos` is the same at every vertex (BFBC1's hidden material-mask parts: every lane a constant) draws nothing.
    type Path = (HashMap<(u32, char), String>, bool);
    let mut run = |assume: &HashMap<String, bool>| -> Result<Option<Path>, String> {
        let mut ids: HashMap<(String, char), String> = HashMap::new();
        let mut vec: HashMap<String, Vec<String>> = HashMap::new();
        let mut outs: HashMap<(u32, char), String> = HashMap::new();
        let mut cf = 0u32;
        let mut skip = 0usize;
        let get = |ids: &mut HashMap<(String, char), String>, r: &str, c: char| {
            // every register starts at zero (`float4 r0 = 0.0, ...`, `float ps = 0.0`, `p0 = false`)
            ids.entry((r.to_owned(), c))
                .or_insert_with(|| "lit:0.0".to_owned())
                .clone()
        };
        let mut pos: Vec<String> = Vec::new();
        let mut num = |s: String| -> String {
            let n = intern.len();
            let v = s.contains("vin.")
                || number.captures_iter(&s).any(|m| {
                    m[1].parse::<usize>()
                        .is_ok_and(|k| vary.get(k).copied().unwrap_or(true))
                });
            let k = *intern.entry(s).or_insert(n);
            if k == vary.len() {
                vary.push(v);
            }
            format!("#{k}")
        };
        for t in &body {
            if skip > 0 {
                if t.ends_with('{') && !t.ends_with('}') {
                    skip += 1;
                } else if *t == "}" {
                    skip -= 1;
                }
                continue;
            }
            let pred = |ids: &mut HashMap<(String, char), String>, want: bool| -> Result<bool, String> {
                let p = get(ids, "p0", 'x');
                if p == "lit:0.0" {
                    return Ok(!want);
                }
                assume.get(&p).map(|&v| v == want).ok_or(p)
            };
            if let Some(m) = jump.captures(t) {
                if cf <= m[1].parse::<u32>().unwrap_or(0) && pred(&mut ids, &m[2] == "true")? {
                    cf = m[3].parse().unwrap_or(0);
                }
                continue;
            }
            if let Some(m) = block.captures(t) {
                if cf > m[1].parse::<u32>().unwrap_or(0) {
                    skip = 1;
                }
                continue;
            }
            if let Some(m) = pblock.captures(t) {
                if !pred(&mut ids, &m[1] == "true")? {
                    skip = 1;
                }
                continue;
            }
            if *t == "}" || *t == "return o;" {
                continue;
            }
            if t.ends_with('{') || t.starts_with("if") || t.starts_with("for") || t.starts_with("while") {
                return Ok(None);
            }
            let subst = |ids: &mut HashMap<(String, char), String>, e: &str| -> String {
                let mut out = String::with_capacity(e.len());
                let mut last = 0;
                for m in reg.captures_iter(e) {
                    let whole = m.get(0).map_or(0..0, |g| g.range());
                    out.push_str(&e[last..whole.start]);
                    let r = &m[1];
                    let sw = if r.starts_with('r') {
                        m.get(2).map_or("xyzw", |g| g.as_str()).to_owned()
                    } else {
                        "x".to_owned()
                    };
                    let v: Vec<String> = sw.chars().map(|c| get(ids, r, c)).collect();
                    out.push('<');
                    out.push_str(&v.join(","));
                    out.push('>');
                    last = whole.end;
                }
                out.push_str(&e[last..]);
                out
            };
            if let Some(m) = decl.captures(t) {
                let e = &m[2];
                let v = if zero_idiom(e, &lits) {
                    vec!["lit:0.0".to_owned(); 4]
                } else if let Some(mm) = mov.captures(e)
                    && mm[1] == mm[4]
                    && mm[2] == mm[5]
                    && mm.get(3).map(|g| g.as_str()) == mm.get(6).map(|g| g.as_str())
                {
                    let neg = mm[1].contains('-');
                    let sw = match mm.get(3).map(|g| g.as_str()) {
                        Some(s) if s.len() == 4 => s.to_owned(),
                        Some(s) => s.repeat(4),
                        None if &mm[2] == "ps" => "xxxx".to_owned(),
                        None => "xyzw".to_owned(),
                    };
                    sw.chars()
                        .map(|c| {
                            let b = get(&mut ids, &mm[2], c);
                            if neg { negated(&b) } else { b }
                        })
                        .collect()
                } else if let Some((b, sw)) = whole_call_swizzle(e) {
                    // `f(..).xxxx`: lane c is lane sw[c] of the call
                    let s = subst(&mut ids, b);
                    sw.chars().map(|c| num(format!("{s}.{c}"))).collect()
                } else {
                    let s = subst(&mut ids, e);
                    "xyzw".chars().map(|c| num(format!("{s}.{c}"))).collect()
                };
                vec.insert(m[1].to_owned(), v);
                continue;
            }
            let Some(m) = assign.captures(t) else {
                return Ok(None);
            };
            let lhs = &m[1];
            let scalar_lhs = matches!(lhs, "ps" | "a0" | "p0_next" | "p0");
            let ls: Vec<char> = match m.get(3) {
                Some(g) => g.as_str().chars().collect(),
                None if scalar_lhs => vec!['x'],
                None => "xyzw".chars().collect(),
            };
            let rhs = &m[4];
            let mut vals: Vec<String> = Vec::with_capacity(ls.len());
            if let Some(lm) = lane_of.captures(rhs)
                && let Some(v) = vec.get(&lm[1])
            {
                // `vN.sw` / `sN`: lane i reads sw[i] (one lane: every lane), a bare `vN` lane i
                let sw: Vec<char> = lm.get(2).map_or_else(Vec::new, |g| g.as_str().chars().collect());
                for i in 0..ls.len() {
                    let k = match sw.len() {
                        0 if lm[1].starts_with('s') => 0,
                        0 => i,
                        1 => comp_idx(sw[0]),
                        n if n == ls.len() => comp_idx(sw[i]),
                        _ => return Ok(None),
                    };
                    vals.push(v.get(k).cloned().unwrap_or_default());
                }
            } else if let Some(rm) = reg_copy.captures(rhs) {
                // a register copy: lane i is the register's lane sw[i] (one lane: every lane; none: positional)
                let r = &rm[1];
                let sw: Vec<char> = rm
                    .get(2)
                    .map_or_else(|| "xyzw".chars().collect(), |g| g.as_str().chars().collect());
                for i in 0..ls.len() {
                    let c = match sw.len() {
                        _ if r == "ps" => 'x',
                        1 => sw[0],
                        n if n > i => sw[i],
                        _ => return Ok(None),
                    };
                    vals.push(get(&mut ids, r, c));
                }
            } else if let Some(l) = scalar_literal(rhs) {
                vals.extend(ls.iter().map(|_| format!("lit:{l}")));
            } else {
                let s = subst(&mut ids, rhs);
                if ls.len() == 1 {
                    vals.push(num(s));
                } else {
                    vals.extend(ls.iter().map(|c| num(format!("{s}.{c}"))));
                }
            }
            for (&c, val) in ls.iter().zip(vals) {
                if let Some(k) = m.get(2) {
                    outs.insert((k.as_str().parse().unwrap_or(0), c), val);
                } else if lhs == "o.pos" {
                    pos.push(val);
                } else {
                    ids.insert((lhs.to_owned(), c), val);
                }
            }
        }
        let still = !pos.is_empty()
            && pos.iter().all(|v| {
                number.captures_iter(v).all(|m| {
                    m[1].parse::<usize>()
                        .is_ok_and(|k| !vary.get(k).copied().unwrap_or(true))
                })
            });
        Ok(Some((outs, still)))
    };
    let mut paths: Vec<HashMap<(u32, char), String>> = Vec::new();
    let mut drawn: Vec<HashMap<(u32, char), String>> = Vec::new();
    let mut todo: Vec<HashMap<String, bool>> = vec![HashMap::new()];
    while let Some(a) = todo.pop() {
        match run(&a) {
            Ok(Some((o, still))) => {
                if !still {
                    drawn.push(o.clone());
                }
                paths.push(o);
            }
            Ok(None) => return None,
            Err(p) => {
                let mut t = a.clone();
                t.insert(p.clone(), true);
                todo.push(t);
                let mut f = a;
                f.insert(p, false);
                todo.push(f);
            }
        }
        if paths.len() + todo.len() > MAX_PATHS {
            return None;
        }
    }
    // a path that draws nothing exports nothing anyone sees: only the drawn paths are compared (all, if none is)
    if !drawn.is_empty() {
        paths = drawn;
    }
    let keys: BTreeSet<(u32, char)> = paths.iter().flat_map(|p| p.keys().copied()).collect();
    Some(
        keys.into_iter()
            .map(|k| {
                (
                    k,
                    paths
                        .iter()
                        .map(|p| p.get(&k).cloned().unwrap_or_else(|| "lit:0.0".into()))
                        .collect(),
                )
            })
            .collect(),
    )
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
/// `RX-BC1-7`: where the texts read ([`ps_live_lanes`], [`vs_export_values`]), liveness is lane-exact and lanes are
/// compared by value on every path that draws (a path whose `o.pos` is one point for every vertex, a hidden part, is
/// not compared): equal lanes share a slot, a lane that is a literal on every path is the pixel shader's own, and a
/// lane that is another's negation is recomputed in the pixel shader (`_t<k>.<c> = -p<j>.<c>`).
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
    let used: Vec<(u32, char)> = match ps_live_lanes(psrc, &pname) {
        // lanes in x, y, z, w order (a packed slot keeps its first lane's place)
        Some(s) => {
            let mut v: Vec<(u32, char)> = s.into_iter().collect();
            v.sort_by_key(|&(t, c)| (t, comp_idx(c)));
            v
        }
        None => collect_ps_used_components(psrc, &pname),
    };
    let values = vs_export_values(vsrc);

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
    // (lane, slot, negated): a negated lane is the pixel shader's own `-slot` (RX-BC1-7's recompute path)
    let mut unpack_map: Vec<((u32, char), usize, bool)> = Vec::new();
    // Dedupe key: (rhs_expr, max_reg_write_line_before_assignment) -> packed slot index
    let mut expr_to_slot: HashMap<(String, usize), usize> = HashMap::new();

    // RX-BC1-7: by value on every path (vs_export_values) where the vertex shader reads as straight-line blocks
    let mut by_value: HashMap<PathValues, usize> = HashMap::new();
    for key in used {
        if !written.contains(&key) {
            continue;
        }
        if let Some(vals) = &values {
            let Some(v) = vals.get(&key) else { continue };
            let lit = v.first().and_then(|x| x.strip_prefix("lit:"));
            if let Some(l) = lit
                && v.iter().all(|x| x == &v[0])
            {
                if l != "0.0" {
                    const_in_ps.insert(key, l.to_owned());
                }
                continue;
            }
            // RX-BC1-7: a lane that is another's negation on every path is recomputed in the pixel shader
            let neg: PathValues = v.iter().map(|x| negated(x)).collect();
            if let Some(&slot) = by_value.get(&neg) {
                unpack_map.push((key, slot, true));
                continue;
            }
            let slot = *by_value.entry(v.clone()).or_insert_with(|| {
                packed_slots.push(key);
                packed_slots.len() - 1
            });
            unpack_map.push((key, slot, false));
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
                    unpack_map.push((key, slot, false));
                    continue;
                }
                let slot = packed_slots.len();
                packed_slots.push(key);
                unpack_map.push((key, slot, false));
                expr_to_slot.insert(dkey, slot);
                continue;
            }
        }
        let slot = packed_slots.len();
        packed_slots.push(key);
        unpack_map.push((key, slot, false));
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
    for ((t, c), slot, neg) in &unpack_map {
        let sign = if *neg { "-" } else { "" };
        unpack.push_str(&format!(
            "\n    _t{t}.{c} = {sign}{pname}.p{}.{};",
            slot / 4,
            comps[slot % 4]
        ));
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
        let p = format!(
            "struct V2P {{\n{fields}}};\nPSOut main(V2P i) {{\n    r0 = i.t0.x + i.t10.x;\n    po.c0 = r0;\n    return po;\n}}"
        );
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
            (0..11)
                .map(|k| format!("    o.t{k} = vin.t0 + {k}.0;\n"))
                .collect::<String>()
        );
        let reads: String = (0..11).map(|k| format!("i.t{k} + ")).collect();
        let p = format!(
            "struct V2P {{\n{fields}}};\nPSOut main(V2P i) {{\n    r0 = {reads}0.0;\n    po.c0 = r0;\n    return po;\n}}"
        );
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
        let mut writes: String = (0..9).map(|k| format!("    r{k} = vin.t{k};\n")).collect();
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
        let p = format!(
            "struct V2P {{\n{fields}}};\nPSOut main(V2P i) {{\n    r0 = {reads}0.0;\n    po.c0 = r0;\n    return po;\n}}"
        );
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

    /// The translator's block shape (BFBC1's `MatMask` vertex shaders, `RX-BC1-7`): every export inside `if (_cf <= N)`,
    /// a forward jump on `p0`. Three exports of one shadow coordinate share their lanes, a lane written the same
    /// literal on both paths is folded, and a lane equal to another on one path only keeps its own slot.
    #[test]
    fn rx_bc1_7_exports_numbered_by_value_on_every_path() {
        let v = "static const float4 lit9 = float4(0.0, 1.0, 0.0, 0.0);\nV2P main(VIn vin) {
    float4 r0 = 0.0, r1 = 0.0, r2 = 0.0;
    float ps = 0.0; bool p0 = false; bool p0_next = false; int a0 = 0; float texLod = 0.0;
    V2P o = (V2P)0;
    int _cf = 0;
    if (_cf <= 0) {
        r0.x = float4(vin.t0).x;
        r0.y = float4(vin.t0).y;
        p0_next = (r0.x) != 0.0;
        p0 = p0_next;
    }
    if (_cf <= 1 && (p0 == true)) { _cf = 3; }
    if (_cf <= 2) {
        float4 v5 = float4(((-abs(r0.xxxx))) > (lit9.xxxx));
        r2.x = v5.x;
    }
    if (_cf <= 3) {
        float4 v6 = xdot4(sh[0], r0.xyyy).xxxx;
        r1.x = v6.x;
        float4 v7 = xdot4(sh[0], r0.xyyy).xxxx;
        r1.y = v7.y;
        float4 v8 = max(r1.xyxy, r1.xyxy);
        o.t0.x = v8.x;
        o.t0.y = v8.y;
        o.t0.z = 1.0;
        o.t0.w = v8.z;
        float4 v9 = max(r2.xxxx, r2.xxxx);
        o.t1.x = v9.x;
        o.t1.y = v8.x;
    }
    return o;
}";
        let vals = vs_export_values(v).unwrap();
        assert_eq!(vals[&(0, 'x')].len(), 2, "two paths");
        assert_eq!(vals[&(0, 'x')], vals[&(0, 'y')], "the same dot product");
        assert_eq!(vals[&(0, 'x')], vals[&(0, 'w')]);
        assert_eq!(vals[&(0, 'x')], vals[&(1, 'y')]);
        assert!(vals[&(0, 'z')].iter().all(|x| x == "lit:1.0"));
        // r2.x: the zero idiom on the path that runs block 2, never written on the other: 0 on both
        assert!(vals[&(1, 'x')].iter().all(|x| x == "lit:0.0"));
    }

    /// A path whose `o.pos` is one point for every vertex (a hidden part) draws nothing: lanes equal on every drawn
    /// path share a slot even where the hidden path tells them apart.
    #[test]
    fn rx_bc1_7_a_path_that_draws_nothing_is_not_compared() {
        let v = "V2P main(VIn vin) {
    V2P o = (V2P)0;
    int _cf = 0;
    if (_cf <= 0) {
        r0.x = float4(vin.t0).x;
        r2.x = float4(vin.t2).x;
        p0_next = (r0.x) != 0.0;
        p0 = p0_next;
    }
    if (_cf <= 1 && (p0 == true)) { _cf = 3; }
    if (_cf <= 2) {
        r1.x = float4(vin.t1).x;
        r1.y = float4(vin.t1).y;
        r2.x = float4(vin.t1).x;
        o.pos.x = r1.y;
    }
    if (_cf <= 3) {
        o.pos.y = 1.0;
        o.t0.x = r1.x;
        o.t0.y = r2.x;
    }
    return o;
}";
        let vals = vs_export_values(v).unwrap();
        assert_eq!(vals[&(0, 'x')].len(), 1, "the drawn path alone");
        assert_eq!(vals[&(0, 'x')], vals[&(0, 'y')]);
    }

    #[test]
    fn rx_bc1_7_a_backward_jump_is_not_read() {
        let v = "V2P main(VIn vin) {\n    V2P o = (V2P)0;\n    if (_cf <= 4 && (p0 == true)) { _cf = 1; }\n    return o;\n}";
        assert!(vs_export_values(v).is_none());
    }

    /// Lane by lane: a lane-wise `float4` reads only the lanes its result keeps; a dot product reads every lane it
    /// names; a write inside a conditional block kills nothing.
    #[test]
    fn rx_bc1_7_ps_liveness_is_lane_exact() {
        let p = "PSOut main(V2P i) {
    r0 = i.t0;
    r1 = i.t1;
    r2 = i.t2;
    float4 v3 = xmul(r0.xyzw, lit1.wwww);
    r4.x = v3.y;
    float4 v5 = xdot4(r1.xyzz, r1.xyzz).xxxx;
    if (p0 == true) {
        r2.x = v5.x;
    }
    oC0.x = r4.x + r2.x + r2.y;
    po.c0 = oC0;
    return po;
}";
        let live = ps_live_lanes(p, "i").unwrap();
        let want: BTreeSet<(u32, char)> = [(0, 'y'), (1, 'x'), (1, 'y'), (1, 'z'), (2, 'x'), (2, 'y')].into();
        assert_eq!(live, want);
    }

    /// The recompute path: a lane the vertex shader exports as another's negation (`max(-a, -a)`, the console's
    /// negated move) is not packed; the pixel shader negates the other's slot.
    #[test]
    fn rx_bc1_7_a_negated_lane_is_recomputed() {
        let fields: String = (0..11).map(|k| format!("    float4 t{k} : TEXCOORD{k};\n")).collect();
        let v = format!(
            "struct V2P {{\n    float4 pos : POSITION;\n{fields}}};\nV2P main(VIn vin) {{\n    V2P o = (V2P)0;\n    r0 = vin.t0;\n    float s1 = max((-r0.y), (-r0.y));\n    o.t0 = r0;\n    o.t10.x = s1;\n    return o;\n}}"
        );
        let p = format!(
            "struct V2P {{\n{fields}}};\nPSOut main(V2P i) {{\n    r0 = i.t0 + i.t10.xxxx;\n    po.c0 = r0;\n    return po;\n}}"
        );
        let (nv, np) = pack_interpolators(&v, &p).unwrap();
        assert!(nv.contains("o.p0.w = _t0.w;") && !nv.contains("o.p1"));
        assert!(np.contains("_t10.x = -i.p0.y;"));
        assert_eq!(negated(&negated("#3")), "#3");
        assert_eq!(negated("lit:0.0"), "lit:0.0");
        assert_eq!(negated("lit:-2.0"), "lit:2.0");
    }

    #[test]
    fn rx_bc1_7_zero_idiom() {
        let lits: HashMap<String, [f64; 4]> = [("lit2".to_owned(), [0.0, 1.0, 0.0, 3.0])].into();
        assert!(zero_idiom("float4(((-abs(r0.xxxx))) > (lit2.xzxx))", &lits));
        assert!(zero_idiom("(((-abs(r0.x))) > 0.0 ? 1.0 : 0.0)", &lits));
        assert!(!zero_idiom("float4(((-abs(r0.xxxx))) > (lit2.yyyy))", &lits));
        assert!(!zero_idiom("float4((abs(r0.xxxx)) > (lit2.xxxx))", &lits));
    }

    /// `XENOLITH_PACK_DUMPS=<folder>` of `pack_vs_*` / `pack_ps_*` (a build's `XENOLITH_HLSL_DUMP`): each pair's
    /// live lanes and packed slots, printed (a measuring aid, not a check).
    #[test]
    #[ignore = "reads a local dump folder"]
    #[allow(clippy::print_stdout, reason = "a measuring aid: it prints, it checks nothing")]
    fn rx_bc1_7_dump_counts() {
        let Some(dir) = std::env::var_os("XENOLITH_PACK_DUMPS") else {
            return;
        };
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        names.sort();
        for vp in names.iter().filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("pack_vs_"))
        }) {
            let pp = vp.with_file_name(
                vp.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .replace("pack_vs_", "pack_ps_"),
            );
            let (v, p) = (
                std::fs::read_to_string(vp).unwrap(),
                std::fs::read_to_string(&pp).unwrap(),
            );
            let live = ps_live_lanes(&p, "i").map(|s| s.len());
            let paths = vs_export_values(&v).map(|m| m.values().next().map_or(0, Vec::len));
            let got = pack_interpolators(&v, &p).map(|(nv, np)| {
                let packed = nv.matches("    o.p").count();
                (packed, np.matches("= -i.p").count())
            });
            println!("{}: live {live:?} paths {paths:?} -> {got:?}", vp.display());
        }
    }

    #[test]
    fn scr7b_traces_unswizzled_ps_reg_inits_for_per_channel_liveness() {
        // 11 interpolators (44 components) initialized as bare `r<k> = i.t<k>;` (as hlsl.rs emits),
        // where PS only reads `.xy` of t9 and t10 -> 40 live components fit in 10 TEXCOORDs.
        let fields: String = (0..11).map(|k| format!("    float4 t{k} : TEXCOORD{k};\n")).collect();
        let writes: String = (0..11).map(|k| format!("    o.t{k} = vin.t0 + {k}.0;\n")).collect();
        let v = format!(
            "struct V2P {{\n    float4 pos : POSITION;\n{fields}}};\nV2P main(VIn vin) {{\n    V2P o = (V2P)0;\n{writes}    return o;\n}}"
        );
        let inits: String = (0..11).map(|k| format!("    r{k} = i.t{k};\n")).collect();
        let mut body = String::new();
        for k in 0..9 {
            body.push_str(&format!("    r12 = r12 + r{k};\n"));
        }
        body.push_str("    r12.xy = r12.xy + r9.xy + r10.xy;\n");
        let p = format!(
            "struct V2P {{\n{fields}}};\nPSOut main(V2P i) {{\n{inits}{body}    po.c0 = r12;\n    return po;\n}}"
        );
        let (nv, _np) = pack_interpolators(&v, &p).unwrap();
        assert!(nv.contains("float4 p9 : TEXCOORD9;"));
        assert!(!nv.contains("TEXCOORD10"));
    }
}
