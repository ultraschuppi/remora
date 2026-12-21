//! What remora reads about the work around a terminal: the git worktrees of a repository,
//! their branches, and the pull request of a branch. Worktrees and branches come from git's
//! own files, so no git program is needed; pull requests come from the `gh` command, when
//! it is installed and signed in.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::board::{Badge, Tone};

/// The worktree a folder belongs to: the nearest folder upwards that holds `.git`.
pub fn worktree_of(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Git's folder for one worktree: `.git` itself, or what a worktree's `.git` file points at.
fn git_dir(worktree: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let target = Path::new(text.trim().strip_prefix("gitdir:")?.trim());
    Some(worktree.join(target))
}

/// The git branch checked out in `dir` or the repository around it. None outside a
/// repository and on a detached HEAD.
pub fn branch_of(dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir(&worktree_of(dir)?)?.join("HEAD")).ok()?;
    Some(head.trim().strip_prefix("ref: refs/heads/")?.to_string())
}

/// All worktrees of the repository that `worktree` belongs to, the main one first.
pub fn worktrees(worktree: &Path) -> Vec<PathBuf> {
    let Some(own) = git_dir(worktree) else {
        return Vec::new();
    };
    // A linked worktree's folder is <repository>/.git/worktrees/<name>.
    let common = match own.parent() {
        Some(p) if p.file_name().is_some_and(|n| n == "worktrees") => {
            p.parent().map(Path::to_path_buf).unwrap_or(own.clone())
        }
        _ => own.clone(),
    };
    let mut all = Vec::new();
    if let Some(main) = common.parent().filter(|_| common.ends_with(".git")) {
        all.push(main.to_path_buf());
    }
    let mut linked: Vec<PathBuf> = std::fs::read_dir(common.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("gitdir")).ok())
        .filter_map(|text| Path::new(text.trim()).parent().map(Path::to_path_buf))
        .filter(|dir| dir.is_dir())
        .collect();
    linked.sort();
    all.extend(linked);
    all
}

/// Whether two paths name the same folder, however they are spelled.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The pull request of a branch, as far as the tiles show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pr {
    pub number: u64,
    /// open, draft, merged or closed
    pub state: String,
    /// passing, failing, pending or none
    pub checks: String,
    /// approved, changes or none
    pub review: String,
    /// GitHub says it cannot be merged as it is: the base moved and the same lines changed.
    pub conflict: bool,
}

impl Pr {
    /// From remora's own short form, as scenarios write it:
    /// `{"number":12,"state":"open","checks":"passing","review":"approved"}`.
    pub fn from_short(v: &Value) -> Option<Pr> {
        let text = |key: &str, or: &str| v[key].as_str().unwrap_or(or).to_string();
        Some(Pr {
            number: v["number"].as_u64()?,
            state: text("state", "open"),
            checks: text("checks", "none"),
            review: text("review", "none"),
            conflict: v["conflict"].as_bool().unwrap_or(false),
        })
    }

