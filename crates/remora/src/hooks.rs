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

/// Set for a Claude Code that remora started again after a restart: the conversation it
/// resumed. The hook then tells that conversation what happened (`restart_notice`).
pub const RESTARTED_VAR: &str = "REMORA_RESTARTED";

const RESTART_NOTICE: &str = "remora, the terminal app this session runs in, was restarted \
and resumed this conversation in a new process. Background work from before (subagents, \
background commands, watch loops) may have stopped without a word: check it before relying \
on it. Process ids and message socket paths noted before are out of date, for this session \
and for others in remora: address other sessions by name.";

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

/// `remora hook`: called by Claude Code. Never fails, so it cannot disturb the agent, and
/// prints only the notice to a conversation resumed after a restart.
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
    let resumed = std::env::var(RESTARTED_VAR).ok();
    if let Some(notice) = resumed.and_then(|id| restart_notice(&input, &id)) {
        let _ = writeln!(std::io::stdout(), "{notice}");
    }
}

/// What the hook answers when the conversation `resumed` starts again after a restart:
/// a note for the agent's context. It starts no turn. Nothing for any other event, nor
/// for another conversation (a `/clear`, or a Claude Code started by this one).
fn restart_notice(input: &str, resumed: &str) -> Option<String> {
    let event: Value = serde_json::from_str(input).ok()?;
    let is = |key: &str, want: &str| event.get(key).and_then(Value::as_str) == Some(want);
    let ours = is("hook_event_name", "SessionStart")
        && is("source", "resume")
        && is("session_id", resumed);
    ours.then(|| {
        json!({"hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": RESTART_NOTICE,
        }})
        .to_string()
    })
}

/// One line for the hook file: the event reduced to the fields remora uses. Of a Bash
/// command that ran, only the folders of worktrees it added are kept
/// (`worktrees_added`), never the command itself.
fn keep(input: &str) -> Option<String> {
    let Ok(Value::Object(event)) = serde_json::from_str::<Value>(input) else {
        return None;
    };
    // `get`, never `[]`: indexing a Map panics on a missing key, and most events have no
    // tool at all.
    let text = |key: &str| event.get(key).and_then(Value::as_str);
    let ran_bash =
        text("hook_event_name") == Some("PostToolUse") && text("tool_name") == Some("Bash");
    let command = event
        .get("tool_input")
        .and_then(|i| i.get("command"))
        .and_then(Value::as_str);
    let touched = ran_bash && command.is_some_and(touches_pr);
    let added = match (command, text("cwd")) {
        (Some(command), Some(cwd)) if ran_bash => worktrees_added(command, Path::new(cwd)),
        _ => Vec::new(),
    };
    // How much still runs or is scheduled behind a turn that ended; never what.
    let background: usize = ["background_tasks", "session_crons"]
        .iter()
        .filter_map(|key| event.get(*key)?.as_array().map(Vec::len))
        .sum();
    let mut kept: Map<String, Value> = event
        .into_iter()
        .filter(|(k, v)| KEPT.contains(&k.as_str()) && v.is_string())
        .collect();
    if !added.is_empty() {
        let added: Vec<String> = added.iter().map(|d| d.to_string_lossy().into()).collect();
        kept.insert("worktrees_added".into(), json!(added));
    }
    // A push or a `gh pr` command changes what the pull request shows: say only that.
    if touched {
        kept.insert("pr_touched".into(), json!(true));
    }
    if background > 0 {
        kept.insert("background".into(), json!(background));
    }
    let mut line = serde_json::to_string(&kept).ok()?;
    line.push('\n');
    Some(line)
}

/// Whether a shell command pushes commits or works on a pull request (`git push`,
/// `gh pr ...`), so the pull request may look different now.
pub fn touches_pr(command: &str) -> bool {
    command
        .split(['\n', ';', '|', '&'])
        .map(|part| part.split_whitespace().collect::<Vec<_>>())
        .any(|words| {
            let at = |i: usize| words.get(i).copied().unwrap_or("");
            match at(0) {
                "gh" => at(1) == "pr",
                // `git -C DIR push`, `git -c k=v push`: the first word not an option or
                // an option's value.
                "git" => {
                    let mut i = 1;
                    while at(i).starts_with('-') {
                        i += if matches!(at(i), "-C" | "-c") { 2 } else { 1 };
                    }
                    at(i) == "push"
                }
                _ => false,
            }
        })
}

