//! What this remora was built from, and updating it from that source checkout. remora is
//! built by its users from source; there are no downloads. So "is there an update" means
//! "has the branch this was built from moved on upstream", and updating means pulling it
//! and building again, in the user's own checkout.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The source of this build, as `build.rs` noted it.
#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    pub version: String,
    /// Full commit id; empty when built outside a git checkout.
    pub commit: String,
    pub branch: String,
    /// Built with changes that were not committed.
    pub dirty: bool,
    /// The checkout it was built in, when there is one.
    pub source: Option<PathBuf>,
}

impl Build {
    pub fn this() -> Build {
        let source = env!("REMORA_SOURCE");
        Build {
            version: env!("CARGO_PKG_VERSION").to_string(),
            commit: env!("REMORA_COMMIT").to_string(),
            branch: env!("REMORA_BRANCH").to_string(),
            dirty: env!("REMORA_DIRTY") == "true",
            source: (!source.is_empty()).then(|| PathBuf::from(source)),
        }
    }

    pub fn short(&self) -> &str {
        &self.commit[..self.commit.len().min(7)]
    }

    /// "remora 0.1.0 (main 1a2b3c4, with changes)", as `--version` says it.
    pub fn describe(&self) -> String {
        if self.commit.is_empty() {
            return format!("remora {}", self.version);
        }
        let changes = if self.dirty { ", with changes" } else { "" };
        format!(
            "remora {} ({} {}{changes})",
            self.version,
            self.branch,
            self.short()
        )
    }
}

/// Runs git in `dir` and returns what it printed, or what it said went wrong. Never asks
/// for a password: a fetch that would need one fails instead.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null());
    no_window(&mut cmd);
    let out = cmd.output().map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!("git {}: {said}", args.join(" ")))
    }
}

fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        // No console window flashing up beside remora's own.
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// How many commits the branch's upstream has that `commit` does not, after fetching.
/// One network call. An error when there is no upstream, no network or no git.
pub fn behind(source: &Path, commit: &str) -> Result<usize, String> {
    git(source, &["fetch", "--quiet"])?;
    let count = git(
        source,
        &["rev-list", "--count", &format!("{commit}..@{{u}}")],
    )?;
    count
        .parse()
        .map_err(|_| format!("git rev-list said {count:?}"))
}

/// What builds remora in a checkout, telling what it does as it goes.
pub type Builder<'a> = dyn Fn(&Path, &mut dyn FnMut(&str)) -> Result<(), String> + 'a;

/// A builder that can go to another thread.
pub type SharedBuilder =
    std::sync::Arc<dyn Fn(&Path, &mut dyn FnMut(&str)) -> Result<(), String> + Send + Sync>;

/// Why updating by itself would be wrong now, if it would: the checkout is not on the
/// branch this remora was built from (someone switched it, to try a pull request), or
/// holds changes not committed. Auto update never switches a branch.
pub fn auto_blocker(source: &Path, built_branch: &str) -> Option<String> {
    let branch = match git(source, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        Ok(branch) => branch,
        Err(e) => return Some(e),
    };
    if branch != built_branch {
        return Some(format!("the checkout is on {branch}, not {built_branch}"));
    }
    match git(source, &["status", "--porcelain", "--untracked-files=no"]) {
        Ok(changed) if !changed.is_empty() => {
            Some("the checkout has changes that are not committed".into())
        }
        Ok(_) => None,
        Err(e) => Some(e),
    }
}

/// Whether remora updates by itself, from `settings.json` in its state folder. Off when
/// the file or the entry is missing.
pub fn auto_update_on() -> bool {
    setting_on("auto_update")
}

/// Whether the agents' costs show, from `settings.json` in its state folder. Off when the
/// file or the entry is missing.
pub fn costs_on() -> bool {
    setting_on("costs")
}

/// Whether the small chart of remora's own load shows in the bottom line. On when the
/// file or the entry is missing: the owner chose it for everyone (#87).
pub fn meter_on() -> bool {
    setting("meter").unwrap_or(true)
}

/// Shows or hides that chart from now on.
pub fn set_meter(on: bool) -> Result<(), String> {
    set_setting("meter", on)
}

fn setting_on(key: &str) -> bool {
    setting(key).unwrap_or(false)
}

fn setting(key: &str) -> Option<bool> {
    let dir = crate::server::state_dir().ok()?;
    let text = std::fs::read_to_string(dir.join("settings.json")).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get(key).and_then(|a| a.as_bool()))
}

/// Turns updating by itself on or off; a running remora sees it at its next look.
pub fn set_auto_update(on: bool) -> Result<String, String> {
    set_setting("auto_update", on)?;
    Ok(match on {
        true => "auto update on: new commits are pulled, built and run once no agent is \
                 in a turn"
            .into(),
        false => "auto update off".into(),
    })
}