    /// From `gh pr view --json number,state,isDraft,reviewDecision,statusCheckRollup,mergeable`.
    pub fn from_gh(v: &Value) -> Option<Pr> {
        let state = match v["state"].as_str()? {
            "MERGED" => "merged",
            "CLOSED" => "closed",
            _ if v["isDraft"].as_bool() == Some(true) => "draft",
            _ => "open",
        };
        // A check run has a status and a conclusion, a commit status has a state.
        let mut failing = false;
        let mut pending = false;
        let checks = v["statusCheckRollup"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for check in &checks {
            let word = |key: &str| check[key].as_str().unwrap_or("");
            let result = match (word("status"), word("conclusion"), word("state")) {
                (_, "", "") if word("status") != "COMPLETED" => "PENDING",
                (_, conclusion, "") => conclusion,
                (_, _, state) => state,
            };
            match result {
                "SUCCESS" | "NEUTRAL" | "SKIPPED" => {}
                "PENDING" | "EXPECTED" | "" => pending = true,
                _ => failing = true,
            }
        }
        let checks = match (checks.is_empty(), failing, pending) {
            (true, _, _) => "none",
            (_, true, _) => "failing",
            (_, _, true) => "pending",
            _ => "passing",
        };
        let review = match v["reviewDecision"].as_str() {
            Some("APPROVED") => "approved",
            Some("CHANGES_REQUESTED") => "changes",
            _ => "none",
        };
        Some(Pr {
            number: v["number"].as_u64()?,
            state: state.into(),
            checks: checks.into(),
            review: review.into(),
            // UNKNOWN while GitHub still works it out: no word rather than a guess.
            conflict: v["mergeable"].as_str() == Some("CONFLICTING"),
        })
    }

    pub fn badge(&self) -> Badge {
        let mut text = format!("#{}", self.number);
        let mut tone = Tone::Dim;
        if self.state != "open" {
            text.push_str(&format!(" {}", self.state));
        }
        if matches!(self.state.as_str(), "open" | "draft") {
            let (words, check_tone) = match self.checks.as_str() {
                "passing" => (" checks pass", Tone::Good),
                "failing" => (" checks fail", Tone::Bad),
                "pending" => (" checks run", Tone::Wait),
                _ => ("", Tone::Dim),
            };
            text.push_str(words);
            tone = check_tone;
            match self.review.as_str() {
                "approved" => text.push_str(" \u{b7} approved"),
                "changes" => {
                    text.push_str(" \u{b7} changes asked");
                    tone = Tone::Bad;
                }
                _ => {}
            }
            if self.conflict {
                text.push_str(" \u{b7} conflict");
                tone = Tone::Bad;
            }
        }
        Badge { text, tone }
    }
}

impl Pr {
    /// The badge where room is short: the number and its most pressing word only.
    pub fn short_badge(&self) -> Badge {
        let full = self.badge();
        let open = matches!(self.state.as_str(), "open" | "draft");
        let word = match () {
            _ if !open => Some(self.state.as_str()),
            _ if self.conflict => Some("conflict"),
            _ if self.review == "changes" => Some("changes asked"),
            _ if self.checks == "failing" => Some("checks fail"),
            _ if self.checks == "pending" => Some("checks run"),
            _ if self.state == "draft" => Some("draft"),
            _ if self.review == "approved" => Some("approved"),
            _ if self.checks == "passing" => Some("checks pass"),
            _ => None,
        };
        Badge {
            text: match word {
                Some(word) => format!("#{} {word}", self.number),
                None => format!("#{}", self.number),
            },
            tone: full.tone,
        }
    }
}

/// Asks `gh` for the pull request of the branch checked out in `dir`. `None` when gh cannot
/// say (not installed, not signed in, no network); `Some(None)` when there is no pull request.
pub fn fetch_pr(dir: &Path) -> Option<Option<Pr>> {
    let mut gh = std::process::Command::new("gh");
    gh.args(["pr", "view", "--json"])
        .arg("number,state,isDraft,reviewDecision,statusCheckRollup,mergeable")
        .current_dir(dir)
        // Never wait for someone to answer a prompt.
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        // No console window flashing up beside remora's own.
        use std::os::windows::process::CommandExt;
        gh.creation_flags(0x0800_0000);
    }
    let out = gh.output().ok()?;
    if out.status.success() {
        let value: Value = serde_json::from_slice(&out.stdout).ok()?;
        return Some(Pr::from_gh(&value));
    }
    let said = String::from_utf8_lossy(&out.stderr).to_lowercase();
    said.contains("no pull requests found").then_some(None)
}

