//! The link to Claude Code: hook commands report what an agent does, and remora turns that
//! into session states.
//!
//! How an event travels: Claude Code runs `remora hook` with the event as JSON on stdin.
//! That process appends one line to the file named in `REMORA_HOOK_FILE`, a variable remora
//! sets in every terminal it starts. The hub reads new lines and hands them to the session.
//! Outside a remora terminal the variable is missing and the command does nothing.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

pub const HOOK_FILE_VAR: &str = "REMORA_HOOK_FILE";

/// The events remora listens to. All of them only report; none answers for the user.
const EVENTS: [&str; 7] = [
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
];

/// The fields of an event that remora keeps. Prompts, tool input and transcripts stay out.
const KEPT: [&str; 6] = [
    "hook_event_name",
    "session_id",
    "cwd",
    "tool_name",
    "notification_type",
    "reason",
];

/// `remora hook`: called by Claude Code. Never prints, never fails, so it cannot disturb
/// the agent.
pub fn run_hook() {
    let Some(file) = std::env::var_os(HOOK_FILE_VAR) else {
        return;
    };
    let mut input = String::new();
    if std::io::stdin()
        .take(4 * 1024 * 1024)
        .read_to_string(&mut input)
        .is_err()
    {
        return;
    }
    let Some(line) = keep(&input) else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// One line for the hook file: the event reduced to the fields remora uses.
fn keep(input: &str) -> Option<String> {
    let Ok(Value::Object(event)) = serde_json::from_str::<Value>(input) else {
        return None;
    };
    let kept: Map<String, Value> = event
        .into_iter()
        .filter(|(k, v)| KEPT.contains(&k.as_str()) && v.is_string())
        .collect();
    let mut line = serde_json::to_string(&kept).ok()?;
    line.push('\n');
    Some(line)
}

fn our_hook(exe: &str) -> Value {
    json!({"type": "command", "command": exe, "args": ["hook"], "timeout": 5})
}

fn is_ours(hook: &Value) -> bool {
    let stem = hook
        .get("command")
        .and_then(Value::as_str)
        .and_then(|c| Path::new(c).file_stem())
        .map(|s| s.to_string_lossy().to_lowercase());
    let first_arg = hook.pointer("/args/0").and_then(Value::as_str);
    stem.as_deref() == Some("remora") && first_arg == Some("hook")
}

/// The `hooks` part of a Claude Code settings file that reports to remora.
pub fn fragment(exe: &str) -> Value {
    let mut hooks = Map::new();
    for event in EVENTS {
        hooks.insert(event.into(), json!([{"hooks": [our_hook(exe)]}]));
    }
    json!({ "hooks": hooks })
}

/// Takes remora's entries out of a settings document. Everything else stays as it is.
fn remove_ours(settings: &mut Value) {
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return;
    };
    for groups in hooks.values_mut() {
        let Some(groups) = groups.as_array_mut() else {
            continue;
        };
        for group in groups.iter_mut() {
            if let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                list.retain(|h| !is_ours(h));
            }
        }
        groups.retain(|g| {
            g.get("hooks")
                .and_then(Value::as_array)
                .is_none_or(|list| !list.is_empty())
        });
    }
    hooks.retain(|_, groups| groups.as_array().is_none_or(|g| !g.is_empty()));
    if hooks.is_empty() {
        settings.as_object_mut().unwrap().remove("hooks");
    }
}

fn add_ours(settings: &mut Value, exe: &str) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or("the settings file is not a JSON object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("\"hooks\" in the settings file is not an object")?;
    for event in EVENTS {
        hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or(format!(
                "\"hooks.{event}\" in the settings file is not a list"
            ))?
            .push(json!({"hooks": [our_hook(exe)]}));
    }
    Ok(())
}

/// Claude Code's own settings file of this user.
pub fn default_settings_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or("cannot find the home folder")?;
    Ok(PathBuf::from(home).join(".claude").join("settings.json"))
}

