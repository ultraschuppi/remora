//! Notes which source this build comes from, so remora can tell what it runs and whether
//! its checkout has moved on: the commit, the branch, whether there were changes not yet
//! committed, and the folder of the checkout. Without git (or outside a checkout) the
//! notes stay empty and remora only knows its version.

//!
//! For Windows it also puts remora's icon into the program, where Explorer, the Start
//! menu and the taskbar look for it.

use std::process::Command;

#[allow(dead_code)]
#[path = "src/icon.rs"]
mod icon;

/// Writes the icon as a `.ico` and has the resource compiler link it into the programs.
#[cfg(windows)]
fn embed_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let ico = out.join("remora.ico");
    std::fs::write(&ico, icon::ico(&icon::ICO_SIZES)).expect("write the icon");
    let rc = out.join("remora.rc");
    let path = ico.display().to_string().replace('\\', "\\\\");
    std::fs::write(&rc, format!("1 ICON \"{path}\"\n")).expect("write the resource file");
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("compile the icon resource");
}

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
    #[cfg(windows)]
    embed_icon();
    println!("cargo:rerun-if-changed=src/icon.rs");
    // Build again when the commit or the working files change.
    for file in [".git/HEAD", ".git/index", ".git/packed-refs"] {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    if !branch.is_empty() && branch != "HEAD" {
        let head = root.join(".git/refs/heads").join(&branch);
        println!("cargo:rerun-if-changed={}", head.display());
    }
}