/// The folders a shell command adds worktrees in, with `git worktree add`, as far as
/// they can be read from the command alone: written out, relative to `cwd`, to a
/// `cd DIR` before it, or to `git -C DIR`. A folder in a variable, `~` or a command
/// substitution is not read: no folder rather than a guess.
pub fn worktrees_added(command: &str, cwd: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    // Where the shell is, as far as is known.
    let mut here = Some(cwd.to_path_buf());
    let plain = |word: &str| !word.contains(['$', '`', '~', '*', '?']);
    for part in command.split(['\n', ';', '|', '&']) {
        let words = shell_words(part);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["cd", dir] if plain(dir) => here = here.map(|h| h.join(dir)),
            ["cd", ..] => here = None,
            ["git", rest @ ..] => {
                let mut base = here.clone();
                let mut i = 0;
                // git's own options, before the subcommand.
                while let Some(word) = rest.get(i) {
                    match *word {
                        "-C" => {
                            let dir = rest.get(i + 1).copied().filter(|d| plain(d));
                            base = base.zip(dir).map(|(b, d)| b.join(d));
                            i += 2;
                        }
                        "-c" => i += 2,
                        w if w.starts_with('-') => i += 1,
                        _ => break,
                    }
                }
                if rest.get(i..i + 2) != Some(&["worktree", "add"][..]) {
                    continue;
                }
                let mut args = rest[i + 2..].iter();
                let mut path = None;
                while let Some(arg) = args.next() {
                    match *arg {
                        "-b" | "-B" | "--reason" => {
                            args.next();
                        }
                        "--" => {
                            path = args.next().copied();
                            break;
                        }
                        a if a.starts_with('-') => {}
                        a => {
                            path = Some(a);
                            break;
                        }
                    }
                }
                if let (Some(base), Some(path)) = (&base, path.filter(|p| plain(p))) {
                    found.push(base.join(path));
                }
            }
            _ => {}
        }
    }
    found
}

/// The words of one simple shell command, with plain quotes taken off.
fn shell_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.get_or_insert_with(String::new).push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_with(String::new);
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, c) => word.get_or_insert_with(String::new).push(c),
        }
    }
    words.extend(word);
    words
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

/// Finds Claude Code on the PATH. Returns the command line that starts it.
pub fn find_claude() -> Option<Vec<String>> {
    // Named outright, for a Claude Code that is not on the PATH.
    if let Some(program) = std::env::var_os("REMORA_CLAUDE").filter(|p| !p.is_empty()) {
        return Some(vec![program.to_string_lossy().to_string()]);
    }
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

/// Claude Code's own folder: `CLAUDE_CONFIG_DIR`, else `.claude` in the home folder.
pub fn claude_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".claude"))
}

/// Every running process as (process, parent).
pub fn processes() -> Vec<(u32, u32)> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    system
        .processes()
        .iter()
        .filter_map(|(pid, p)| Some((pid.as_u32(), p.parent()?.as_u32())))
        .collect()
}

/// Every running process as (process, parent, started at in seconds since 1970).
pub fn processes_born() -> Vec<(u32, u32, u64)> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    system
        .processes()
        .iter()
        .filter_map(|(pid, p)| Some((pid.as_u32(), p.parent()?.as_u32(), p.start_time())))
        .collect()
}

/// Ends these processes at once (SIGKILL; TerminateProcess on Windows), each given as
/// (process, started at) from `processes_born`. One whose number now belongs to a
/// process started at another time is left alone: the one meant has ended, and its
/// number went to another.
pub fn kill_processes(procs: impl IntoIterator<Item = (u32, u64)>) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let Ok(mut system) = System::new() else {
        return;
    };
    let procs: Vec<(Pid, u64)> = procs
        .into_iter()
        .map(|(pid, born)| (Pid::from_u32(pid), born))
        .collect();
    let pids: Vec<Pid> = procs.iter().map(|p| p.0).collect();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing(),
    );
    for (pid, born) in procs {
        if let Some(p) = system.process(pid).filter(|p| p.start_time() == born) {
            p.kill();
        }
    }
}

