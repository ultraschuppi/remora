//! What `default` means: the model Claude Code takes when remora passes no `--model` (#145).
//! Found the way Claude Code looks for it, first hit wins; read only, never written.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Where the model for `default` came from, and what it is, as written there.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolved {
    /// Set: in `ANTHROPIC_MODEL` or a settings file.
    Set(String),
    /// Nothing sets it, but the newest conversation ran on this one. Seen, not promised:
    /// the plan or the account can change it.
    Last(String),
    /// Nothing to go by.
    Unknown,
}

impl Resolved {
    /// What goes in the brackets after `default`.
    pub fn label(&self) -> String {
        match self {
            Resolved::Set(m) => m.clone(),
            Resolved::Last(m) => format!("last: {m}"),
            Resolved::Unknown => "Claude Code's own".into(),
        }
    }
}

/// The model for `default` in `worktree`: `ANTHROPIC_MODEL` (`env`), then `model` in the
/// worktree's `.claude/settings.local.json` (only with `local`: a new worktree off this one
/// does not get that file) and `.claude/settings.json`, then in
/// `settings.json` of Claude Code's own folder (`claude`). `last` is the model the newest
/// conversation ran on (`last_model`), asked for only when nothing sets one. A missing or
/// broken file counts as one that sets nothing.
pub fn resolve(
    env: Option<&str>,
    worktree: Option<&Path>,
    local: bool,
    claude: Option<&Path>,
    last: impl FnOnce() -> Option<String>,
) -> Resolved {
    let set = |m: &str| Some(m.trim().to_string()).filter(|m| !m.is_empty());
    if let Some(m) = env.and_then(set) {
        return Resolved::Set(m);
    }
    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(dir) = worktree {
        if local {
            files.push(dir.join(".claude").join("settings.local.json"));
        }
        files.push(dir.join(".claude").join("settings.json"));
    }
    if let Some(dir) = claude {
        files.push(dir.join("settings.json"));
    }
    for file in files {
        if let Some(m) = model_in(&file) {
            return Resolved::Set(m);
        }
    }
    match last() {
        Some(m) => Resolved::Last(m),
        None => Resolved::Unknown,
    }
}

/// `model` of a settings file, if it is there and a non-empty string.
fn model_in(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let m = value["model"].as_str()?.trim();
    (!m.is_empty()).then(|| m.to_string())
}

/// How much of the end of a transcript is read for its last reply.
const TAIL: u64 = 1 << 20;

/// The model of the newest reply in the newest transcript under `projects`
/// (`<projects>/<folder>/<conversation>.jsonl`).
pub fn last_model(projects: &Path) -> Option<String> {
    let newest = std::fs::read_dir(projects)
        .ok()?
        .filter_map(|e| std::fs::read_dir(e.ok()?.path()).ok())
        .flatten()
        .filter_map(|e| {
            let e = e.ok()?;
            let path = e.path();
            let time = e.metadata().ok()?.modified().ok()?;
            path.extension()
                .is_some_and(|x| x == "jsonl")
                .then_some((time, path))
        })
        .max()?
        .1;
    let mut file = std::fs::File::open(newest).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    last_reply_model(&String::from_utf8_lossy(&bytes))
}

