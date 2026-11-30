//! Tier 1 synthetic one-way golden ratchet for `x360-xenos-shader` (zero EA game assets).
//!
//! Locks exact disassembly, HLSL (Dx10/11 + SM3/Dx9 + `grad_from_base` + `absent_inputs` + forward jumps), and
//! CPU interpreter outputs against `tests/data/xenos_synthetic_golden.json`.
//!
//! - Default run (`cargo test -p x360-xenos-shader --test golden_ratchet`):
//!   Fails on any unexpected hash change or regression.
//! - Updating after an intentional improvement:
//!   `XENOLITH_UPDATE_GOLDENS=1 cargo test -p x360-xenos-shader --test golden_ratchet`
//!   (Refuses to drop any previously-passing case unless `XENOLITH_ALLOW_REGRESSION=1` is also set.)
#![allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_truncation
)]

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha1_smol::Sha1;
use x360_xenos_shader::disasm;
use x360_xenos_shader::exec;
use x360_xenos_shader::hlsl::{self, Interface};
use x360_xenos_shader::xenos;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct CaseGolden {
    status: String,
    disasm_sha1: String,
    hlsl_sha1: Option<String>,
    error: Option<String>,
    exec_color0_bits: Option<[u32; 4]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GoldenFile {
    schema: u32,
    cases: BTreeMap<String, CaseGolden>,
}

fn sha1_hex(text: &str) -> String {
    Sha1::from(text.as_bytes()).digest().to_string()
}

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("xenos_synthetic_golden.json")
}

/// A minimal pixel shader container with one `TEXCOORD0` interpolator in `r0`.
fn container(code: &[u32]) -> Vec<u8> {
    let interp = 0xf050;
    let hdr = [0, 4 * code.len() as u32, 0x0f0f, 0, 0, 1 << 5, 0, 1, interp];
    let vsize = 0x24 + 4 * hdr.len() as u32;
    let words = [0x102a_1100, vsize, 4 * code.len() as u32, 0, 0, 0, 0x24, 0, 0];
    let mut b = Vec::new();
    for w in words.iter().chain(&hdr).chain(code) {
        b.extend_from_slice(&w.to_be_bytes());
    }
    b
}

#[derive(Clone, Copy)]
enum Cf {
    Exec(u32, u32, u32),
    Jmp(u32, u32, u32),
}

const SETP: [u32; 3] = [29 << 26, 0, (2 << 24) | (7 << 29)];
const ADD: [u32; 3] = [1 | (0xf << 16) | (50 << 26), 0, 7 << 29];
const MUL: [u32; 3] = [1 | (0xf << 16) | (50 << 26), 0, (1 << 24) | (7 << 29)];
const OUT: [u32; 3] = [
    (1 << 15) | (0xf << 16) | (50 << 26),
    0,
    (2 << 24) | (7 << 29) | (1 << 16) | (1 << 8),
];

fn program(cfs: &[Cf], ins: &[[u32; 3]]) -> Vec<u8> {
    let slots = cfs.len().div_ceil(2) as u32;
    let mut enc: Vec<(u32, u32)> = cfs
        .iter()
        .map(|c| match *c {
            Cf::Exec(op, first, n) => ((slots + first) | (n << 12), op << 12),
            Cf::Jmp(target, kind, cond) => (
                target | (u32::from(kind == 1) << 13) | (u32::from(kind == 2) << 14),
                (11 << 12) | (cond << 10),
            ),
        })
        .collect();
    if enc.len() % 2 == 1 {
        enc.push((0, 0));
    }
    let mut code = Vec::new();
    for p in enc.chunks(2) {
        let (a, b) = (p[0], p[1]);
        code.extend([a.0, (a.1 & 0xffff) | ((b.0 & 0xffff) << 16), (b.0 >> 16) | (b.1 << 16)]);
    }
    for i in ins {
        code.extend(i);
    }
    container(&code)
}

fn eval_case(blob: &[u8], iface: &Interface, run_exec: bool) -> CaseGolden {
    let sh = xenos::parse(blob, Some(true)).expect("synthetic shader parses");
    let dis = disasm::body(&sh, false, true).join("\n");
    let disasm_sha1 = sha1_hex(&dis);
    let exec_color0_bits = if run_exec {
        let mut inputs = BTreeMap::new();
        inputs.insert(0, vec![[0.25, 0.5, 0.75, 1.0]]);
        let out = exec::run(&sh, &inputs, &BTreeMap::new(), &BTreeMap::new(), 1, None, None)
            .expect("synthetic shader executes");
        out.outputs
            .get(&0)
            .and_then(|v| v.first())
            .map(|px| px.map(f32::to_bits))
    } else {
        None
    };
    match hlsl::translate(&sh, iface) {
        Ok(src) => CaseGolden {
            status: "ok".into(),
            disasm_sha1,
            hlsl_sha1: Some(sha1_hex(&src)),
            error: None,
            exec_color0_bits,
        },
        Err(e) => CaseGolden {
            status: "err".into(),
            disasm_sha1,
            hlsl_sha1: None,
            error: Some(e.to_string()),
            exec_color0_bits,
        },
    }
}