/// Makes a worktree at `dir` with a new branch, off what `base` has checked out. The one
/// place where remora runs git itself: it asks git rather than writing git's files.
pub fn add_worktree(base: &Path, branch: &str, dir: &Path) -> Result<(), String> {
    let mut git = std::process::Command::new("git");
    git.arg("-C")
        .arg(base)
        .args(["worktree", "add", "-b", branch])
        .arg(dir)
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        git.creation_flags(0x0800_0000);
    }
    let out = git
        .output()
        .map_err(|e| format!("git could not be started: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let last = said.lines().last().unwrap_or("git worktree add failed");
    Err(last.trim_start_matches("fatal: ").to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// A repository with one linked worktree, as git lays it out.
    pub(crate) fn repo(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join("remora-test").join(name);
        let _ = std::fs::remove_dir_all(&root);
        let main = root.join("shop");
        let linked = root.join("shop-fix");
        std::fs::create_dir_all(main.join(".git/worktrees/fix")).unwrap();
        std::fs::create_dir_all(main.join("src/api")).unwrap();
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let wt = main.join(".git/worktrees/fix");
        std::fs::write(wt.join("HEAD"), "ref: refs/heads/feat/fix-auth\n").unwrap();
        let back = format!("{}\n", linked.join(".git").display());
        std::fs::write(wt.join("gitdir"), back).unwrap();
        std::fs::write(linked.join(".git"), format!("gitdir: {}\n", wt.display())).unwrap();
        (main, linked)
    }

    #[test]
    fn the_branch_is_read_from_a_repository_a_subfolder_and_a_worktree() {
        let (main, linked) = repo("branch");
        assert_eq!(branch_of(&main).as_deref(), Some("main"));
        assert_eq!(branch_of(&main.join("src/api")).as_deref(), Some("main"));
        assert_eq!(branch_of(&linked).as_deref(), Some("feat/fix-auth"));
        // A detached HEAD names no branch.
        std::fs::write(main.join(".git/HEAD"), "4f2a9c0d\n").unwrap();
        assert_eq!(branch_of(&main), None);
    }

    #[test]
    fn all_worktrees_are_found_from_any_of_them() {
        let (main, linked) = repo("worktrees");
        let expected = vec![main.clone(), linked.clone()];
        assert_eq!(worktrees(&main), expected);
        assert_eq!(worktrees(&linked), expected);
        assert_eq!(worktree_of(&main.join("src/api")), Some(main.clone()));
        // A worktree whose folder was deleted is not listed.
        std::fs::remove_dir_all(&linked).unwrap();
        assert_eq!(worktrees(&main), vec![main]);
        assert!(worktrees(Path::new("/no/such/folder")).is_empty());
    }

    fn all_green_again() -> Value {
        json!({"statusCheckRollup": [{"status": "COMPLETED", "conclusion": "SUCCESS"}],
               "reviewDecision": "APPROVED"})
    }

    #[test]
    fn a_pull_request_from_gh_becomes_a_few_honest_words() {
        let run =
            |status: &str, conclusion: &str| json!({"status": status, "conclusion": conclusion});
        let pr = |extra: Value| {
            let mut v = json!({"number": 12, "state": "OPEN", "isDraft": false});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            Pr::from_gh(&v).unwrap().badge()
        };
        let all_green = json!({"statusCheckRollup": [run("COMPLETED", "SUCCESS"), {"state": "SUCCESS"}],
                               "reviewDecision": "APPROVED"});
        assert_eq!(pr(all_green).text, "#12 checks pass \u{b7} approved");
        let one_red = json!({"statusCheckRollup": [run("COMPLETED", "SUCCESS"), run("COMPLETED", "FAILURE")]});
        assert_eq!(
            pr(one_red.clone()),
            Badge {
                text: "#12 checks fail".into(),
                tone: Tone::Bad
            }
        );
        let running =
            json!({"statusCheckRollup": [run("IN_PROGRESS", ""), run("COMPLETED", "SUCCESS")]});
        assert_eq!(
            pr(running),
            Badge {
                text: "#12 checks run".into(),
                tone: Tone::Wait
            }
        );
        // Nothing ran: say nothing about checks rather than "pass".
        assert_eq!(
            pr(json!({})),
            Badge {
                text: "#12".into(),
                tone: Tone::Dim
            }
        );
        let changes = json!({"statusCheckRollup": [run("COMPLETED", "SUCCESS")],
                             "reviewDecision": "CHANGES_REQUESTED"});
        assert_eq!(pr(changes).tone, Tone::Bad);
        // GitHub cannot merge it as it is; UNKNOWN (still working it out) says nothing.
        let conflict = json!({"statusCheckRollup": [run("COMPLETED", "SUCCESS")],
                              "mergeable": "CONFLICTING"});
        assert_eq!(
            pr(conflict),
            Badge {
                text: "#12 checks pass \u{b7} conflict".into(),
                tone: Tone::Bad
            }
        );
        assert_eq!(pr(json!({"mergeable": "UNKNOWN"})).text, "#12");
        let merged_conflict = json!({"number": 7, "state": "MERGED", "mergeable": "CONFLICTING"});
        assert_eq!(
            Pr::from_gh(&merged_conflict).unwrap().badge().text,
            "#7 merged"
        );
        // Where room is short: the number and the most pressing word, in the same tone.
        let short = |extra: Value| {
            let mut v = json!({"number": 12, "state": "OPEN", "isDraft": false});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            Pr::from_gh(&v).unwrap().short_badge()
        };
        let worst = json!({"statusCheckRollup": [run("COMPLETED", "FAILURE")],
                           "reviewDecision": "APPROVED", "mergeable": "CONFLICTING"});
        assert_eq!(short(worst).text, "#12 conflict");
        assert_eq!(short(all_green_again()).text, "#12 approved");
        assert_eq!(short(one_red).tone, Tone::Bad);
        // Once merged, the checks no longer matter.
        let merged = json!({"number": 7, "state": "MERGED", "statusCheckRollup": [run("COMPLETED", "FAILURE")]});
        assert_eq!(
            Pr::from_gh(&merged).unwrap().badge(),
            Badge {
                text: "#7 merged".into(),
                tone: Tone::Dim
            }
        );
        assert_eq!(pr(json!({"isDraft": true})).text, "#12 draft");
    }
}