/// The model a Claude Code was started with, from its own arguments: `--model X` or
/// `--model=X`. Only a plain name (letters, digits, `.`, `_`, `-`, `[`, `]`) counts. On
/// Windows a process's arguments can come as its whole command line in one piece: then it
/// is split at spaces (never otherwise, so a prompt that names `--model` is not read).
pub fn model_in(args: &[String]) -> Option<String> {
    let split: Vec<String>;
    let args = match args {
        [line] if line.contains(' ') => {
            split = line.split_whitespace().map(str::to_string).collect();
            &split[..]
        }
        _ => args,
    };
    let given = args
        .iter()
        .enumerate()
        .find_map(|(i, a)| match a.strip_prefix("--model") {
            Some("") => args.get(i + 1).cloned(),
            Some(rest) => rest.strip_prefix('=').map(str::to_string),
            None => None,
        })?;
    let plain = !given.is_empty()
        && given.len() <= 64
        && given
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-[]".contains(c));
    plain.then_some(given)
}

/// The arguments a running process was started with (empty when they cannot be read).
pub fn args_of(pid: u32) -> Vec<String> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    let pid = Pid::from_u32(pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    system
        .process(pid)
        .map(|p| {
            p.cmd()
                .iter()
                .map(|a| a.to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The conversation of a Claude Code running as `top` or below it, from the file Claude
/// Code keeps for each running session, `sessions/PID.json` in its folder. Only that
/// file of a process below `top` is read, and only when it names the same process: no
/// guess from folders or times. None when there is no such Claude Code.
pub fn conversation_below(top: u32, procs: &[(u32, u32)], sessions: &Path) -> Option<String> {
    claude_below(top, procs, sessions).map(|(_, id)| id)
}

/// The same, with the Claude Code process itself: (its pid, its conversation).
pub fn claude_below(top: u32, procs: &[(u32, u32)], sessions: &Path) -> Option<(u32, String)> {
    let mut level = vec![top];
    // A few levels down: a shell, a shim, then Claude Code.
    for _ in 0..6 {
        for pid in &level {
            let text = std::fs::read_to_string(sessions.join(format!("{pid}.json")));
            let Ok(Value::Object(file)) = serde_json::from_str::<Value>(&text.unwrap_or_default())
            else {
                continue;
            };
            if file.get("pid").and_then(Value::as_u64) == Some(u64::from(*pid)) {
                if let Some(id) = file.get("sessionId").and_then(Value::as_str) {
                    return Some((*pid, id.to_string()));
                }
            }
        }
        level = procs
            .iter()
            .filter(|(_, parent)| level.contains(parent))
            .map(|(pid, _)| *pid)
            .filter(|pid| *pid != top)
            .collect();
        if level.is_empty() {
            break;
        }
    }
    None
}

/// A running process: its pid, its program's name and its arguments.
pub struct Proc {
    pub pid: u32,
    pub name: String,
    pub args: Vec<String>,
}

/// Every running process with its name and arguments (empty when they cannot be read).
pub fn processes_with_args() -> Vec<Proc> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    system
        .processes()
        .iter()
        .map(|(pid, p)| Proc {
            pid: pid.as_u32(),
            name: p.name().to_string_lossy().to_string(),
            args: p
                .cmd()
                .iter()
                .map(|a| a.to_string_lossy().to_string())
                .collect(),
        })
        .collect()
}

/// The name Claude Code gives a folder under `projects`: every character that is not a
/// letter or a digit becomes `-`.
pub fn project_name(dir: &str) -> String {
    dir.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// When Claude Code last wrote a conversation, for each folder under `projects`: (its
/// name there, the newest transcript's time in seconds since 1970). Nothing when there
/// is no such folder.
pub fn conversations(projects: &Path) -> Vec<(String, u64)> {
    let Ok(dirs) = std::fs::read_dir(projects) else {
        return Vec::new();
    };
    let secs = |m: std::fs::Metadata| {
        m.modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs())
    };
    let mut found = Vec::new();
    for dir in dirs.flatten() {
        let Ok(files) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        let newest = files
            .flatten()
            .filter(|f| f.path().extension().is_some_and(|x| x == "jsonl"))
            .filter_map(|f| secs(f.metadata().ok()?))
            .max();
        if let Some(newest) = newest {
            found.push((dir.file_name().to_string_lossy().to_string(), newest));
        }
    }
    found
}

/// The newest conversation of Claude Code in `dir` or a folder inside it. A folder whose
/// name only begins the same (`fix` and `fix2`) counts too: that makes a worktree look
/// busier, never idler.
pub fn last_conversation(dir: &str, all: &[(String, u64)]) -> Option<u64> {
    let name = project_name(dir.trim_end_matches(['/', '\\']));
    all.iter()
        .filter(|(n, _)| {
            n.strip_prefix(&name)
                .is_some_and(|r| r.is_empty() || r.starts_with('-'))
        })
        .map(|(_, t)| *t)
        .max()
}
/// Every `sessions/PID.json` Claude Code keeps: (the pid it names, its conversation).
pub fn session_files(sessions: &Path) -> Vec<(u32, String)> {
    let Ok(dir) = std::fs::read_dir(sessions) else {
        return Vec::new();
    };
    dir.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let file = serde_json::from_str::<Value>(&text).ok()?;
            let pid = u32::try_from(file.get("pid")?.as_u64()?).ok()?;
            Some((pid, file.get("sessionId")?.as_str()?.to_string()))
        })
        .collect()
}

/// Where each Claude Code session runs, from the files it keeps in `sessions`: (pid,
/// folder), the folder None when a file names none. No folder of sessions: none. A file
/// that is there and cannot be read or understood is an error: whoever asks for a
/// removal counts it against (#171 M5).
pub fn claude_folders(sessions: &Path) -> Result<Vec<(u32, Option<PathBuf>)>, String> {
    let dir = match std::fs::read_dir(sessions) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{} cannot be read: {e}", sessions.display())),
    };
    let mut found = Vec::new();
    for entry in dir {
        let entry = entry.map_err(|e| format!("{} cannot be read: {e}", sessions.display()))?;
        let path = entry.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let name = path.display();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            // Its session ended while this looked.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{name} cannot be read: {e}")),
        };
        let file: Value =
            serde_json::from_str(&text).map_err(|_| format!("{name} is not understood"))?;
        let pid = file
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .ok_or_else(|| format!("{name} names no pid"))?;
        let cwd = file.get("cwd").and_then(Value::as_str).map(PathBuf::from);
        found.push((pid, cwd));
    }
    Ok(found)
}