/// The model of the last reply in transcript lines. Lines cut off or not JSON are
/// passed over; so are notes Claude Code writes itself (`<synthetic>`).
fn last_reply_model(text: &str) -> Option<String> {
    text.lines().rev().find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        if v["type"] != "assistant" {
            return None;
        }
        let m = v["message"]["model"].as_str()?.trim();
        (!m.is_empty() && m != "<synthetic>").then(|| m.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up home and worktree in a folder of its own.
    struct Place {
        root: PathBuf,
    }

    impl Place {
        fn new(name: &str) -> Place {
            let root = std::env::temp_dir()
                .join(crate::test_dir())
                .join(format!("model-{name}"));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("home/.claude")).unwrap();
            std::fs::create_dir_all(root.join("shop/.claude")).unwrap();
            std::fs::create_dir_all(root.join("docs")).unwrap();
            Place { root }
        }
        fn write(&self, file: &str, text: &str) {
            let path = self.root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        fn claude(&self) -> PathBuf {
            self.root.join("home/.claude")
        }
        fn at(&self, env: Option<&str>, worktree: &str, last: Option<&str>) -> Resolved {
            let claude = self.claude();
            let tree = self.root.join(worktree);
            resolve(env, Some(&tree), true, Some(&claude), || {
                last.map(str::to_string)
            })
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_first_that_sets_a_model_wins() {
        let p = Place::new("order");
        let set = |m: &str| Resolved::Set(m.to_string());
        p.write("home/.claude/settings.json", r#"{"model": "opus"}"#);
        assert_eq!(p.at(None, "shop", None), set("opus"), "the user's own");
        assert_eq!(
            p.at(None, "docs", None),
            set("opus"),
            "a worktree without settings"
        );
        p.write(
            "shop/.claude/settings.json",
            r#"{"model": "sonnet", "x": 1}"#,
        );
        assert_eq!(p.at(None, "shop", None), set("sonnet"), "the project's");
        assert_eq!(
            p.at(None, "docs", None),
            set("opus"),
            "another worktree keeps the user's"
        );
        p.write(
            "shop/.claude/settings.local.json",
            r#"{"model":"claude-haiku-4-5"}"#,
        );
        assert_eq!(
            p.at(None, "shop", None),
            set("claude-haiku-4-5"),
            "local, as written"
        );
        let (claude, shop) = (p.claude(), p.root.join("shop"));
        let off = resolve(None, Some(&shop), false, Some(&claude), || None);
        assert_eq!(
            off,
            set("sonnet"),
            "a new worktree off it has no local file"
        );
        assert_eq!(
            p.at(Some("fable"), "shop", None),
            set("fable"),
            "the environment"
        );
        assert_eq!(
            p.at(Some(" "), "shop", None),
            set("claude-haiku-4-5"),
            "an empty one"
        );
    }

    #[test]
    fn a_broken_or_missing_file_sets_nothing() {
        let p = Place::new("broken");
        p.write("shop/.claude/settings.local.json", "{ not json");
        p.write("shop/.claude/settings.json", r#"{"model": 3}"#);
        p.write("home/.claude/settings.json", r#"{"model": ""}"#);
        assert_eq!(
            p.at(None, "shop", Some("claude-sonnet-5-5")),
            Resolved::Last("claude-sonnet-5-5".into())
        );
        assert_eq!(p.at(None, "shop", None), Resolved::Unknown);
        assert_eq!(p.at(None, "nowhere", None), Resolved::Unknown);
        // The newest conversation is looked at only when nothing is set.
        p.write("home/.claude/settings.json", r#"{"model": "opus"}"#);
        let claude = p.claude();
        let asked = std::cell::Cell::new(false);
        let r = resolve(None, None, true, Some(&claude), || {
            asked.set(true);
            None
        });
        assert_eq!(r, Resolved::Set("opus".into()));
        assert!(!asked.get());
    }

    #[test]
    fn labels_say_what_is_set_and_what_was_only_seen() {
        assert_eq!(Resolved::Set("opus".into()).label(), "opus");
        assert_eq!(Resolved::Last("sonnet".into()).label(), "last: sonnet");
        assert_eq!(Resolved::Unknown.label(), "Claude Code's own");
    }

    #[test]
    fn the_last_model_is_the_newest_reply_of_the_newest_transcript() {
        let p = Place::new("last");
        let projects = p.root.join("home/.claude/projects");
        assert_eq!(last_model(&projects), None, "no projects folder");
        let reply =
            |m: &str| format!(r#"{{"type":"assistant","message":{{"model":"{m}","content":[]}}}}"#);
        let old = format!("{}\n", reply("claude-haiku-4-5"));
        p.write("home/.claude/projects/a/one.jsonl", &old);
        // Some time between the two, so their times differ on every file system.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let new = format!(
            "{}\n{}\n{}\n{}\n{{\"type\":\"user\",\"message\":{{}}}}\n{{\"type\":\"assist",
            reply("claude-opus-5-5"),
            reply("claude-sonnet-5-5"),
            reply("<synthetic>"),
            "not json",
        );
        p.write("home/.claude/projects/b/two.jsonl", &new);
        p.write(
            "home/.claude/projects/b/notes.txt",
            "newer, but no transcript",
        );
        assert_eq!(last_model(&projects).as_deref(), Some("claude-sonnet-5-5"));
    }
}
