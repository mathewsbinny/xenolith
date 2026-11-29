//! `d3dcompiler_47.dll`, loaded at run time (it ships with Windows 10 and later): `D3DCompile` and
//! `D3DGetInputSignatureBlob`, as `bfbc2-shader-tools/pcbuild.py` calls them through ctypes (the same flags, so the
//! same bytes). Compiles are remembered for the process by source, entry, profile and flags; the compiler is
//! deterministic, so a remembered result is the compile's.
//!
//! This is the crate's only `unsafe`: three foreign calls and the `ID3DBlob` vtable.
#![allow(
    unsafe_code,
    reason = "the foreign calls into d3dcompiler_47.dll and the ID3DBlob vtable"
)]

use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::sync::{Arc, Mutex, OnceLock};

/// `D3DCOMPILE_OPTIMIZATION_LEVEL3` (`pcbuild.FLAGS`).
pub const OPTIMIZATION_LEVEL3: u32 = 1 << 15;
/// `D3DCOMPILE_PREFER_FLOW_CONTROL`.
pub const PREFER_FLOW_CONTROL: u32 = 1 << 10;
/// `D3DCOMPILE_OPTIMIZATION_LEVEL1` (zero: the default level).
pub const OPTIMIZATION_LEVEL1: u32 = 0;
/// `D3DCOMPILE_OPTIMIZATION_LEVEL0`.
pub const OPTIMIZATION_LEVEL0: u32 = 1 << 14;
/// `D3DCOMPILE_OPTIMIZATION_LEVEL2`.
pub const OPTIMIZATION_LEVEL2: u32 = (1 << 14) | (1 << 15);

/// A failed compile: the compiler's message (`pcbuild.CompileError`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct CompileError(pub String);

type D3DCompileFn = unsafe extern "system" fn(
    *const c_void,
    usize,
    *const c_char,
    *const c_void,
    *const c_void,
    *const c_char,
    *const c_char,
    u32,
    u32,
    *mut *mut c_void,
    *mut *mut c_void,
) -> i32;
type SignatureFn = unsafe extern "system" fn(*const c_void, usize, *mut *mut c_void) -> i32;

struct Compiler {
    _lib: libloading::Library,
    compile: D3DCompileFn,
    signature: SignatureFn,
}

fn compiler() -> Result<&'static Compiler, CompileError> {
    static C: OnceLock<Result<Compiler, String>> = OnceLock::new();
    C.get_or_init(|| {
        // SAFETY: loading the system's d3dcompiler_47.dll runs its DllMain, which has no preconditions here.
        let lib = unsafe { libloading::Library::new("d3dcompiler_47.dll") }
            .map_err(|e| format!("d3dcompiler_47.dll: {e}"))?;
        // SAFETY: the two exports have these signatures (d3dcompiler.h).
        let compile = unsafe { lib.get::<D3DCompileFn>(b"D3DCompile\0") }.map_err(|e| format!("D3DCompile: {e}"))?;
        // SAFETY: as above.
        let signature = unsafe { lib.get::<SignatureFn>(b"D3DGetInputSignatureBlob\0") }
            .map_err(|e| format!("D3DGetInputSignatureBlob: {e}"))?;
        Ok(Compiler {
            compile: *compile,
            signature: *signature,
            _lib: lib,
        })
    })
    .as_ref()
    .map_err(|e| CompileError(e.clone()))
}

/// The bytes of an `ID3DBlob`, released after.
///
/// # Safety
/// `blob` is null or an `ID3DBlob` the caller owns one reference to.
unsafe fn take_blob(blob: *mut c_void) -> Vec<u8> {
    if blob.is_null() {
        return Vec::new();
    }
    type GetPtr = unsafe extern "system" fn(*mut c_void) -> *const u8;
    type GetSize = unsafe extern "system" fn(*mut c_void) -> usize;
    type Release = unsafe extern "system" fn(*mut c_void) -> u32;
    // SAFETY: an ID3DBlob starts with its vtable pointer: IUnknown's three entries, then GetBufferPointer and
    // GetBufferSize; the buffer is valid until the blob is released.
    unsafe {
        let vt = *blob.cast::<*const *const c_void>();
        let get_ptr: GetPtr = std::mem::transmute(*vt.add(3));
        let get_size: GetSize = std::mem::transmute(*vt.add(4));
        let release: Release = std::mem::transmute(*vt.add(2));
        let p = get_ptr(blob);
        let n = get_size(blob);
        let out = if p.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(p, n).to_vec()
        };
        release(blob);
        out
    }
}

/// `D3DCompile(src, entry, profile, flags)` -> bytecode (D3D9 tokens for `vs_3_0` / `ps_3_0`, DXBC for `4_0` / `5_0`).
///
/// # Errors
/// The compiler's message, or the DLL missing.
pub fn compile_uncached(src: &str, entry: &str, profile: &str, flags: u32) -> Result<Vec<u8>, CompileError> {
    let c = compiler()?;
    let name = c"translated.hlsl";
    let entry_c = CString::new(entry).map_err(|_| CompileError("entry has a NUL".into()))?;
    let profile_c = CString::new(profile).map_err(|_| CompileError("profile has a NUL".into()))?;
    let mut code: *mut c_void = std::ptr::null_mut();
    let mut err: *mut c_void = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call; the source is passed with its length (no terminator needed).
    let hr = unsafe {
        (c.compile)(
            src.as_ptr().cast(),
            src.len(),
            name.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            entry_c.as_ptr(),
            profile_c.as_ptr(),
            flags,
            0,
            &raw mut code,
            &raw mut err,
        )
    };
    // SAFETY: the compiler hands back owned blobs (or null).
    let msg = unsafe { take_blob(err) };
    // SAFETY: as above.
    let out = unsafe { take_blob(code) };
    if hr != 0 {
        return Err(CompileError(format!(
            "{profile} {entry}: {}",
            String::from_utf8_lossy(&msg)
        )));
    }
    Ok(out)
}

type Memo = Mutex<HashMap<(String, String, u32), Arc<Result<Vec<u8>, CompileError>>>>;

fn memo() -> &'static Memo {
    static M: OnceLock<Memo> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// [`compile_uncached`] remembered for the process (`pcbuild.compile_hlsl`'s memory cache), entry `main`.
///
/// # Errors
/// As [`compile_uncached`].
pub fn compile(src: &str, profile: &str, flags: u32) -> Result<Vec<u8>, CompileError> {
    let key = (src.to_owned(), profile.to_owned(), flags);
    if let Some(hit) = memo().lock().ok().and_then(|m| m.get(&key).cloned()) {
        return (*hit).clone();
    }
    let got = compile_uncached(src, "main", profile, flags);
    if let Ok(mut m) = memo().lock() {
        m.insert(key, Arc::new(got.clone()));
    }
    got
}

/// `D3DGetInputSignatureBlob(dxbc)`: a Dx10 / 11 vertex shader's input signature (`pcbuild.input_signature`).
///
/// # Errors
/// The call failed.
pub fn input_signature(dxbc: &[u8]) -> Result<Vec<u8>, CompileError> {
    let c = compiler()?;
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: the code slice is valid for the call.
    let hr = unsafe { (c.signature)(dxbc.as_ptr().cast(), dxbc.len(), &raw mut out) };
    // SAFETY: an owned blob or null.
    let sig = unsafe { take_blob(out) };
    if hr != 0 {
        return Err(CompileError("D3DGetInputSignatureBlob failed".into()));
    }
    Ok(sig)
}