/// The pids of the processes that are Claude Code now, by the test `holder_of` uses: a
/// session file whose pid now belongs to another program says nothing (#171 N5). An
/// error when the processes cannot be read.
pub fn claude_pids() -> Result<Running, String> {
    let all = processes_with_args();
    if all.is_empty() {
        return Err("the running processes cannot be read".into());
    }
    let mut running = Running::default();
    for p in &all {
        match (is_claude(p), p.args.is_empty()) {
            (true, _) => running.claude.insert(p.pid),
            // Its arguments cannot be read: it may be Claude Code (#171 P2).
            (false, true) => running.unsure.insert(p.pid),
            (false, false) => false,
        };
    }
    Ok(running)
}

/// The processes that run now, as `claude_pids` tells them.
#[derive(Clone, Debug, Default)]
pub struct Running {
    /// Claude Code, by name or arguments.
    pub claude: std::collections::HashSet<u32>,
    /// Not Claude Code by name, and its arguments cannot be read: whether it is cannot
    /// be told.
    pub unsure: std::collections::HashSet<u32>,
}

/// Whether a process is Claude Code, by its name or its arguments.
pub fn is_claude(p: &Proc) -> bool {
    p.name.to_lowercase().contains("claude")
        || p.args.iter().any(|a| a.to_lowercase().contains("claude"))
}