/// Turns the agents' costs on or off; a running remora sees it within seconds.
pub fn set_costs(on: bool) -> Result<String, String> {
    set_setting("costs", on)?;
    Ok(match on {
        true => "costs on: each agent's tile shows an estimate of what its conversation \
                 cost so far, at list prices (~$1.42)"
            .into(),
        false => "costs off".into(),
    })
}

fn set_setting(key: &str, on: bool) -> Result<(), String> {
    let dir = crate::server::state_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("settings.json");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let mut settings = match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    settings.insert(key.into(), serde_json::Value::Bool(on));
    let text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    std::fs::write(&file, text + "\n").map_err(|e| format!("{}: {e}", file.display()))
}

/// The titles of the commits from `from` to `to`, newest first: what an update brings.
pub fn titles(source: &Path, from: &str, to: &str) -> Vec<String> {
    git(source, &["log", "--format=%s", &format!("{from}..{to}")])
        .map(|text| text.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// Once after starting a newer remora than last time: what came in, as one line
/// ("updated to 1a2b3c4: fix the footer · add a search box"). Notes the commit that runs
/// now in the state folder, so the next start says nothing.
pub fn news_since_last_run() -> Option<String> {
    let build = Build::this();
    let file = crate::server::state_dir().ok()?.join("last-commit");
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    let before = before.trim().to_string();
    if build.commit.is_empty() || before == build.commit {
        return None;
    }
    let _ = std::fs::write(&file, &build.commit);
    news(
        build.source.as_deref()?,
        &before,
        &build.commit,
        build.short(),
    )
}

/// The line `news_since_last_run` shows, from the commits between two runs.
fn news(source: &Path, before: &str, now: &str, short: &str) -> Option<String> {
    if before.is_empty() {
        return None;
    }
    let came = titles(source, before, now);
    if came.is_empty() {
        return None;
    }
    let mut shown: Vec<String> = came.iter().take(3).cloned().collect();
    if came.len() > 3 {
        shown.push(format!("{} more", came.len() - 3));
    }
    Some(format!("updated to {short}: {}", shown.join(" \u{b7} ")))
}

/// Pulls the checkout's branch and builds remora again, telling `say` what it does.
/// Refuses a checkout with changes not committed, and a pull that is not a fast-forward:
/// those are the user's work. Returns the commit now checked out. Nothing is restarted;
/// the running remora goes on as it is.
pub fn update(source: &Path, build: &Builder, say: &mut dyn FnMut(&str)) -> Result<String, String> {
    let changed = git(source, &["status", "--porcelain", "--untracked-files=no"])?;
    if !changed.is_empty() {
        return Err(format!(
            "{} has changes that are not committed; commit or stash them, then update",
            source.display()
        ));
    }
    say("pulling");
    git(source, &["pull", "--ff-only", "--quiet"]).map_err(|e| {
        format!("{e}\nThe branch cannot simply move forward; pull it by hand, then update.")
    })?;
    say("building");
    build(source, say)?;
    git(source, &["rev-parse", "HEAD"])
}

/// The real build: the program, then the browser view. A browser view that cannot be
/// built (wasm target or wasm-bindgen missing) is said, not an error: the window works
/// without it.
pub fn cargo_build(source: &Path, say: &mut dyn FnMut(&str)) -> Result<(), String> {
    move_running_aside(source);
    let cargo = |args: &[&str]| -> Result<(), String> {
        let mut cmd = Command::new("cargo");
        cmd.current_dir(source).args(args);
        no_window(&mut cmd);
        let out = cmd.output().map_err(|e| format!("cannot run cargo: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = said.lines().rev().take(8).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        Err(format!(
            "cargo {} failed:\n{}",
            args.join(" "),
            tail.join("\n")
        ))
    };
    cargo(&["build", "--release", "-p", "remora"])?;
    if let Err(e) = cargo(&["xtask", "web"]) {
        say(&format!("the browser view was not rebuilt: {e}"));
    }
    Ok(())
}

/// Windows does not let a running program be overwritten, but it can be renamed. When
/// this remora runs from the very file the build writes, move it aside first. Only on
/// Windows: elsewhere the build replaces the running file in place, and moving it aside
/// leaves no program at that path for the whole build, so hooks that call it fail.
#[cfg(not(windows))]
fn move_running_aside(_source: &Path) {}

#[cfg(windows)]
fn move_running_aside(source: &Path) {
    let Ok(running) = std::env::current_exe() else {
        return;
    };
    let built = source
        .join("target/release")
        .join(format!("remora{}", std::env::consts::EXE_SUFFIX));
    if crate::git::same_dir(&running, &built) {
        let aside = built.with_extension("old");
        let _ = std::fs::remove_file(&aside);
        let _ = std::fs::rename(&built, &aside);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An upstream repository with one commit, and a clone of it.
    pub(crate) fn repos(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(crate::test_dir()).join(name);
        let _ = std::fs::remove_dir_all(&root);
        let (up, clone) = (root.join("up"), root.join("clone"));
        std::fs::create_dir_all(&up).unwrap();
        let run = |dir: &Path, args: &[&str]| git(dir, args).unwrap();
        run(&up, &["init", "--quiet", "-b", "main"]);
        commit(&up, "first");
        run(&root, &["clone", "--quiet", "up", "clone"]);
        (up, clone)
    }

    pub(crate) fn commit(dir: &Path, title: &str) {
        std::fs::write(dir.join("file.txt"), title).unwrap();
        git(dir, &["add", "file.txt"]).unwrap();
        let who = [
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
        ];
        let args: Vec<&str> = who
            .iter()
            .copied()
            .chain(["commit", "-q", "-m", title])
            .collect();
        git(dir, &args).unwrap();
    }

    #[test]
    fn a_build_says_where_it_comes_from() {
        let b = Build {
            version: "0.1.0".into(),
            commit: "1a2b3c4d5e6f".into(),
            branch: "main".into(),
            dirty: true,
            source: None,
        };
        assert_eq!(b.describe(), "remora 0.1.0 (main 1a2b3c4, with changes)");
        let bare = Build {
            commit: String::new(),
            ..b
        };
        assert_eq!(bare.describe(), "remora 0.1.0");
        // This build itself knows its version.
        assert_eq!(Build::this().version, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn new_commits_upstream_are_counted_and_an_update_brings_them() {
        let (up, clone) = repos("update-behind");
        let built = git(&clone, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(behind(&clone, &built).unwrap(), 0);
        commit(&up, "add a search box");
        commit(&up, "fix the footer");
        assert_eq!(behind(&clone, &built).unwrap(), 2);

        // The update pulls and builds, and says so.
        let mut said = Vec::new();
        let built_in = std::cell::RefCell::new(None);
        let fake = |dir: &Path, say: &mut dyn FnMut(&str)| {
            say("compiled");
            *built_in.borrow_mut() = Some(dir.to_path_buf());
            Ok(())
        };
        let now = update(&clone, &fake, &mut |s| said.push(s.to_string())).unwrap();
        assert_eq!(said, ["pulling", "building", "compiled"]);
        assert_eq!(built_in.borrow().as_deref(), Some(clone.as_path()));
        assert_eq!(now, git(&up, &["rev-parse", "HEAD"]).unwrap());
        assert_eq!(behind(&clone, &now).unwrap(), 0);
        assert_eq!(
            titles(&clone, &built, &now),
            ["fix the footer", "add a search box"]
        );
        // After restarting into it, once: what came in.
        assert_eq!(
            news(&clone, &built, &now, "abcdef1").as_deref(),
            Some("updated to abcdef1: fix the footer \u{b7} add a search box")
        );
        assert_eq!(news(&clone, "", &now, "abcdef1"), None);
        assert_eq!(news(&clone, &now, &now, "abcdef1"), None);
    }

    #[test]
    fn an_update_leaves_the_users_work_alone() {
        let (up, clone) = repos("update-refuses");
        let never =
            |_: &Path, _: &mut dyn FnMut(&str)| -> Result<(), String> { panic!("must not build") };
        // Changes not committed: refused, nothing pulled.
        std::fs::write(clone.join("file.txt"), "mine").unwrap();
        commit(&up, "theirs");
        let refused = update(&clone, &never, &mut |_| {}).unwrap_err();
        assert!(refused.contains("not committed"), "{refused}");
        assert_eq!(
            std::fs::read_to_string(clone.join("file.txt")).unwrap(),
            "mine"
        );

        // A commit of its own: no fast-forward, refused.
        commit(&clone, "mine");
        let refused = update(&clone, &never, &mut |_| {}).unwrap_err();
        assert!(refused.contains("pull it by hand"), "{refused}");
    }
}

#[cfg(test)]
mod real {
    use super::*;

    /// The whole update for real, in a fresh clone of this checkout set one commit back:
    /// pull, `cargo build --release`, `cargo xtask web`. Takes minutes, so only by hand:
    /// `cargo test -p remora --lib real_update -- --ignored`.
    #[test]
    #[ignore]
    fn real_update_pulls_and_builds_a_clone_one_commit_behind() {
        let here = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("real-update");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let clone = root.join("remora");
        git(
            &root,
            &["clone", "--quiet", &here.to_string_lossy(), "remora"],
        )
        .unwrap();
        git(&clone, &["reset", "--quiet", "--hard", "HEAD~1"]).unwrap();
        let before = git(&clone, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(behind(&clone, &before).unwrap(), 1);
        let mut said = Vec::new();
        let now = update(&clone, &cargo_build, &mut |s| {
            println!("{s}");
            said.push(s.to_string())
        })
        .unwrap();
        assert_ne!(now, before);
        let exe = format!("remora{}", std::env::consts::EXE_SUFFIX);
        assert!(clone.join("target/release").join(exe).is_file());
        println!("said: {said:?}");
    }
}