/// Adds (`install`) or removes remora's hook entries in a Claude Code settings file. Only
/// those entries change; the file is replaced in one step, and the first change keeps a
/// copy of the original beside it.
pub fn edit_settings(path: &Path, exe: &str, install: bool) -> Result<String, String> {
    let show = path.display();
    let original = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{show}: {e}")),
    };
    let mut settings: Value = match &original {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(text)
            .map_err(|e| format!("{show} is not valid JSON ({e}); nothing was changed"))?,
        _ => json!({}),
    };
    if !settings.is_object() {
        return Err(format!("{show} is not a JSON object; nothing was changed"));
    }
    remove_ours(&mut settings);
    if install {
        add_ours(&mut settings, exe)?;
    }
    let mut text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    text.push('\n');
    if original.as_deref() == Some(text.as_str()) {
        return Ok(format!("{show}: already up to date"));
    }
    if original.is_none() && !install {
        return Ok(format!("{show}: no such file, nothing to remove"));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let backup = path.with_extension("json.remora-backup");
    if let (Some(text), false) = (&original, backup.exists()) {
        std::fs::write(&backup, text).map_err(|e| format!("{}: {e}", backup.display()))?;
    }
    let temp = path.with_extension("json.remora-new");
    std::fs::write(&temp, &text).map_err(|e| format!("{}: {e}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|e| format!("{show}: {e}"))?;
    Ok(format!(
        "{show}: remora hooks {}",
        if install { "installed" } else { "removed" }
    ))
}

/// The git branch checked out in `dir` or the repository around it, read from git's own
/// files. None outside a repository and on a detached HEAD.
pub fn branch_of(dir: &Path) -> Option<String> {
    let dot_git = dir
        .ancestors()
        .map(|d| d.join(".git"))
        .find(|p| p.exists())?;
    // In a worktree `.git` is a file that points at the real folder.
    let git_dir = if dot_git.is_file() {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let target = Path::new(text.trim().strip_prefix("gitdir:")?.trim());
        dot_git.parent()?.join(target)
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    Some(head.trim().strip_prefix("ref: refs/heads/")?.to_string())
}

/// Finds Claude Code on the PATH. Returns the command line that starts it.
pub fn find_claude() -> Option<Vec<String>> {
    let path = std::env::var_os("PATH")?;
    let names: &[&str] = if cfg!(windows) {
        &["claude.exe", "claude.cmd", "claude.bat"]
    } else {
        &["claude"]
    };
    for dir in std::env::split_paths(&path) {
        for name in names {
            let file = dir.join(name);
            if file.is_file() {
                let file = file.to_string_lossy().to_string();
                // A .cmd or .bat shim cannot be started directly; it needs the shell.
                return Some(if file.ends_with(".exe") || !cfg!(windows) {
                    vec![file]
                } else {
                    vec!["cmd.exe".into(), "/c".into(), file]
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str, content: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join("remora-test").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        if let Some(content) = content {
            std::fs::write(&file, content).unwrap();
        }
        file
    }

    const THEIRS: &str = r#"{
  "model": "opus",
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "say done"
          }
        ]
      }
    ],
    "PreCompact": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "echo compact"
          }
        ]
      }
    ]
  },
  "permissions": {
    "allow": [
      "Bash(ls:*)"
    ]
  }
}
"#;

    #[test]
    fn install_then_uninstall_gives_back_the_same_file() {
        let file = temp_file("roundtrip", Some(THEIRS));
        edit_settings(&file, "/opt/remora", true).unwrap();
        let installed: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        // Their entries are still there, in their place, and ours come after.
        assert_eq!(installed["model"], "opus");
        assert_eq!(
            installed["hooks"]["Stop"][0]["hooks"][0]["command"],
            "say done"
        );
        assert_eq!(
            installed["hooks"]["Stop"][1]["hooks"][0]["command"],
            "/opt/remora"
        );
        assert_eq!(
            installed["hooks"]["PreCompact"].as_array().unwrap().len(),
            1
        );
        for event in EVENTS {
            assert!(installed["hooks"][event]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| is_ours(&g["hooks"][0])));
        }
        edit_settings(&file, "/opt/remora", false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), THEIRS);
    }

    #[test]
    fn installing_twice_changes_nothing_the_second_time() {
        let file = temp_file("twice", Some(THEIRS));
        edit_settings(&file, "/opt/remora", true).unwrap();
        let once = std::fs::read_to_string(&file).unwrap();
        let said = edit_settings(&file, "/opt/remora", true).unwrap();
        assert!(said.contains("already up to date"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), once);
        // A moved app replaces its old entries instead of adding more.
        edit_settings(&file, "/elsewhere/remora", true).unwrap();
        let moved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(moved["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(
            moved["hooks"]["Stop"][1]["hooks"][0]["command"],
            "/elsewhere/remora"
        );
    }

    #[test]
    fn the_first_change_keeps_a_copy_of_the_original() {
        let file = temp_file("backup", Some(THEIRS));
        edit_settings(&file, "/opt/remora", true).unwrap();
        edit_settings(&file, "/opt/remora", false).unwrap();
        edit_settings(&file, "/opt/remora", true).unwrap();
        let backup = file.with_extension("json.remora-backup");
        assert_eq!(std::fs::read_to_string(backup).unwrap(), THEIRS);
    }

    #[test]
    fn the_branch_is_read_from_a_repository_a_subfolder_and_a_worktree() {
        let root = temp_file("branch", None).parent().unwrap().to_path_buf();
        let repo = root.join("shop");
        std::fs::create_dir_all(repo.join(".git/worktrees/fix")).unwrap();
        std::fs::create_dir_all(repo.join("src/api")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(branch_of(&repo).as_deref(), Some("main"));
        assert_eq!(branch_of(&repo.join("src/api")).as_deref(), Some("main"));
        let head = repo.join(".git/worktrees/fix/HEAD");
        std::fs::write(head, "ref: refs/heads/feat/fix-auth\n").unwrap();
        let tree = root.join("shop-fix");
        std::fs::create_dir_all(&tree).unwrap();
        let link = format!("gitdir: {}\n", repo.join(".git/worktrees/fix").display());
        std::fs::write(tree.join(".git"), link).unwrap();
        assert_eq!(branch_of(&tree).as_deref(), Some("feat/fix-auth"));
        // A detached HEAD names no branch.
        std::fs::write(repo.join(".git/HEAD"), "4f2a9c0d\n").unwrap();
        assert_eq!(branch_of(&repo), None);
    }

    #[test]
    fn only_the_fields_remora_uses_are_passed_on() {
        let line = keep(
            r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","cwd":"/w",
                "tool_input":{"command":"cat secrets"},"prompt":"private",
                "transcript_path":"/t.jsonl","reason":7}"#,
        )
        .unwrap();
        assert_eq!(
            line,
            "{\"hook_event_name\":\"PreToolUse\",\"tool_name\":\"Bash\",\"cwd\":\"/w\"}\n"
        );
        assert_eq!(keep("not json"), None);
        assert_eq!(keep("[1]"), None);
    }

    #[test]
    fn a_broken_settings_file_is_left_alone() {
        let file = temp_file("broken", Some("{ not json"));
        assert!(edit_settings(&file, "/opt/remora", true).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
        let list = temp_file("list", Some("[1, 2]"));
        assert!(edit_settings(&list, "/opt/remora", true).is_err());
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "[1, 2]");
    }

    #[test]
    fn a_missing_file_is_created_on_install_and_not_on_uninstall() {
        let file = temp_file("missing", None);
        edit_settings(&file, "/opt/remora", false).unwrap();
        assert!(!file.exists());
        edit_settings(&file, "/opt/remora", true).unwrap();
        let made: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(made, fragment("/opt/remora"));
        edit_settings(&file, "/opt/remora", false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}\n");
    }
}