/// The Claude Code process that already runs conversation `id`, if any: one whose
/// `sessions/PID.json` names it and that still runs as Claude Code, or one started
/// with `--resume ID` or `--session-id ID`. Session ids are long and random, so a match
/// is that conversation; a stale file of a pid now used by another program is not.
pub fn holder_of(id: &str, files: &[(u32, String)], procs: &[Proc]) -> Option<u32> {
    if id.is_empty() {
        return None;
    }
    let claude = is_claude;
    let by_file = files
        .iter()
        .filter(|(_, sid)| sid == id)
        .find_map(|(pid, _)| procs.iter().find(|p| p.pid == *pid && claude(p)));
    let by_args = || {
        procs.iter().find(|p| {
            // On Windows the arguments can come as the whole line in one piece.
            let split: Vec<&str> = p.args.iter().flat_map(|a| a.split_whitespace()).collect();
            split
                .windows(2)
                .any(|w| matches!(w[0], "--resume" | "-r" | "--session-id") && w[1] == id)
                || split.iter().any(|a| {
                    a.strip_prefix("--resume=")
                        .or_else(|| a.strip_prefix("--session-id="))
                        == Some(id)
                })
        })
    };
    by_file.or_else(by_args).map(|p| p.pid)
}

/// The same, looked up on this machine now.
pub fn conversation_holder(id: &str) -> Option<u32> {
    let files = claude_dir()
        .map(|d| session_files(&d.join("sessions")))
        .unwrap_or_default();
    holder_of(id, &files, &processes_with_args())
}

#[cfg(test)]
mod tests {
    use super::{holder_of, Proc};

