//! Build facts for `xenolith contract`'s `build` object (round ISK-1a): the git revision the binary was built from and
//! whether the work tree was clean. A build outside a git checkout, or with git missing, reports no revision and
//! `clean: false`, so a consumer never treats it as a clean build.
#![allow(clippy::print_stdout, reason = "a build script talks to cargo on stdout")]

use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

fn main() {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default();
    let manifest = Path::new(&manifest);
    let rev = git(manifest, &["rev-parse", "HEAD"]).filter(|r| r.len() == 40);
    // untracked files count as dirty too: a new module is untracked until it is added
    let status = git(manifest, &["--no-optional-locks", "status", "--porcelain"]);
    let clean = rev.is_some() && status.is_some_and(|s| s.is_empty());
    println!("cargo:rustc-env=XENOLITH_GIT_REV={}", rev.as_deref().unwrap_or(""));
    println!("cargo:rustc-env=XENOLITH_GIT_CLEAN={}", u8::from(clean));

    // run again when the commit or any workspace source changes (a directory is scanned recursively); not on the
    // index, which staging changes without changing a byte, and only on paths that exist (cargo reruns on a missing one)
    let mut git_paths = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    git_paths.extend(git(manifest, &["symbolic-ref", "-q", "HEAD"]));
    for p in &git_paths {
        if let Some(path) = git(manifest, &["rev-parse", "--git-path", p]).map(|p| manifest.join(p))
            && path.is_file()
        {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    let root = manifest.join("../..");
    for p in [
        "Cargo.toml",
        "Cargo.lock",
        "platform",
        "middleware",
        "engines",
        "ports",
        "apps",
    ] {
        println!("cargo:rerun-if-changed={}", root.join(p).display());
    }
}
