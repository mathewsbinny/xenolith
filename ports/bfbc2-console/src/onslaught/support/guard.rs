//! The write guard of the restored stages (round ONS-RESTORE-1). The stages wrote into OPFOR's game copy; the driver
//! runs them on a scratch game whose unchanged folders are junctions into the player's PC install. Every write, pack,
//! unpack and delete the stages and their tools make goes through [`check`]: once the driver has named its roots
//! ([`allow`]), a path whose real location (junctions resolved) is outside them is refused, so nothing is ever
//! written through a junction into the PC install, the Xbox data or any other input.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

static ROOTS: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

/// The roots writes may go to from now on (their real locations); an empty list lifts the guard (unit tests).
pub fn allow(roots: &[PathBuf]) {
    let canon: Vec<PathBuf> = roots.iter().map(|r| real(r)).collect();
    if let Ok(mut g) = ROOTS.write() {
        *g = canon;
    }
}

/// The real location of `p`: its nearest existing ancestor with junctions resolved, the rest appended.
pub(crate) fn real(p: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut cur = p.to_path_buf();
    loop {
        if let Ok(c) = std::fs::canonicalize(&cur) {
            let mut out = c;
            for t in tail.iter().rev() {
                out.push(t);
            }
            return out;
        }
        match (cur.file_name().map(std::ffi::OsStr::to_os_string), cur.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                cur = parent.to_path_buf();
            }
            _ => return p.to_path_buf(),
        }
    }
}

fn key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// `Ok` when `p` may be written (or deleted): no roots named, or its real location is inside one of them.
///
/// # Errors
/// [`io::ErrorKind::PermissionDenied`] naming the path and where it really is.
pub fn check(p: &Path) -> io::Result<()> {
    let Ok(roots) = ROOTS.read() else {
        return Ok(());
    };
    check_in(&roots, p)
}

pub(crate) fn check_in(roots: &[PathBuf], p: &Path) -> io::Result<()> {
    if roots.is_empty() {
        return Ok(());
    }
    let r = real(p);
    let k = key(&r);
    if roots.iter().any(|root| {
        let rk = key(root);
        k == rk || k.starts_with(&format!("{}\\", rk.trim_end_matches('\\')))
    }) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "refused: {} is outside the restored port's output roots (really {})",
            p.display(),
            r.display()
        ),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn inside_and_outside() {
        let base = std::env::temp_dir().join(format!("ons-guard-{}", std::process::id()));
        std::fs::create_dir_all(base.join("a")).unwrap();
        assert!(check_in(&[], &base.join("anything")).is_ok(), "no roots: no guard");
        let roots = [real(&base.join("a"))];
        assert!(check_in(&roots, &base.join("a").join("x").join("y.bin")).is_ok());
        assert!(check_in(&roots, &base.join("b.bin")).is_err());
        assert!(
            check_in(&roots, &base.join("ab").join("c")).is_err(),
            "a sibling with the root's name as prefix"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }
}
