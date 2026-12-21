//! Notes which source this build comes from, so remora can tell what it runs and whether
//! its checkout has moved on: the commit, the branch, whether there were changes not yet
//! committed, and the folder of the checkout. Without git (or outside a checkout) the
//! notes stay empty and remora only knows its version.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().unwrap_or(root);
    // Windows writes a canonical path as \\?\C:\...; git and people want C:\...
    let at = root
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string();
    let commit = git(&["-C", &at, "rev-parse", "HEAD"]).unwrap_or_default();
    let branch = git(&["-C", &at, "rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    // Changes to tracked files only: a stray untracked file is not a different build.
    let dirty = git(&["-C", &at, "status", "--porcelain", "--untracked-files=no"])
        .is_some_and(|s| !s.is_empty());
    let source = if commit.is_empty() { String::new() } else { at };
    println!("cargo:rustc-env=REMORA_COMMIT={commit}");
    println!("cargo:rustc-env=REMORA_BRANCH={branch}");
    println!("cargo:rustc-env=REMORA_DIRTY={dirty}");
    println!("cargo:rustc-env=REMORA_SOURCE={source}");
    // Build again when the commit or the working files change.
    for file in [".git/HEAD", ".git/index", ".git/packed-refs"] {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    if !branch.is_empty() && branch != "HEAD" {
        let head = root.join(".git/refs/heads").join(&branch);
        println!("cargo:rerun-if-changed={}", head.display());
    }
}