fn build_current() -> GoldenFile {
    let linear = program(&[Cf::Exec(2, 0, 2)], &[ADD, OUT]);
    let nested = program(
        &[
            Cf::Exec(1, 0, 1),
            Cf::Jmp(3, 2, 1),
            Cf::Exec(1, 1, 1),
            Cf::Exec(2, 3, 1),
        ],
        &[SETP, ADD, MUL, OUT],
    );
    let if_else = program(
        &[
            Cf::Exec(1, 0, 1),
            Cf::Jmp(4, 2, 1),
            Cf::Exec(1, 1, 1),
            Cf::Jmp(5, 1, 0),
            Cf::Exec(1, 2, 1),
            Cf::Exec(2, 3, 1),
        ],
        &[SETP, ADD, MUL, OUT],
    );

    let dx10 = Interface::new(vec![0]);
    let mut sm3 = Interface::new(vec![0]);
    sm3.sm3 = true;
    let mut sm3_grad = sm3.clone();
    sm3_grad.grad_from_base = true;
    let mut absent = Interface::new(vec![0]);
    absent.absent_inputs = vec![2];

    let mut cases = BTreeMap::new();
    cases.insert("ps_linear_dx10".into(), eval_case(&linear, &dx10, true));
    cases.insert("ps_linear_sm3".into(), eval_case(&linear, &sm3, true));
    cases.insert("ps_linear_sm3_grad".into(), eval_case(&linear, &sm3_grad, false));
    cases.insert("ps_linear_absent_inputs".into(), eval_case(&linear, &absent, false));
    cases.insert("ps_nested_jmp_dx10".into(), eval_case(&nested, &dx10, true));
    cases.insert("ps_nested_jmp_sm3".into(), eval_case(&nested, &sm3, false));
    cases.insert("ps_forward_if_else_dx10".into(), eval_case(&if_else, &dx10, true));
    cases.insert("ps_forward_if_else_sm3".into(), eval_case(&if_else, &sm3, false));

    GoldenFile { schema: 1, cases }
}

#[test]
fn xenos_synthetic_golden_ratchet() {
    let path = golden_path();
    let current = build_current();
    let update = env::var("XENOLITH_UPDATE_GOLDENS").as_deref() == Ok("1");
    let allow_regression = env::var("XENOLITH_ALLOW_REGRESSION").as_deref() == Ok("1");

    if !path.exists() {
        assert!(
            update,
            "missing golden file {}; run with XENOLITH_UPDATE_GOLDENS=1 to create it",
            path.display()
        );
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, serde_json::to_string_pretty(&current).unwrap() + "\n").unwrap();
        return;
    }

    let baseline: GoldenFile =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).expect("valid xenos golden JSON");

    // One-way ratchet check: never allow a previously-passing case to disappear or turn into an error.
    let mut regressions = Vec::new();
    let mut diffs = Vec::new();
    for (name, base) in &baseline.cases {
        match current.cases.get(name) {
            None => regressions.push(format!("removed case `{name}`")),
            Some(cur) => {
                if base.status == "ok" && cur.status != "ok" {
                    regressions.push(format!("case `{name}` regressed from ok -> {}", cur.status));
                } else if cur != base {
                    diffs.push(format!(
                        "case `{name}` changed:\n  baseline: {base:?}\n  current:  {cur:?}"
                    ));
                }
            }
        }
    }
    let added: Vec<&String> = current
        .cases
        .keys()
        .filter(|k| !baseline.cases.contains_key(*k))
        .collect();

    assert!(
        regressions.is_empty() || allow_regression,
        "Xenos golden ratchet REGRESSION (blocked even with XENOLITH_UPDATE_GOLDENS=1):\n{}",
        regressions.join("\n")
    );

    if update {
        fs::write(&path, serde_json::to_string_pretty(&current).unwrap() + "\n").unwrap();
        return;
    }

    assert!(
        diffs.is_empty() && added.is_empty(),
        "Xenos golden mismatch (if intentional, re-run with XENOLITH_UPDATE_GOLDENS=1):\n{}\nadded: {added:?}",
        diffs.join("\n")
    );
}