    fn proc(pid: u32, name: &str, args: &[&str]) -> Proc {
        Proc {
            pid,
            name: name.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn a_conversation_that_runs_elsewhere_is_found_and_only_that() {
        let id = "5f0c2a9e-41aa-4c1e-9d3b-7e2b8a6c0f11";
        let daemon = proc(
            700,
            "claude",
            &["claude", "--bg-pty-host", "--settings", "/tmp/gone.json"],
        );
        let resumed = proc(800, "node", &["node", "/opt/claude/cli.js", "--resume", id]);
        let other = proc(900, "bash", &["bash"]);
        // Its sessions file names it, and that pid is still Claude Code.
        let files = vec![(700, id.to_string()), (900, "other".to_string())];
        assert_eq!(holder_of(id, &files, &[daemon, other]), Some(700));
        // Started with --resume, as one line on Windows too.
        assert_eq!(holder_of(id, &[], &[resumed]), Some(800));
        let line = proc(
            801,
            "claude.exe",
            &[&format!("claude.exe --session-id {id}")],
        );
        assert_eq!(holder_of(id, &[], &[line]), Some(801));
        // A stale file whose pid now belongs to another program says nothing.
        let reused = proc(700, "bash", &["bash"]);
        assert_eq!(holder_of(id, &[(700, id.to_string())], &[reused]), None);
        // Another conversation, or none.
        let elsewhere = proc(802, "claude", &["claude", "--resume", "other-id"]);
        assert_eq!(holder_of(id, &[], &[elsewhere]), None);
        assert_eq!(holder_of("", &[(700, String::new())], &[]), None);
    }

    #[test]
    fn a_push_or_a_gh_pr_command_is_said_but_never_shown() {
        for command in [
            "git push -u origin feat/x",
            "cd sub && git -C .. push",
            "gh pr create --fill --body \"secret plans\"",
            "npm test; gh pr merge 3",
        ] {
            assert!(touches_pr(command), "{command}");
            let event = json!({"hook_event_name": "PostToolUse", "tool_name": "Bash",
                               "tool_input": {"command": command}, "cwd": "/r"});
            let line = keep(&event.to_string()).unwrap();
            assert!(line.contains(r#""pr_touched":true"#), "{line}");
            assert!(!line.contains("secret") && !line.contains("push"), "{line}");
        }
        for command in ["git status", "echo git push", "gh issue list", "git pushy"] {
            assert!(!touches_pr(command), "{command}");
        }
        // Only a command that ran, not one about to run.
        let before = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash",
                            "tool_input": {"command": "git push"}});
        assert!(!keep(&before.to_string()).unwrap().contains("pr_touched"));
    }

    #[test]
    fn only_the_conversation_resumed_after_a_restart_is_told() {
        let event = |name: &str, source: &str, id: &str| {
            json!({"hook_event_name": name, "source": source, "session_id": id}).to_string()
        };
        let said = restart_notice(&event("SessionStart", "resume", "a"), "a").unwrap();
        let said: Value = serde_json::from_str(&said).unwrap();
        let output = &said["hookSpecificOutput"];
        assert_eq!(output["hookEventName"], "SessionStart");
        let text = output["additionalContext"].as_str().unwrap();
        assert!(
            text.contains("restarted") && text.contains("by name"),
            "{text}"
        );
        for other in [
            event("SessionStart", "resume", "b"),
            event("SessionStart", "clear", "a"),
            event("SessionStart", "compact", "a"),
            event("Stop", "resume", "a"),
            "not json".to_string(),
        ] {
            assert_eq!(restart_notice(&other, "a"), None, "{other}");
        }
    }

    #[test]
    fn background_work_is_counted_and_never_described() {
        let stop = |tasks: Value, crons: Value| {
            json!({"hook_event_name": "Stop", "background_tasks": tasks,
                   "session_crons": crons})
            .to_string()
        };
        let line = keep(&stop(
            json!([{"type": "shell", "command": "secret"}, {"type": "subagent"}]),
            json!([{"prompt": "secret"}]),
        ))
        .unwrap();
        let kept: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(kept["background"], 3);
        assert!(!line.contains("secret"), "{line}");
        assert!(!keep(&stop(json!([]), json!([])))
            .unwrap()
            .contains("background"));
    }

    #[test]
    fn every_event_is_kept_with_or_without_a_tool() {
        for event in [
            json!({"hook_event_name": "Stop", "session_id": "x", "cwd": "/tmp"}),
            json!({"hook_event_name": "SessionStart", "session_id": "x"}),
            json!({"hook_event_name": "Notification"}),
            json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "tool_input": "odd"}),
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash",
                   "tool_input": {"command": "git worktree add ../x"}, "cwd": "/r/a"}),
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"}),
        ] {
            let line = keep(&event.to_string()).expect("a line for every event");
            let kept: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(kept["hook_event_name"], event["hook_event_name"], "{line}");
            assert!(
                !line.contains("git worktree"),
                "the command never leaves: {line}"
            );
        }
        assert_eq!(keep("[1]"), None);
    }

    #[test]
    fn the_model_is_read_from_the_agents_own_arguments() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let model = |a: &[&str]| model_in(&args(a));
        assert_eq!(
            model(&["claude", "--model", "opus"]).as_deref(),
            Some("opus")
        );
        assert_eq!(
            model(&["node", "cli.js", "--model=claude-fable-5-2"]).as_deref(),
            Some("claude-fable-5-2")
        );
        assert_eq!(
            model(&["claude", "--model", "sonnet[1m]"]).as_deref(),
            Some("sonnet[1m]")
        );
        assert_eq!(model(&["claude", "--resume", "x"]), None);
        assert_eq!(model(&["claude", "--model"]), None);
        assert_eq!(model(&["claude", "--model", "a b"]), None);
        assert_eq!(model(&["claude", "--models", "x"]), None);
        // A whole command line in one piece, as Windows can give it.
        assert_eq!(
            model(&["claude.exe --model haiku"]).as_deref(),
            Some("haiku")
        );
        // A prompt that names it is not the model.
        assert_eq!(model(&["claude", "try --model opus"]), None);
        // This test's own process runs without one.
        let mine = args_of(std::process::id());
        assert!(!mine.is_empty(), "a process's own arguments can be read");
        assert_eq!(model_in(&mine), None);
    }

    #[test]
    fn the_conversation_below_a_terminal_is_read_only_from_its_own_process() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("claude-sessions");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = |pid: u32, id: &str| {
            let text = json!({"pid": pid, "sessionId": id, "cwd": "/x"}).to_string();
            std::fs::write(dir.join(format!("{pid}.json")), text).unwrap();
        };
        // shell 100 -> shim 101 -> claude 102; another terminal 200 -> claude 201.
        let procs = [(101, 100), (102, 101), (201, 200), (100, 1), (200, 1)];
        file(102, "mine");
        file(201, "theirs");
        assert_eq!(
            conversation_below(100, &procs, &dir).as_deref(),
            Some("mine")
        );
        assert_eq!(
            conversation_below(200, &procs, &dir).as_deref(),
            Some("theirs")
        );
        // Quit: its file is gone, the shell is a shell again.
        std::fs::remove_file(dir.join("102.json")).unwrap();
        assert_eq!(conversation_below(100, &procs, &dir), None);
        // A file that names another process (a reused number) is not taken.
        std::fs::write(
            dir.join("102.json"),
            json!({"pid": 999, "sessionId": "stale"}).to_string(),
        )
        .unwrap();
        assert_eq!(conversation_below(100, &procs, &dir), None);
        // Nothing below, nothing found; no folder, nothing found.
        assert_eq!(conversation_below(300, &procs, &dir), None);
        assert_eq!(conversation_below(100, &procs, &dir.join("none")), None);
    }

    use super::*;

    #[test]
    fn a_process_is_ended_only_when_it_is_the_one_that_was_seen() {
        // A number given with another start time belongs to another process now: it lives
        // on. Given with its own, it ends (#177 C2).
        #[cfg(windows)]
        let mut slow = std::process::Command::new("ping");
        #[cfg(windows)]
        slow.args(["-n", "30", "127.0.0.1"]);
        #[cfg(not(windows))]
        let mut slow = std::process::Command::new("sleep");
        #[cfg(not(windows))]
        slow.arg("30");
        let mut child = slow.stdout(std::process::Stdio::null()).spawn().unwrap();
        let pid = child.id();
        let born = processes_born()
            .into_iter()
            .find(|p| p.0 == pid)
            .map(|p| p.2)
            .expect("the process in the snapshot");
        kill_processes([(pid, born + 5)]);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(
            child.try_wait().unwrap().is_none(),
            "ended with a wrong time"
        );
        kill_processes([(pid, born)]);
        let start = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "still running with its own start time"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn temp_file(name: &str, content: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join(crate::test_dir()).join(name);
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
    fn of_a_command_only_the_worktrees_it_added_are_kept() {
        let line = keep(
            r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","cwd":"/src/shop",
                "tool_input":{"command":"git worktree add ../x -b y && echo secret"}}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        let added = PathBuf::from("/src/shop").join("../x");
        assert_eq!(v["worktrees_added"], json!([added.to_string_lossy()]));
        assert!(
            !line.contains("secret") && !line.contains("tool_input"),
            "{line}"
        );
        // Before it ran, or failed: nothing.
        let before = keep(
            r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","cwd":"/s",
                "tool_input":{"command":"git worktree add ../x"}}"#,
        )
        .unwrap();
        assert!(!before.contains("worktrees_added"), "{before}");
    }

    #[test]
    fn worktree_folders_are_read_only_where_the_command_says_them() {
        let cwd = Path::new("/src/shop");
        let added = |command: &str| worktrees_added(command, cwd);
        assert_eq!(added("git worktree add ../x -b y"), [cwd.join("../x")]);
        assert_eq!(
            added("git worktree add -b feat/a --detach /abs/wt main"),
            [PathBuf::from("/abs/wt")]
        );
        assert_eq!(
            added("cd ../other && git -C sub worktree add 'with space'"),
            [cwd.join("../other").join("sub").join("with space")]
        );
        assert_eq!(added("git worktree add -- -odd"), [cwd.join("-odd")]);
        // Not read: a variable, home, a cd that cannot be followed, other git commands.
        assert!(added("git worktree add $DIR").is_empty());
        assert!(added("git worktree add ~/wt").is_empty());
        assert!(added("cd $X; git worktree add rel").is_empty());
        assert!(added("git worktree list && git status").is_empty());
        assert!(added("echo git worktree add x").is_empty());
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
