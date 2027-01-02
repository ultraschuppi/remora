//! What remora reads about the work around a terminal: the git worktrees of a repository,
//! their branches, and the pull request of a branch. Worktrees and branches come from git's
//! own files, so no git program is needed; pull requests come from the `gh` command, when
//! it is installed and signed in.

use std::collections::HashMap;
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

/// Git's folder for the whole repository, from the one for a worktree: a linked worktree's
/// is <repository>/.git/worktrees/<name>.
fn common_dir(own: PathBuf) -> PathBuf {
    match own.parent() {
        Some(p) if p.file_name().is_some_and(|n| n == "worktrees") => {
            p.parent().map(Path::to_path_buf).unwrap_or(own)
        }
        _ => own,
    }
}

/// The repository's name, the same from each of its worktrees: the folder of its main
/// worktree, or of the repository itself when it is bare (`shop.git`, `shop/.bare`).
pub fn repository_name(worktree: &Path) -> Option<String> {
    let common = common_dir(git_dir(worktree)?);
    // Git can write a worktree's path to its repository as a relative one
    // (`worktree.useRelativePaths`). A path that ends in `..` has no name of its own.
    let name = |dir: &Path| match dir.file_name() {
        Some(name) => Some(name.to_string_lossy().into_owned()),
        None => Some(
            dir.canonicalize()
                .ok()?
                .file_name()?
                .to_string_lossy()
                .into_owned(),
        ),
    };
    let own = name(&common)?;
    if own.starts_with('.') {
        return name(common.parent()?);
    }
    Some(own.strip_suffix(".git").unwrap_or(&own).to_string())
}

/// All worktrees of the repository that `worktree` belongs to, the main one first.
pub fn worktrees(worktree: &Path) -> Vec<PathBuf> {
    let Some(own) = git_dir(worktree) else {
        return Vec::new();
    };
    let common = common_dir(own);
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
    /// None while GitHub has not said yet, and once it is merged.
    pub conflict: Option<bool>,
    /// The link of the line in its body that starts with `PrRules::thread_line`.
    pub thread: Option<String>,
    /// It has `PrRules::ready_label`: the team's review is done for its head.
    /// None when the rules name no such label.
    pub ready: Option<bool>,
    /// GitHub merges it by itself once it may.
    pub auto_merge: bool,
    /// Merged, and a comment starts with `PrRules::done_comment`. None: not asked for, or
    /// not merged.
    pub tested: Option<bool>,
    /// Merged, and how far its deploy stages got (`PrRules::deploys`). None: not asked
    /// for, or not merged.
    pub deployed: Option<crate::deploy::Deployed>,
    /// `owner/name`, from the pull request's link.
    pub repo: Option<String>,
    /// The pull request's own page.
    pub url: Option<String>,
    /// Once merged: the merge commit and when (RFC 3339), for team programs.
    pub merge_sha: Option<String>,
    pub merged_at: Option<String>,
    /// The branch it is to be merged into. Another pull request's branch: it stands on that one.
    pub base: Option<String>,
    /// How many checks there are of each outcome, behind the one word in `checks`.
    pub counts: CheckCounts,
    /// How many comments it has. None unless the repository's rules already read the
    /// comments (`PrRules::done_comment`): remora does not fetch them all for a number.
    pub comments: Option<u32>,
}

/// The checks of a pull request, counted by outcome.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CheckCounts {
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
}

impl CheckCounts {
    fn from_short(v: &Value) -> CheckCounts {
        let n = |key: &str| {
            v[key]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0)
        };
        CheckCounts {
            passed: n("passed"),
            failed: n("failed"),
            pending: n("pending"),
        }
    }

    fn to_json(self) -> Value {
        serde_json::json!({ "passed": self.passed, "failed": self.failed, "pending": self.pending })
    }
}

/// Whose turn it is in a pull request's review, as a team program reads the thread (#146).
/// remora itself never reads the chat (decision 58).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewState {
    /// The reviewer's turn.
    Waiting,
    /// Points are open: the agent's turn.
    Points,
    /// A question waits for a person.
    Asks,
    /// The reviewer is done; `reviewed` still comes from the label.
    Done,
    /// The thread could not be read, or the call failed.
    Unknown,
}

impl ReviewState {
    pub fn parse(text: Option<&str>) -> ReviewState {
        match text {
            Some("waiting") => ReviewState::Waiting,
            Some("points") => ReviewState::Points,
            Some("asks") => ReviewState::Asks,
            Some("done") => ReviewState::Done,
            _ => ReviewState::Unknown,
        }
    }

    /// The word a team program sent, for scripts that read `remora ctl list --json`.
    pub fn name(self) -> &'static str {
        match self {
            ReviewState::Waiting => "waiting",
            ReviewState::Points => "points",
            ReviewState::Asks => "asks",
            ReviewState::Done => "done",
            ReviewState::Unknown => "unknown",
        }
    }

    /// The word on the badge.
    pub fn word(self) -> Option<&'static str> {
        match self {
            ReviewState::Waiting => Some("in review"),
            ReviewState::Points => Some("review: points open"),
            ReviewState::Asks => Some("review asks you"),
            ReviewState::Done => None,
            ReviewState::Unknown => Some("review ?"),
        }
    }
}

/// A team program's review state, and whether it changed since the user last looked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TeamReview {
    pub state: ReviewState,
    pub news: bool,
}

/// What a repository says about its pull requests, in `.remora/pr.json` of the worktree:
/// `{"thread_line": "Review thread: ", "ready_label": "ready", "done_comment": "## Tested"}`.
/// Each key is optional. The words are the team's, so they live in its repository.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrRules {
    pub thread_line: Option<String>,
    pub ready_label: Option<String>,
    pub done_comment: Option<String>,
    /// The deploy stages, first to last.
    pub deploys: Vec<crate::deploy::Stage>,
}

impl PrRules {
    pub fn parse(v: &Value) -> PrRules {
        let text = |key: &str| {
            v[key]
                .as_str()
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        };
        PrRules {
            thread_line: text("thread_line"),
            ready_label: text("ready_label"),
            done_comment: text("done_comment"),
            deploys: crate::deploy::parse(&v["deploys"]),
        }
    }

    /// From the worktree `dir`; a missing or broken file gives none.
    pub fn read(dir: &Path) -> PrRules {
        std::fs::read_to_string(dir.join(".remora").join("pr.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .map(|v| PrRules::parse(&v))
            .unwrap_or_default()
    }

    /// The fields `gh pr view --json` must give for these rules.
    fn fields(&self) -> String {
        let mut fields = String::from(
            "number,state,isDraft,reviewDecision,statusCheckRollup,mergeable,autoMergeRequest",
        );
        if self.thread_line.is_some() {
            fields.push_str(",body");
        }
        if self.ready_label.is_some() {
            fields.push_str(",labels");
        }
        // Every comment on every lookup: so only when a repository asks for it.
        if self.done_comment.is_some() {
            fields.push_str(",comments");
        }
        // Small, and wanted by deploys, team programs and scripts alike.
        fields.push_str(",url,mergeCommit,mergedAt,baseRefName");
        fields
    }
}

/// A link that opens as it is: `https://`, a host, no space or control character.
fn plain_link(text: &str) -> Option<String> {
    let rest = text.strip_prefix("https://")?;
    let ok = !rest.is_empty()
        && !rest.starts_with('/')
        && !text.chars().any(|c| c.is_whitespace() || c.is_control());
    ok.then(|| text.to_string())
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
            conflict: v["conflict"].as_bool(),
            thread: v["thread"].as_str().and_then(plain_link),
            ready: v["ready"].as_bool(),
            auto_merge: v["auto_merge"].as_bool().unwrap_or(false),
            tested: v["tested"].as_bool(),
            deployed: crate::deploy::Deployed::from_short(&v["deployed"]),
            repo: v["repo"].as_str().map(str::to_string),
            url: v["url"].as_str().and_then(plain_link),
            merge_sha: v["merge_sha"].as_str().map(str::to_string),
            merged_at: v["merged_at"].as_str().map(str::to_string),
            base: v["base"].as_str().map(str::to_string),
            counts: CheckCounts::from_short(&v["counts"]),
            comments: v["comments"].as_u64().and_then(|n| u32::try_from(n).ok()),
        })
    }

    /// For scripts (`remora ctl list --json`): what remora knows of the pull request, as
    /// fields rather than the badge's words. Keys are only ever added. A key is left out
    /// when remora does not know its value, never filled with a guess.
    pub fn to_json(&self, review: Option<TeamReview>) -> Value {
        let mut v = serde_json::json!({
            "number": self.number, "state": self.state,
            "checks": self.checks, "counts": self.counts.to_json(),
            "review": self.review, "auto_merge": self.auto_merge,
        });
        for (key, value) in [
            ("repo", &self.repo),
            ("url", &self.url),
            ("base", &self.base),
            ("thread", &self.thread),
            ("merged_at", &self.merged_at),
        ] {
            if let Some(value) = value {
                v[key] = serde_json::json!(value);
            }
        }
        if let Some(comments) = self.comments {
            v["comments"] = serde_json::json!(comments);
        }
        for (key, value) in [
            ("conflict", self.conflict),
            ("ready", self.ready),
            ("tested", self.tested),
        ] {
            if let Some(value) = value {
                v[key] = serde_json::json!(value);
            }
        }
        // Whose turn it is, as a team program said it; only while the review is open.
        if let Some(review) = review.filter(|_| matches!(self.state.as_str(), "open" | "draft")) {
            v["turn"] = serde_json::json!(review.state.name());
        }
        v
    }

    /// From `gh pr view --json number,state,isDraft,reviewDecision,statusCheckRollup,mergeable`.
    pub fn from_gh(v: &Value) -> Option<Pr> {
        Pr::from_gh_by(v, &PrRules::default())
    }

    /// The same, with the repository's rules and the fields they asked for.
    pub fn from_gh_by(v: &Value, rules: &PrRules) -> Option<Pr> {
        let state = match v["state"].as_str()? {
            "MERGED" => "merged",
            "CLOSED" => "closed",
            _ if v["isDraft"].as_bool() == Some(true) => "draft",
            _ => "open",
        };
        // A check run has a status and a conclusion, a commit status has a state.
        let mut counts = CheckCounts::default();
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
                "SUCCESS" | "NEUTRAL" | "SKIPPED" => counts.passed += 1,
                "PENDING" | "EXPECTED" | "" => counts.pending += 1,
                _ => counts.failed += 1,
            }
        }
        let checks = match (checks.is_empty(), counts.failed > 0, counts.pending > 0) {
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
            conflict: match v["mergeable"].as_str() {
                Some("CONFLICTING") => Some(true),
                Some("MERGEABLE") => Some(false),
                _ => None,
            },
            thread: rules.thread_line.as_deref().and_then(|start| {
                let body = v["body"].as_str()?;
                body.lines()
                    .find_map(|l| l.trim_end().strip_prefix(start))
                    .and_then(|link| plain_link(link.trim()))
            }),
            ready: rules.ready_label.as_deref().map(|want| {
                v["labels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|l| l["name"].as_str() == Some(want))
            }),
            auto_merge: v["autoMergeRequest"].is_object(),
            tested: rules
                .done_comment
                .as_deref()
                .filter(|_| state == "merged")
                .map(|start| {
                    v["comments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|c| c["body"].as_str().is_some_and(|b| b.starts_with(start)))
                }),
            // Filled in by `fetch_pr`, which asks GitHub Actions.
            deployed: None,
            repo: v["url"].as_str().and_then(|u| {
                let mut parts = u.strip_prefix("https://")?.split('/').skip(1);
                Some(format!("{}/{}", parts.next()?, parts.next()?))
            }),
            url: v["url"].as_str().and_then(plain_link),
            merge_sha: v["mergeCommit"]["oid"].as_str().map(str::to_string),
            merged_at: v["mergedAt"]
                .as_str()
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            base: v["baseRefName"]
                .as_str()
                .filter(|b| !b.is_empty())
                .map(str::to_string),
            counts,
            // Only there when the rules asked for the comments; never asked for a number alone.
            comments: v["comments"]
                .as_array()
                .and_then(|c| u32::try_from(c.len()).ok()),
        })
    }

    pub fn badge(&self) -> Badge {
        self.badge_with(None)
    }

    /// The review word for this pull request: the team program's where it says one, else
    /// part 1's `in review` for a linked thread. Once the label says reviewed, only a
    /// question to a person still shows: the label is GitHub's, and the program agrees.
    fn review_word(&self, review: Option<TeamReview>) -> Option<&'static str> {
        if !matches!(self.state.as_str(), "open" | "draft") {
            return None;
        }
        match review.map(|r| r.state) {
            Some(ReviewState::Asks) => ReviewState::Asks.word(),
            _ if self.ready == Some(true) => None,
            Some(state) => state.word(),
            None => self.in_review().then_some("in review"),
        }
    }

    /// The badge with what a team program says of the review (#146). A new question takes
    /// the colour of news, never red: red is for an agent that waits (decision 15).
    pub fn badge_with(&self, review: Option<TeamReview>) -> Badge {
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
            if self.ready == Some(true) {
                text.push_str(" \u{b7} reviewed");
            }
            if let Some(word) = self.review_word(review) {
                text.push_str(&format!(" \u{b7} {word}"));
            }
            if self.auto_merge {
                text.push_str(" \u{b7} auto-merge");
            } else if self.needs_merge_click() {
                text.push_str(" \u{b7} merge: click");
                tone = Tone::Wait;
            }
            if self.conflict == Some(true) {
                text.push_str(" \u{b7} conflict");
                tone = Tone::Bad;
            }
        }
        if let Some(d) = self.deployed.as_ref().filter(|_| self.state == "merged") {
            if let Some(words) = d.words() {
                text.push_str(&format!(" \u{b7} {words}"));
            }
            // All the way: the work is out.
            if d.last {
                tone = Tone::Good;
            }
        }
        match self.tested {
            Some(true) => {
                text.push_str(" \u{b7} tested");
                tone = Tone::Good;
            }
            Some(false) => {
                text.push_str(" \u{b7} not tested");
                tone = Tone::Wait;
            }
            None => {}
        }
        if self.asks_anew(review) && tone != Tone::Bad {
            tone = Tone::News;
        }
        Badge { text, tone }
    }

    /// A team program says a question waits for a person, and the user has not looked yet.
    fn asks_anew(&self, review: Option<TeamReview>) -> bool {
        review.is_some_and(|r| r.news && r.state == ReviewState::Asks)
            && self.review_word(review).is_some()
    }

    /// A review thread is linked and the team's review is not done: a review was opened.
    /// It says nothing of how the review goes (#146).
    pub fn in_review(&self) -> bool {
        matches!(self.state.as_str(), "open" | "draft")
            && self.thread.is_some()
            && self.ready != Some(true)
    }

    /// Reviewed, green and mergeable, but nobody turned auto-merge on: one click is left.
    pub fn needs_merge_click(&self) -> bool {
        self.state == "open"
            && self.ready == Some(true)
            && self.checks == "passing"
            && self.conflict != Some(true)
            && !self.auto_merge
    }
}

impl Pr {
    /// The badge where room is short: the number and its most pressing word only.
    pub fn short_badge(&self) -> Badge {
        self.short_badge_with(None)
    }

    /// The same, with what a team program says of the review: a question to a person comes
    /// right after `conflict` and `changes asked`; the other review words come last, in the
    /// place of `in review`, before the `checks pass` that a quiet pull request falls back to.
    pub fn short_badge_with(&self, review: Option<TeamReview>) -> Badge {
        let full = self.badge_with(review);
        let word = self.review_word(review);
        let asks = word == ReviewState::Asks.word();
        let open = matches!(self.state.as_str(), "open" | "draft");
        let deployed = self
            .deployed
            .as_ref()
            .filter(|_| self.state == "merged")
            .and_then(|d| d.short());
        let word = match () {
            _ if self.tested == Some(false) => Some("not tested"),
            _ if deployed.is_some() => deployed.as_deref(),
            _ if self.tested == Some(true) => Some("tested"),
            _ if !open => Some(self.state.as_str()),
            _ if self.conflict == Some(true) => Some("conflict"),
            _ if self.review == "changes" => Some("changes asked"),
            _ if asks => word,
            _ if self.checks == "failing" => Some("checks fail"),
            _ if self.checks == "pending" => Some("checks run"),
            _ if self.state == "draft" => Some("draft"),
            _ if self.needs_merge_click() => Some("merge: click"),
            _ if self.auto_merge => Some("auto-merge"),
            _ if self.review == "approved" => Some("approved"),
            _ if self.ready == Some(true) => Some("reviewed"),
            _ if word.is_some() => word,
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
    let rules = PrRules::read(dir);
    let mut gh = gh_in(dir);
    gh.args(["pr", "view", "--json"]).arg(rules.fields());
    let (status, stdout, stderr) = run_within(gh, "gh pr view", Some(GH_LIMIT)).ok()?;
    if status.success() {
        let value: Value = serde_json::from_slice(&stdout).ok()?;
        let mut pr = Pr::from_gh_by(&value, &rules);
        if let Some(pr) = pr.as_mut().filter(|pr| pr.state == "merged") {
            pr.deployed = deployed_of(dir, &value, &rules);
        }
        return Some(pr);
    }
    let said = String::from_utf8_lossy(&stderr).to_lowercase();
    said.contains("no pull requests found").then_some(None)
}

/// gh, run in `dir` for the repository there: never one named from outside (`GH_REPO`),
/// never waiting for someone to answer a prompt, no console window beside remora's own.
fn gh_in(dir: &Path) -> std::process::Command {
    let mut gh = std::process::Command::new("gh");
    gh.current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env_remove("GH_REPO");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        gh.creation_flags(0x0800_0000);
    }
    gh
}

/// How far a merged pull request got on the repository's deploy stages, from
/// `gh pr view` fields `url` and `mergeCommit`.
fn deployed_of(dir: &Path, v: &Value, rules: &PrRules) -> Option<crate::deploy::Deployed> {
    use crate::deploy::{Api, Cache};
    use std::sync::{Mutex, OnceLock};
    if rules.deploys.is_empty() {
        return None;
    }
    // https://HOST/OWNER/NAME/pull/N
    let url = v["url"].as_str()?.strip_prefix("https://")?;
    let mut parts = url.split('/');
    let host = parts.next()?.to_string();
    let repo = format!("{}/{}", parts.next()?, parts.next()?);
    let merge = v["mergeCommit"]["oid"].as_str()?;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut api = |path: &str| {
        let mut gh = gh_in(dir);
        gh.args(["api", "--hostname", &host, path]);
        match run_within(gh, "gh api", Some(GH_LIMIT)) {
            Ok((status, out, _)) if status.success() => serde_json::from_slice(&out)
                .map(Api::Json)
                .unwrap_or(Api::Failed),
            Ok((_, _, said)) if String::from_utf8_lossy(&said).contains("HTTP 404") => {
                Api::NotFound
            }
            _ => Api::Failed,
        }
    };
    Some(crate::deploy::deployed(
        &rules.deploys,
        &repo,
        merge,
        &mut cache,
        now,
        &mut api,
    ))
}

/// Makes a worktree at `dir` with a new branch, off what `base` has checked out. The one
/// place where remora runs git itself: it asks git rather than writing git's files.
/// A new branch in a new worktree at `dir`, made in the repository of `base`: from what
/// `base` has checked out, or from `start` (a commit or a ref such as `origin/main`).
pub fn add_worktree(
    base: &Path,
    branch: &str,
    dir: &Path,
    start: Option<&str>,
) -> Result<(), String> {
    let mut git = std::process::Command::new("git");
    git.arg("-C")
        .arg(base)
        .args(["worktree", "add", "-b", branch])
        .arg(dir)
        .args(start)
        // A checkout that fetches (a large-file filter) never waits for a password.
        .env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        git.creation_flags(0x0800_0000);
    }
    let start = std::time::Instant::now();
    let ended = run_until(git, "git worktree add", Some(MAKE_LIMIT), Some(PIPE_GRACE));
    let (status, _, said) = ended.map_err(|e| match start.elapsed() >= MAKE_LIMIT {
        // Stopped: it may have left a part (#178 D1).
        true => format!(
            "git did not finish within {} s: the folder {} and the branch {branch} may be \
             there, and what git started may still be at work in it",
            MAKE_LIMIT.as_secs(),
            dir.display()
        ),
        false => e,
    })?;
    if status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&said);
    let last = said.lines().last().unwrap_or("git worktree add failed");
    Err(last.trim_start_matches("fatal: ").to_string())
}

/// How long making a worktree may take: checking out a large repository, and the hooks
/// it runs, can take minutes. Only a git that hangs reaches it.
const MAKE_LIMIT: std::time::Duration = std::time::Duration::from_secs(600);

/// How long the pipes of a `git worktree add` that ended are waited for: a hook that left
/// a watcher running holds them, while the worktree is done.
const PIPE_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// How long fetching origin's main branch may take.
const FETCH_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// What a worktree holds that is nowhere else, in words for its tile: `3 uncommitted`,
/// `2 unpushed`, or both. Unpushed commits count only while `merged` is false: a pull
/// request that was squash-merged leaves its commits on no remote. None when there is
/// nothing, and when git cannot say (an error, a folder gone): a failed check must not
/// keep a tile for ever.
pub fn unfinished(dir: &Path, merged: bool) -> Option<String> {
    let run = |args: &[&str]| -> Option<String> {
        let (out, _) = git_run(dir, args, Some(READ_LIMIT)).ok()?;
        Some(String::from_utf8_lossy(&out).to_string())
    };
    let changed = run(&["status", "--porcelain"])?.lines().count();
    // With nowhere to push to, nothing is unpushed.
    let remotes = run(&["remote"])?;
    let unpushed = match merged || remotes.trim().is_empty() {
        true => 0,
        false => run(&["rev-list", "--count", "HEAD", "--not", "--remotes"])?
            .trim()
            .parse::<usize>()
            .ok()?,
    };
    let mut words = Vec::new();
    if changed > 0 {
        words.push(format!("{changed} uncommitted"));
    }
    if unpushed > 0 {
        words.push(format!("{unpushed} unpushed"));
    }
    (!words.is_empty()).then(|| words.join(" \u{b7} "))
}

/// Origin's default branch, fetched now: `origin/main`, say. Its name comes from
/// `origin/HEAD`, else `origin/main` or `origin/master` as they are there. A fetch that
/// fails is said, never passed over: the user asked for what origin has now.
pub fn fetch_origin_default(dir: &Path) -> Result<String, String> {
    // Never waits for someone to type a password (`git_ended`).
    let quiet = |args: &[&str]| git_ended(dir, args, Some(FETCH_LIMIT));
    let named = quiet(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .filter(|o| o.0.success())
        .map(|o| String::from_utf8_lossy(&o.1).trim().to_string())
        .filter(|r| r.starts_with("origin/"));
    let found = named.or_else(|| {
        ["origin/main", "origin/master"]
            .into_iter()
            .find(|r| quiet(&["rev-parse", "--verify", "--quiet", r]).is_ok_and(|o| o.0.success()))
            .map(str::to_string)
    });
    let Some(full) = found else {
        return Err(
            "origin has no main branch here: no origin/HEAD, origin/main or origin/master".into(),
        );
    };
    let branch = full.trim_start_matches("origin/");
    let (status, _, said) = quiet(&["fetch", "--quiet", "origin", branch])
        .map_err(|e| format!("could not fetch {full}: {e}"))?;
    if !status.success() {
        let said = String::from_utf8_lossy(&said);
        let last = said
            .lines()
            .last()
            .unwrap_or("")
            .trim_start_matches("fatal: ");
        return Err(format!("could not fetch {full}: {last}"));
    }
    Ok(full)
}

// Removing one worktree on request (#170, decision 103). Everything here refuses when in
// doubt: a check that fails, times out, warns or reads something it does not expect is a
// reason against, never a pass. `unfinished` above is the opposite on purpose (decision 67).

/// How long a git command that only reads may take while a removal is planned.
pub const READ_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// What git, and gh which runs git, is never told from outside: these would make it look
/// at another repository, index or work tree than the one named. `run_within` leaves them
/// out for every program it runs (#175 A2).
const FOREIGN_GIT: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// Runs git in `dir`: how it ended, and what it wrote to stdout and stderr, once it ended
/// within `limit`; an error when it could not be run, waited for or read. Never waits for
/// a password or an answer: stdin is closed. A daemon's idea of what changed (fsmonitor)
/// is not asked: git looks itself. Long paths are allowed on Windows: without them git
/// stops deep in a folder such as `node_modules` (#171 N4).
fn git_ended(
    dir: &Path,
    args: &[&str],
    limit: Option<std::time::Duration>,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    let mut git = std::process::Command::new("git");
    git.arg("-C")
        .arg(dir)
        .args(["-c", "core.fsmonitor=false", "-c", "core.safecrlf=false"])
        .args(["-c", "core.longpaths=true"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        // Reading the status must not write git's files (an index refresh).
        .env("GIT_OPTIONAL_LOCKS", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        git.creation_flags(0x0800_0000);
    }
    let what = format!("git {}", args.first().copied().unwrap_or(""));
    run_within(git, what.trim(), limit)
}

/// Runs a program to its end, or until `limit`: then it is stopped and that is the
/// error. `what` names it in the errors (`git status`, `gh pr list`). Both pipes are read
/// as it runs, so a long answer never stops it. A pipe still open once it ended, held by
/// something it started, is no answer: an error.
fn run_within(
    command: std::process::Command,
    what: &str,
    limit: Option<std::time::Duration>,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    run_until(command, what, limit, None)
}

/// The same, but a pipe still open `grace` after the program ended is let go of: how it
/// ended decides, and what it said may be missing. For a program whose work is done
/// when it ends, whatever a hook of it left running (#178 D2).
fn run_until(
    mut command: std::process::Command,
    what: &str,
    limit: Option<std::time::Duration>,
    grace: Option<std::time::Duration>,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    use std::io::Read;
    use std::process::Stdio;
    for var in FOREIGN_GIT {
        command.env_remove(var);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let program = what.split(' ').next().unwrap_or(what);
    let mut child = command.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{program} is not installed"),
        _ => format!("{program} could not be started: {e}"),
    })?;
    // A pipe that cannot be read to its end is no answer, never an empty one. Read on a
    // thread of its own, which says when it is done: a program that left a pipe open to
    // something it started keeps that thread, not the caller.
    let take = |pipe: Option<Box<dyn Read + Send>>| {
        let (done, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = match pipe {
                Some(mut pipe) => pipe.read_to_end(&mut bytes).map(|_| bytes),
                None => Ok(bytes),
            };
            let _ = done.send(read);
        });
        got
    };
    let out = take(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = take(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if limit.is_some_and(|l| start.elapsed() >= l) => {
                let _ = child.kill();
                let _ = child.wait();
                let secs = limit.map_or(0, |l| l.as_secs());
                return Err(format!("{what} did not answer within {secs} s"));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(e) => return Err(format!("{what} could not be waited for: {e}")),
        }
    };
    // Its pipes within what is left of the limit: they can outlive it (#175 B1).
    let unread = |e: String| format!("what {what} said could not be read: {e}");
    let read = |got: std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>| {
        if let Some(grace) = grace {
            return match got.recv_timeout(grace) {
                Ok(read) => read.map_err(|e| unread(e.to_string())),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(Vec::new()),
                Err(_) => Err(unread("the reader stopped".into())),
            };
        }
        let read = match limit {
            Some(l) => got
                .recv_timeout(l.saturating_sub(start.elapsed()))
                .map_err(|_| unread(format!("it was still open after {} s", l.as_secs()))),
            None => got.recv().map_err(|_| unread("the reader stopped".into())),
        };
        read?.map_err(|e| unread(e.to_string()))
    };
    let out = read(out)?;
    let said = read(err)?;
    Ok((status, out, said))
}

/// The same: what git wrote when it ended well, else the last thing it said as the error.
fn git_run(
    dir: &Path,
    args: &[&str],
    limit: Option<std::time::Duration>,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let (status, out, said) = git_ended(dir, args, limit)?;
    match status.success() {
        true => Ok((out, said)),
        false => Err(last_said(&said, args.first().copied().unwrap_or("git"))),
    }
}

/// The last line git wrote to stderr, without `fatal: ` or `error: `.
fn last_said(said: &[u8], what: &str) -> String {
    let text = String::from_utf8_lossy(said);
    let last = text.lines().rev().map(str::trim).find(|l| !l.is_empty());
    match last {
        Some(l) => l
            .trim_start_matches("fatal: ")
            .trim_start_matches("error: ")
            .to_string(),
        None => format!("git {what} failed"),
    }
}

/// Runs git in `dir` strictly: anything but a clean exit within `limit` is an error that
/// says why. What it says on stderr besides is left aside: for git that changes things.
pub fn git_strict(
    dir: &Path,
    args: &[&str],
    limit: Option<std::time::Duration>,
) -> Result<Vec<u8>, String> {
    git_run(dir, args, limit).map(|(out, _)| out)
}

/// Runs git in `dir` to read, within `READ_LIMIT`: stricter still, anything it says on
/// stderr is an error too. Git that cannot open a folder only warns and exits well; its
/// answer then leaves out what it could not see.
pub fn git_read(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let (out, said) = git_run(dir, args, Some(READ_LIMIT))?;
    let text = String::from_utf8_lossy(&said);
    match text.lines().map(str::trim).find(|l| !l.is_empty()) {
        None => Ok(out),
        Some(line) => Err(format!(
            "git {} warned: {line}",
            args.first().copied().unwrap_or("")
        )),
    }
}

/// One worktree as `git worktree list --porcelain -z` names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// The path as git spells it: given back to git as it is.
    pub path: String,
    pub head: Option<String>,
    /// `refs/heads/` left off; None when detached or bare.
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    /// Why it is locked; Some("") when locked without a reason.
    pub locked: Option<String>,
    pub prunable: bool,
}

/// The worktrees of the repository `dir` belongs to, the main one first, as git lists
/// them. Anything git says that is not understood is an error.
pub fn listed_worktrees(dir: &Path) -> Result<Vec<Listed>, String> {
    let out = git_read(dir, &["worktree", "list", "--porcelain", "-z"])?;
    let text = String::from_utf8(out).map_err(|_| "git listed a path that is not UTF-8")?;
    let mut all = Vec::new();
    let mut fields = text.split('\0').peekable();
    while fields.peek().is_some_and(|f| !f.is_empty()) {
        let mut one: Option<Listed> = None;
        for field in fields.by_ref() {
            if field.is_empty() {
                break;
            }
            let (word, rest) = field.split_once(' ').unwrap_or((field, ""));
            match (word, &mut one) {
                ("worktree", None) => {
                    one = Some(Listed {
                        path: rest.to_string(),
                        head: None,
                        branch: None,
                        bare: false,
                        detached: false,
                        locked: None,
                        prunable: false,
                    })
                }
                (_, None) => return Err(format!("git listed \"{field}\" before a worktree")),
                ("HEAD", Some(l)) => l.head = Some(rest.to_string()),
                ("branch", Some(l)) => {
                    let name = rest.strip_prefix("refs/heads/").unwrap_or(rest);
                    l.branch = Some(name.to_string());
                }
                ("bare", Some(l)) => l.bare = true,
                ("detached", Some(l)) => l.detached = true,
                ("locked", Some(l)) => l.locked = Some(rest.to_string()),
                ("prunable", Some(l)) => l.prunable = true,
                // Something newer git says about a worktree: not understood, so no.
                (other, Some(_)) => return Err(format!("git said \"{other}\" about a worktree")),
            }
        }
        all.push(one.ok_or("git listed an empty worktree")?);
    }
    if all.is_empty() {
        return Err("git listed no worktree".into());
    }
    Ok(all)
}

/// Whether `inner` is `outer` or inside it, both as they are on disk; as written when
/// either cannot be resolved.
pub fn within(inner: &Path, outer: &Path) -> bool {
    let (Ok(inner), Ok(outer)) = (inner.canonicalize(), outer.canonicalize()) else {
        return inner.starts_with(outer);
    };
    inner.starts_with(outer)
}

/// Whether `inner` is in `outer` for a removal's checks. A path that is not there is
/// judged by where it would be: a worktree whose folder was deleted, or a terminal's,
/// loses nothing and blocks nothing elsewhere (#171). None when a path is there and
/// cannot be resolved, or cannot be looked at: the caller counts that against. So is one
/// on a root that is not there: a program working on a drive that was a `subst` of the
/// worktree, or a link to it, may still work in it (#175 A1).
pub fn surely_within(inner: &Path, outer: &Path) -> Option<bool> {
    match (resolved(inner)?, resolved(outer)?) {
        (Where::At(inner), Where::At(outer)) => Some(same_within(&inner, &outer)),
        _ => None,
    }
}

/// Whether the resolved `inner` is in the resolved `outer`: by how they are written, else
/// by what the folders are. One path can be written in more ways than resolving makes
/// alike: on Windows through a network share of this same computer
/// (`\\localhost\C$\...`), likely also a drive mapped to one or a `subst` drive
/// (#176). A folder whose identity cannot be read is judged by how it is written alone,
/// so that working on a real network drive blocks nothing.
fn same_within(inner: &Path, outer: &Path) -> bool {
    if inner.starts_with(outer) {
        return true;
    }
    let Some(target) = identity(outer) else {
        return false;
    };
    inner.ancestors().any(|part| identity(part) == Some(target))
}

/// What a folder is, however it is written: the volume and file number on Windows, the
/// device and inode on macOS and Linux. None when it cannot be read, and when the file
/// system gives no real number (0 or all ones, as some network file systems do): such a
/// number is the same for every folder there (#178 D3).
pub fn identity(path: &Path) -> Option<(u64, u64)> {
    read_identity(path).and_then(known)
}

/// An identity with a real file number; None for 0 and all ones.
fn known(id: (u64, u64)) -> Option<(u64, u64)> {
    (id.1 != 0 && id.1 != u64::MAX).then_some(id)
}

fn read_identity(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        // Neither read nor written, so nothing is held against others; a folder needs
        // backup semantics to be opened at all.
        let file = std::fs::OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .ok()?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the handle is open for the call and `info` is a plain struct it fills.
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
        if ok == 0 {
            return None;
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Some((u64::from(info.dwVolumeSerialNumber), index))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// The same for a worktree git lists: one on a drive that is not connected lies in no
/// folder that is there, and blocks no other removal (#171 P1). Only for git's list:
/// git keeps where it was, and nothing runs there.
pub fn listed_within(inner: &Path, outer: &Path) -> Option<bool> {
    match (resolved(inner)?, resolved(outer)?) {
        (Where::At(inner), Where::At(outer)) => Some(same_within(&inner, &outer)),
        (Where::Nowhere, Where::At(_)) | (Where::At(_), Where::Nowhere) => Some(false),
        (Where::Nowhere, Where::Nowhere) => None,
    }
}

/// Where a path is, for `surely_within`.
enum Where {
    /// Resolved; the part that is not there as written.
    At(PathBuf),
    /// Not even its root is there, such as a drive that is not connected (#171 P1).
    Nowhere,
}

/// `path` as it is on disk; where it is not there, its nearest parent that is, with the
/// rest as written. None on any other error, or for a path that climbs (`..`) where
/// nothing is.
fn resolved(path: &Path) -> Option<Where> {
    match path.canonicalize() {
        Ok(real) => Some(Where::At(real)),
        // A root that cannot be looked at: nothing of it is there.
        Err(_) if path.parent().is_none() && path.is_absolute() => Some(Where::Nowhere),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // A link that points nowhere is there: it cannot be resolved.
            if std::fs::symlink_metadata(path).is_ok() {
                return None;
            }
            let name = path.file_name()?;
            if name == ".." {
                return None;
            }
            match resolved(path.parent()?)? {
                Where::At(parent) => Some(Where::At(parent.join(name))),
                Where::Nowhere => Some(Where::Nowhere),
            }
        }
        Err(_) => None,
    }
}

/// A path as people read it: the system's separators, without Windows' `\\?\`.
pub fn shown(path: &str) -> String {
    let plain = path.strip_prefix(r"\\?\").unwrap_or(path);
    // Git writes `C:/Users/...` on Windows; a path without a drive stays as written.
    match cfg!(windows) && plain.get(1..2) == Some(":") {
        true => plain.replace('/', "\\"),
        false => plain.to_string(),
    }
}

/// What git says about a worktree that the user asked to remove, and what is against it.
/// All of it is what a yes is given to (`Plan::id`): any difference is another plan.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Facts {
    /// The worktree as git spells it in its list: what the removal is given. This is the
    /// folder that goes, whatever link it was reached by.
    pub spelled: String,
    /// The main worktree (or bare repository) as git spells it: where git is run.
    pub main: String,
    pub head: String,
    /// None on a detached HEAD.
    pub branch: Option<String>,
    /// The last commit: short id, commit time (seconds since 1970) and subject.
    pub last: (String, u64, String),
    /// Commits on its branch that no remote has; None when the repository has no remote.
    pub unpushed: Option<usize>,
    /// Ignored files that go with it, by name as git lists them.
    pub files: Vec<String>,
    /// Ignored folders that go with it, as git lists them (with a `/` at the end).
    pub folders: Vec<String>,
    /// Ignored links (symbolic links, junctions): git removes the link, never what it
    /// points to.
    pub links: Vec<String>,
    /// What git says against removing it; empty when nothing is.
    pub against: Vec<String>,
}

/// Up to `n` names, and how many more: `a, b and 3 more`.
fn some_of(names: &[String], n: usize) -> String {
    let shown = names[..names.len().min(n)].join(", ");
    match names.len().saturating_sub(n) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// Whether something is at `path`: an error when that cannot be told.
fn there(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{} cannot be looked at: {e}", path.display())),
    }
}

/// Which of git's worktrees is the folder `real` (resolved): by path first, the folder
/// asked for as written; by what the folder is only when no path fits, so that a plan
/// never names another folder than the one asked for (#178 D3).
fn entry_of(listed: &[Listed], real: &Path) -> Option<usize> {
    let written =
        |l: &Listed| matches!(resolved(Path::new(&l.path)), Some(Where::At(p)) if p == real);
    let same = |l: &Listed| {
        surely_within(Path::new(&l.path), real) == Some(true)
            && surely_within(real, Path::new(&l.path)) == Some(true)
    };
    (listed.iter().position(written)).or_else(|| listed.iter().position(same))
}

/// Reads everything a removal of the worktree at `dir` depends on. An error when git
/// cannot answer, or warns: the caller refuses then.
pub fn removal_facts(dir: &Path) -> Result<Facts, String> {
    let text = |args: &[&str]| -> Result<String, String> {
        let out = git_read(dir, args)?;
        String::from_utf8(out).map_err(|_| format!("git {} said what is not UTF-8", args[0]))
    };
    let real = dir
        .canonicalize()
        .map_err(|e| format!("{} cannot be read: {e}", dir.display()))?;
    let top = text(&["rev-parse", "--show-toplevel"])?;
    if surely_within(Path::new(top.trim()), &real) != Some(true)
        || surely_within(&real, Path::new(top.trim())) != Some(true)
    {
        return Err(format!(
            "{} is not the top folder of a worktree",
            dir.display()
        ));
    }
    let listed = listed_worktrees(dir)?;
    let at =
        entry_of(&listed, &real).ok_or("git does not list it among the repository's worktrees")?;
    let me = &listed[at];
    let mut against = Vec::new();
    if at == 0 {
        against.push("it is the main worktree".to_string());
    }
    if me.bare {
        against.push("it is the bare repository".to_string());
    }
    if let Some(why) = &me.locked {
        against.push(match why.is_empty() {
            true => "git has it locked".to_string(),
            false => format!("git has it locked: {why}"),
        });
    }
    if me.prunable {
        against.push("git says its folder is gone already (git worktree prune)".to_string());
    }
    for other in listed.iter().filter(|l| l.path != me.path) {
        // One that cannot be resolved may be inside: no.
        match listed_within(Path::new(&other.path), &real) {
            Some(false) => {}
            Some(true) => against.push(format!("another worktree is inside it: {}", other.path)),
            None => against.push(format!("another worktree may be inside it: {}", other.path)),
        }
    }
    let head = me
        .head
        .clone()
        .filter(|h| h.len() >= 40 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or("git names no commit for it")?;
    let gitdir = PathBuf::from(text(&["rev-parse", "--absolute-git-dir"])?.trim());
    let underway = [
        ("rebase-merge", "a rebase"),
        ("rebase-apply", "a rebase or git am"),
        ("MERGE_HEAD", "a merge"),
        ("CHERRY_PICK_HEAD", "a cherry-pick"),
        ("REVERT_HEAD", "a revert"),
        ("BISECT_LOG", "a bisect"),
        ("sequencer", "a cherry-pick or revert"),
    ];
    for (file, what) in underway {
        if there(&gitdir.join(file))? {
            against.push(format!("{what} is under way in it"));
        }
    }
    let status = text(&[
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ])?;
    let changed = status.split('\0').filter(|e| !e.is_empty()).count();
    if changed > 0 {
        let what = if changed == 1 { "file" } else { "files" };
        against.push(format!("{changed} changed or untracked {what}"));
    }
    // Files git is told not to look at: their edits are not in the status (#171 M1).
    // Lower case is assume-unchanged, `S` skip-worktree; a sparse checkout marks files
    // that are not there with `S` too, and those lose nothing.
    let flagged = text(&["ls-files", "-v", "-z"])?;
    let mut unseen = Vec::new();
    for entry in flagged.split('\0').filter(|e| !e.is_empty()) {
        let (tag, path) = entry
            .split_once(' ')
            .ok_or_else(|| format!("git ls-files said \"{entry}\""))?;
        let hidden = match tag {
            "H" | "M" => false,
            "S" => true,
            t if t.len() == 1 && t.chars().all(|c| c.is_ascii_lowercase()) => true,
            other => return Err(format!("git ls-files said \"{other}\" about a file")),
        };
        if hidden && there(&real.join(path))? {
            unseen.push(path.to_string());
        }
    }
    if !unseen.is_empty() {
        against.push(format!(
            "git is told not to look at {} (skip-worktree or assume-unchanged): edits there \
             would go unseen: {}",
            match unseen.len() {
                1 => "1 file".to_string(),
                n => format!("{n} files"),
            },
            some_of(&unseen, 5)
        ));
    }
    // A submodule with its own checkout: git refuses it, and the plan says so first.
    let staged = text(&["ls-files", "--stage", "-z"])?;
    for entry in staged.split('\0').filter(|e| e.starts_with("160000 ")) {
        let path = entry.split_once('\t').map_or("", |(_, p)| p);
        if there(&real.join(path).join(".git"))? {
            against.push(format!(
                "submodule {path} is checked out in it: git does not remove a worktree with one"
            ));
        }
    }
    let count = |args: &[&str]| -> Result<usize, String> {
        let said = text(args)?;
        said.trim()
            .parse()
            .map_err(|_| format!("git rev-list said \"{}\"", said.trim()))
    };
    let lost = count(&[
        "rev-list",
        "--count",
        "HEAD",
        "--not",
        "--branches",
        "--remotes",
        "--tags",
    ])?;
    if lost > 0 {
        let what = if lost == 1 {
            "commit is"
        } else {
            "commits are"
        };
        against.push(format!(
            "{lost} {what} on no branch, remote branch or tag: they would be lost"
        ));
    }
    let unpushed = match text(&["remote"])?.trim().is_empty() {
        true => None,
        false => Some(count(&[
            "rev-list",
            "--count",
            "HEAD",
            "--not",
            "--remotes",
        ])?),
    };
    let last = text(&["log", "-1", "--format=%h%x1f%ct%x1f%s"])?;
    let mut parts = last.trim_end_matches('\n').splitn(3, '\u{1f}');
    let (id, time, subject) = (parts.next(), parts.next(), parts.next());
    let last = match (id, time.and_then(|t| t.parse().ok()), subject) {
        (Some(id), Some(time), Some(subject)) => (id.to_string(), time, subject.to_string()),
        _ => return Err(format!("git log said \"{}\"", last.trim())),
    };
    let ignored = text(&[
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
    ])?;
    let (mut files, mut folders, mut links) = (Vec::new(), Vec::new(), Vec::new());
    for entry in ignored.split('\0').filter(|e| !e.is_empty()) {
        let path = real.join(entry.trim_end_matches('/'));
        let on_disk = std::fs::symlink_metadata(&path)
            .map_err(|e| format!("{} cannot be looked at: {e}", path.display()))?;
        match () {
            _ if on_disk.file_type().is_symlink() => links.push(entry.to_string()),
            _ if entry.ends_with('/') => folders.push(entry.to_string()),
            _ => files.push(entry.to_string()),
        }
    }
    Ok(Facts {
        spelled: me.path.clone(),
        main: listed[0].path.clone(),
        head,
        branch: me.branch.clone(),
        last,
        unpushed,
        files,
        folders,
        links,
        against,
    })
}

/// How a removal ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removed {
    /// Git removed it and the folder is gone.
    Done,
    /// Git refused and the folder is whole, as the plan showed it: nothing was removed.
    /// Git's reason.
    Refused(String),
    /// The folder is gone, but git still lists it (`git worktree prune` tidies that up).
    /// Git's reason, if it gave one.
    Listed(Option<String>),
    /// Part of the folder is still there: what is left stays for the user. Git's
    /// reason, if it gave one.
    Halfway(Option<String>),
}

/// Asks git to remove the worktree of `facts`, never with `--force`, and checks what it
/// did. remora never deletes anything of it itself.
pub fn remove_worktree(facts: &Facts) -> Removed {
    let main = Path::new(&facts.main);
    // `--`: whatever the path looks like, it is never taken for an option.
    let ended = git_ended(main, &["worktree", "remove", "--", &facts.spelled], None);
    let (code, said) = match ended {
        Ok((status, _, _)) if status.success() => (Some(0), None),
        Ok((status, _, said)) => (status.code(), Some(last_said(&said, "worktree"))),
        Err(e) => (None, Some(e)),
    };
    let path = Path::new(&facts.spelled);
    let listed = listed_worktrees(main).map(|all| all.iter().any(|l| l.path == facts.spelled));
    judged(code, said, listed, there(path), || whole(facts))
}

/// How a removal ended, from git's exit code and what it said, whether git still lists
/// it, whether its folder is there, and whether that folder is whole. "Refused" only when
/// git refused before it began (exit code 128) and nothing is missing: git that stopped
/// while it emptied a folder exits otherwise (255), and the folder may look whole from
/// the outside (#171 N3).
fn judged(
    code: Option<i32>,
    said: Option<String>,
    listed: Result<bool, String>,
    there: Result<bool, String>,
    whole: impl FnOnce() -> bool,
) -> Removed {
    match (listed, there) {
        (Ok(false), Ok(false)) => Removed::Done,
        (Ok(true), Ok(false)) => Removed::Listed(said),
        (Ok(true), Ok(true)) if code == Some(128) && whole() => {
            Removed::Refused(said.unwrap_or("git still lists it".into()))
        }
        (Err(e), _) | (_, Err(e)) => {
            Removed::Halfway(Some(format!("git could not say what is left: {e}")))
        }
        _ => Removed::Halfway(said),
    }
}

/// Whether the worktree of `facts` is all there still: every file git has, and every
/// ignored file, folder and link the plan named. Anything that cannot be told is a no.
fn whole(facts: &Facts) -> bool {
    let root = Path::new(&facts.spelled);
    let ignored = facts.files.iter().chain(&facts.folders).chain(&facts.links);
    let kept = ignored
        .map(|e| there(&root.join(e.trim_end_matches('/'))))
        .all(|t| t == Ok(true));
    let deleted = git_read(root, &["ls-files", "--deleted", "-z"]);
    kept && deleted.is_ok_and(|d| d.is_empty())
}

/// What a worktree holds on disk, read while a plan to remove it is open: in all, and
/// in each of its ignored folders. On Unix by blocks, as `du` counts; on Windows by file
/// sizes. Links are counted as links, never followed. On the way it finds what a yes
/// must wait for: repositories of their own inside, and folders it cannot open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sizes {
    /// None until all is read.
    pub total: Option<u64>,
    /// In the order of `Facts::folders`; None until read.
    pub folders: Vec<Option<u64>>,
    /// Folders below it with a `.git` of their own, relative to it: they would go too.
    pub repos: Vec<String>,
    /// What could not be opened or looked at, relative to it: sizes are at least.
    pub unread: Vec<String>,
    /// True once all of it was walked.
    pub done: bool,
}

impl Sizes {
    /// Whether the walk is done and found nothing that is against removing.
    pub fn clean(&self) -> bool {
        self.done && self.repos.is_empty() && self.unread.is_empty()
    }
}

/// Walks `root` once and fills `sizes` as it goes, each folder of `folders` (as git
/// lists them, relative to `root`) when it is done and the whole at the end. Stops
/// without a total, and not done, as soon as `stop` is set.
pub fn read_sizes(
    root: &Path,
    folders: &[String],
    stop: &std::sync::atomic::AtomicBool,
    sizes: &std::sync::Mutex<Sizes>,
) {
    let parts: std::collections::HashMap<PathBuf, usize> = folders
        .iter()
        .enumerate()
        .map(|(i, f)| (root.join(f.trim_end_matches('/')), i))
        .collect();
    *sizes.lock().unwrap() = Sizes {
        folders: vec![None; folders.len()],
        ..Sizes::default()
    };
    // The folder itself, never a link to it: a walk that ends at a link reads nothing,
    // and a removal must not take that for all (#171 N1).
    let is_folder =
        std::fs::symlink_metadata(root).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
    if !is_folder {
        sizes.lock().unwrap().unread.push(".".into());
        return;
    }
    let walker = Walker {
        root,
        parts: &parts,
        stop,
        sizes,
    };
    if let Some(total) = walker.walk(root) {
        let mut sizes = sizes.lock().unwrap();
        sizes.total = Some(total);
        sizes.done = true;
    }
}

struct Walker<'a> {
    root: &'a Path,
    parts: &'a std::collections::HashMap<PathBuf, usize>,
    stop: &'a std::sync::atomic::AtomicBool,
    sizes: &'a std::sync::Mutex<Sizes>,
}

impl Walker<'_> {
    fn name(&self, path: &Path) -> String {
        let rel = path.strip_prefix(self.root).unwrap_or(path);
        rel.to_string_lossy().replace('\\', "/")
    }

    fn walk(&self, path: &Path) -> Option<u64> {
        if self.stop.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let meta = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta,
            // Gone while walking: nothing there to count.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(0),
            Err(_) => {
                self.sizes.lock().unwrap().unread.push(self.name(path));
                return Some(0);
            }
        };
        let own = on_disk(&meta);
        // A link (a junction too) is not followed: what it points to is not in the worktree.
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Some(own);
        }
        let entries = match std::fs::read_dir(path) {
            Ok(entries) => entries,
            Err(_) => {
                self.sizes.lock().unwrap().unread.push(self.name(path));
                return Some(own);
            }
        };
        let mut sum = own;
        for entry in entries {
            let Ok(entry) = entry else {
                self.sizes.lock().unwrap().unread.push(self.name(path));
                continue;
            };
            // A `.git` below the top: a repository of its own, which goes with it.
            if entry.file_name() == ".git" && path != self.root {
                self.sizes.lock().unwrap().repos.push(self.name(path));
            }
            sum += self.walk(&entry.path())?;
        }
        if let Some(i) = self.parts.get(path) {
            self.sizes.lock().unwrap().folders[*i] = Some(sum);
        }
        Some(sum)
    }
}

#[cfg(unix)]
fn on_disk(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    // st_blocks counts 512-byte units: a sparse file counts as it costs.
    meta.blocks() * 512
}

#[cfg(not(unix))]
fn on_disk(meta: &std::fs::Metadata) -> u64 {
    meta.len()
}

/// The repository `dir` belongs to, by git's own folder for it: the same for each of its
/// worktrees. Read from the disk; no git runs.
pub fn repository_of(dir: &Path) -> Option<PathBuf> {
    let common = common_dir(git_dir(&worktree_of(dir)?)?);
    Some(common.canonicalize().unwrap_or(common))
}

/// What the list of worktrees that could go reads of one (#170 step 2): a few quick
/// questions to git, never a walk through the folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Glance {
    /// When its last commit was made, in seconds since 1970.
    pub commit: u64,
    /// Changed, new or deleted files git sees (ignored ones are not counted).
    pub changed: usize,
    /// When a changed file git has was last written, the newest of them. A refreshed
    /// index never counts: only the files themselves.
    pub touched: Option<u64>,
    /// Commits on no branch, remote branch or tag, while HEAD is detached.
    pub lost: usize,
}

/// Reads the `Glance` of the worktree at `dir`. Any error of git's is an error.
pub fn glance(dir: &Path, detached: bool) -> Result<Glance, String> {
    let read = |args: &[&str]| git_read(dir, args);
    let commit = String::from_utf8_lossy(&read(&["log", "-1", "--format=%ct", "HEAD"])?)
        .trim()
        .parse::<u64>()
        .map_err(|_| "git log gave no time".to_string())?;
    let status = read(&["status", "--porcelain=v1", "-z", "--untracked-files=normal"])?;
    let (mut changed, mut touched) = (0, None::<u64>);
    let mut fields = status.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let Some(field) = fields.next() {
        if field.len() < 4 {
            return Err("git status said something not understood".into());
        }
        changed += 1;
        let (xy, path) = (&field[..2], &field[3..]);
        // A rename or a copy names where it came from next.
        if xy.contains(&b'R') || xy.contains(&b'C') {
            fields.next();
        }
        if xy == b"??" {
            continue;
        }
        let when = std::fs::metadata(dir.join(String::from_utf8_lossy(path).as_ref()))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        touched = touched.max(when);
    }
    let lost = match detached {
        false => 0,
        true => {
            let not = ["--not", "--branches", "--remotes", "--tags"];
            let args = [&["rev-list", "--count", "HEAD"][..], &not[..]].concat();
            String::from_utf8_lossy(&read(&args)?)
                .trim()
                .parse()
                .map_err(|_| "git rev-list gave no count".to_string())?
        }
    };
    Ok(Glance {
        commit,
        changed,
        touched,
        lost,
    })
}

/// A branch's pull request, as the list of worktrees shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrMark {
    pub number: u64,
    /// `open`, `merged` or `closed`.
    pub state: String,
}

/// The pull requests of a repository, as the list of worktrees needs them.
#[derive(Clone, Debug, PartialEq)]
pub enum Prs {
    /// No remote of it is on GitHub: there is no pull request to ask for.
    NoGitHub,
    /// By branch: an open one wins over others of the same branch, then the newest.
    Known(HashMap<String, PrMark>),
    /// A remote may be on GitHub, and gh cannot say: why.
    Unknown(String),
}

/// How long gh may take for one list of pull requests.
const GH_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// The most pull requests gh is asked for at once. A full page may leave one out.
const PR_PAGE: usize = 1000;

/// The pull requests of the repository whose worktree `main` is: gh asked for the open
/// ones on their own, then for all, each within `GH_LIMIT`. Only when a remote may be on
/// GitHub (`maybe_github`); gh's own word that none is counts too.
pub fn prs_by_branch(main: &Path) -> Prs {
    prs_asking(main, "gh")
}

/// The same, with `gh` the program to ask.
fn prs_asking(main: &Path, gh: &str) -> Prs {
    let remotes = match git_read(main, &["config", "--get-regexp", r"^remote\..*\.url$"]) {
        Ok(out) => String::from_utf8_lossy(&out).to_string(),
        // Exit 1 with nothing said: no remote at all.
        Err(e) if e.contains("config failed") => String::new(),
        Err(e) => return Prs::Unknown(e),
    };
    let hosts = gh_hosts();
    let urls = remotes
        .lines()
        .filter_map(|l| l.split_once(' ').map(|(_, u)| u.trim()));
    if !urls.into_iter().any(|u| maybe_github(u, &hosts)) {
        return Prs::NoGitHub;
    }
    let ask = |state: &str| -> Result<Vec<Value>, Option<String>> {
        let mut gh = std::process::Command::new(gh);
        gh.args(["pr", "list", "--state", state, "--limit"])
            .arg(PR_PAGE.to_string())
            .args(["--json", "number,state,headRefName"])
            .current_dir(main)
            // The repository is the one `main` is, never one named from outside.
            .env_remove("GH_REPO")
            .env("GH_PROMPT_DISABLED", "1");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            gh.creation_flags(0x0800_0000);
        }
        let (status, out, said) = run_within(gh, "gh pr list", Some(GH_LIMIT)).map_err(Some)?;
        if !status.success() {
            let said = String::from_utf8_lossy(&said);
            let lower = said.to_lowercase();
            // gh's own word that no remote is on a GitHub it knows: nothing to ask for.
            if lower.contains("no git remotes found") || lower.contains("known github host") {
                return Err(None);
            }
            let line = said.lines().map(str::trim).find(|l| !l.is_empty());
            return Err(Some(format!("gh pr list: {}", line.unwrap_or("failed"))));
        }
        serde_json::from_slice(&out).map_err(|_| Some("gh pr list answered something else".into()))
    };
    let open = match ask("open") {
        Ok(open) => open,
        Err(None) => return Prs::NoGitHub,
        Err(Some(why)) => return Prs::Unknown(why),
    };
    // The rest only says how each branch's ended; open is what counts.
    let all = ask("all").unwrap_or_default();
    prs_of(&open, &all)
}

/// The pull requests by branch, from gh's open ones and all of them. A full page of open
/// ones may leave one out: then it cannot be told.
fn prs_of(open: &[Value], all: &[Value]) -> Prs {
    if open.len() >= PR_PAGE {
        return Prs::Unknown(format!("there are {PR_PAGE} or more open pull requests"));
    }
    let mut by = HashMap::<String, PrMark>::new();
    for pr in all.iter().chain(open) {
        let (Some(branch), Some(number), Some(state)) = (
            pr["headRefName"].as_str(),
            pr["number"].as_u64(),
            pr["state"].as_str(),
        ) else {
            return Prs::Unknown("gh pr list answered something else".into());
        };
        let mark = PrMark {
            number,
            state: state.to_lowercase(),
        };
        let better = |old: &PrMark| {
            let open = |m: &PrMark| m.state == "open";
            (open(&mark), mark.number) > (open(old), old.number)
        };
        if by.get(branch).is_none_or(better) {
            by.insert(branch.to_string(), mark);
        }
    }
    Prs::Known(by)
}

/// Whether the remote at `url` may be on GitHub: github.com and its like, a host gh is
/// signed in to (`hosts`, GitHub Enterprise among them), or a name that is no host name
/// (an ssh alias, which gh resolves). Not a folder, and not another host by name.
fn maybe_github(url: &str, hosts: &[String]) -> bool {
    let rest = match url.split_once("://") {
        Some(("file", _)) => return false,
        Some((_, rest)) => rest,
        // `user@host:path`, or a folder (`C:/x`, `/x`, `../x`).
        None => match url.split_once(':') {
            Some((host, _)) if host.len() > 1 && !host.contains(['/', '\\']) => url,
            _ => return false,
        },
    };
    let host = rest.split(['/', ':']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host).to_lowercase();
    if host.is_empty() {
        return false;
    }
    !host.contains('.')
        || host.contains("github")
        || host.ends_with("ghe.com")
        || hosts.iter().any(|h| h.eq_ignore_ascii_case(&host))
}

/// The hosts gh knows: `GH_HOST` and those in its `hosts.yml`.
fn gh_hosts() -> Vec<String> {
    let mut hosts: Vec<String> = std::env::var("GH_HOST").into_iter().collect();
    let dir = std::env::var_os("GH_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            if cfg!(windows) {
                Some(PathBuf::from(std::env::var_os("APPDATA")?).join("GitHub CLI"))
            } else if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
                Some(PathBuf::from(xdg).join("gh"))
            } else {
                Some(
                    PathBuf::from(std::env::var_os("HOME")?)
                        .join(".config")
                        .join("gh"),
                )
            }
        });
    if let Some(text) = dir.and_then(|d| std::fs::read_to_string(d.join("hosts.yml")).ok()) {
        // Its hosts are its keys at the top: `github.example.com:`.
        for line in text.lines() {
            if let Some(host) = line
                .strip_suffix(':')
                .filter(|h| !h.starts_with([' ', '\t', '#']))
            {
                hosts.push(host.trim_matches('"').to_string());
            }
        }
    }
    hosts
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// Runs git for a test, which must work.
    pub(crate) fn run_git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// A real repository made by git, with one linked worktree on branch `feat/fix`, in
    /// `<test folder>/<name>`. The repository ignores `.env` and `target/`. Its main
    /// worktree and the linked one, spelled as made (a canonical path on Windows starts

    #[test]
    fn only_a_remote_that_may_be_on_github_has_pull_requests_to_ask_for() {
        let known = vec!["git.example.com".to_string()];
        let may = |url: &str| maybe_github(url, &known);
        // GitHub, its Enterprise hosts by name, and a host gh is signed in to.
        assert!(may("https://github.com/me/shop.git"));
        assert!(may("git@github.com:me/shop.git"));
        assert!(may("ssh://git@github.com:22/me/shop.git"));
        assert!(may("https://github.example.com/me/shop"));
        assert!(may("https://example.ghe.com/me/shop"));
        assert!(may("https://git.example.com/me/shop"));
        assert!(may("me@GIT.example.com:me/shop"));
        // An ssh alias: gh resolves it, so gh is asked.
        assert!(may("work:me/shop.git"));
        // Another host by name, and folders, are not.
        assert!(!may("https://gitlab.example.com/me/shop.git"));
        assert!(!may("git@gitlab.example.com:me/shop.git"));
        assert!(!may("file:///srv/git/shop.git"));
        assert!(!may("/srv/git/shop.git"));
        assert!(!may("../shop.git"));
        assert!(!may("C:/git/shop.git"));
        assert!(!may(r"C:\git\shop.git"));
    }

    #[test]
    fn without_a_remote_on_github_gh_is_not_asked() {
        // A gh that is not there: asked, it would make the answer "cannot be told".
        let gh = "no-such-gh-anywhere";
        let (dir, _) = real_repo("prs-no-github");
        assert_eq!(prs_asking(&dir, gh), Prs::NoGitHub);
        let gitlab = "https://gitlab.example.com/me/shop.git";
        run_git(&dir, &["remote", "add", "origin", gitlab]);
        assert_eq!(prs_asking(&dir, gh), Prs::NoGitHub);
        // A remote that may be on GitHub: asked, and gh not being there is said.
        run_git(&dir, &["remote", "add", "up", "git@github.com:me/shop.git"]);
        assert_eq!(
            prs_asking(&dir, gh),
            Prs::Unknown("gh is not installed".into())
        );
    }

    #[test]
    fn open_pull_requests_win_and_a_full_page_of_them_cannot_be_told() {
        let pr = |n: u64, state: &str, branch: &str| json!({"number": n, "state": state, "headRefName": branch});
        let open = [pr(7, "OPEN", "fix")];
        let all = [
            pr(9, "MERGED", "fix"),
            pr(3, "CLOSED", "old"),
            pr(7, "OPEN", "fix"),
        ];
        let Prs::Known(by) = prs_of(&open, &all) else {
            panic!()
        };
        assert_eq!(by["fix"].number, 7);
        assert_eq!(by["old"].state, "closed");
        // Open ones asked for on their own count even when all of them are too many.
        let Prs::Known(by) = prs_of(&open, &[]) else {
            panic!()
        };
        assert_eq!(by["fix"].state, "open");
        let page: Vec<Value> = (0..PR_PAGE as u64).map(|n| pr(n, "OPEN", "b")).collect();
        assert!(matches!(prs_of(&page, &[]), Prs::Unknown(why) if why.contains("1000")));
    }

    #[test]
    fn a_folder_is_the_same_however_it_is_written_and_another_is_not() {
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("git-identity");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a").join("deep")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        let a = identity(&root.join("a"));
        assert!(a.is_some());
        assert_eq!(identity(&root.join("a").join("deep").join("..")), a);
        assert_ne!(identity(&root.join("b")), a);
        assert_eq!(identity(&root.join("not-there")), None);
        // Inside by what the folders are, even where the spelling differs.
        let (a, deep) = (root.join("a"), root.join("a").join("deep"));
        assert!(same_within(&deep, &a));
        assert!(!same_within(&root.join("b"), &a));
        assert!(!same_within(&a, &deep));
    }

    #[test]
    fn a_program_run_is_never_pointed_at_another_repository_from_outside() {
        // remora started with another repository's GIT_DIR: gh, which runs git, would
        // report that one's pull requests (#175 A2).
        let (main, _) = real_repo("run-foreign");
        let (other, _) = real_repo("run-foreign-other");
        let mut git = std::process::Command::new("git");
        git.args(["rev-parse", "--absolute-git-dir"])
            .current_dir(&main)
            .env("GIT_DIR", other.join(".git"));
        let (status, out, _) = run_within(git, "git rev-parse", None).unwrap();
        assert!(status.success());
        let said = String::from_utf8_lossy(&out).trim().to_string();
        let shop = std::path::PathBuf::from(&said);
        assert!(
            within(&shop, &main.join(".git")) && within(&main.join(".git"), &shop),
            "{said}"
        );
    }

    #[test]
    fn every_program_remora_runs_for_git_goes_through_run_within() {
        // So none of them follows a GIT_DIR, or gh a GH_REPO, that remora was started
        // with, and none runs without a limit where one is set (#176).
        let code = include_str!("git.rs");
        let code = &code[..code.find("pub(crate) mod tests {").unwrap()];
        assert_eq!(code.matches(".output()").count(), 0);
        assert_eq!(code.matches(".spawn()").count(), 1, "only in run_within");
        assert_eq!(code.matches(".status()").count(), 0);
        let gh = gh_in(Path::new("."));
        let removed: Vec<_> = gh.get_envs().filter(|(_, v)| v.is_none()).collect();
        assert_eq!(removed, [(std::ffi::OsStr::new("GH_REPO"), None)]);
    }

    #[test]
    fn a_pipe_left_open_by_what_a_program_started_ends_at_its_limit_too() {
        // The program ends at once; what it started keeps its output open (#175 B1).
        // The limit leaves a busy computer time to start and end `cmd`: were it slower
        // than that, the test would see a program that does not answer instead.
        #[cfg(windows)]
        let mut leaves = std::process::Command::new("cmd");
        #[cfg(windows)]
        leaves.args(["/c", "start /b ping -n 30 127.0.0.1"]);
        #[cfg(not(windows))]
        let mut leaves = std::process::Command::new("sh");
        #[cfg(not(windows))]
        leaves.args(["-c", "sleep 30 &"]);
        let asked = std::time::Instant::now();
        let got = run_within(leaves, "leaves", Some(std::time::Duration::from_secs(5)));
        let why = got.err().unwrap_or_default();
        assert!(why.contains("still open after 5 s"), "{why}");
        assert!(asked.elapsed() < std::time::Duration::from_secs(20));
    }
    #[test]
    fn a_program_that_does_not_answer_is_stopped_at_its_limit() {
        #[cfg(windows)]
        let mut slow = std::process::Command::new("ping");
        #[cfg(windows)]
        slow.args(["-n", "30", "127.0.0.1"]);
        #[cfg(not(windows))]
        let mut slow = std::process::Command::new("sleep");
        #[cfg(not(windows))]
        slow.arg("30");
        let asked = std::time::Instant::now();
        let got = run_within(slow, "slow one", Some(std::time::Duration::from_secs(1)));
        assert_eq!(got.unwrap_err(), "slow one did not answer within 1 s");
        assert!(asked.elapsed() < std::time::Duration::from_secs(10));
        let missing = std::process::Command::new("no-such-program-anywhere");
        assert_eq!(
            run_within(missing, "no-such-program-anywhere x", None).unwrap_err(),
            "no-such-program-anywhere is not installed"
        );
    }
    /// with `\\?\`, which git does not take).
    pub(crate) fn real_repo(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(crate::test_dir()).join(name);
        let _ = std::fs::remove_dir_all(&root);
        let main = root.join("shop");
        std::fs::create_dir_all(&main).unwrap();
        run_git(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join(".gitignore"), ".env\ntarget/\n").unwrap();
        std::fs::write(main.join("cart.txt"), "one\n").unwrap();
        run_git(&main, &["add", "."]);
        run_git(&main, &["commit", "-q", "-m", "first"]);
        let linked = root.join("shop-wt").join("fix");
        let spelled = linked.to_string_lossy().to_string();
        run_git(
            &main,
            &["worktree", "add", "-q", "-b", "feat/fix", &spelled],
        );
        (main, linked)
    }

    /// The facts of a worktree that git can answer for.
    fn facts(dir: &Path) -> Facts {
        removal_facts(dir).unwrap()
    }

    #[test]
    fn a_file_number_that_is_no_number_tells_nothing() {
        assert_eq!(known((7, 0)), None);
        assert_eq!(known((7, u64::MAX)), None);
        assert_eq!(known((7, 42)), Some((7, 42)));
    }

    #[cfg(windows)]
    #[test]
    fn git_s_entry_is_the_folder_asked_for_as_written_before_one_that_is_the_same() {
        // The same folder twice in git's list, through a share of this computer first:
        // the plan names the one written as asked (#178 D3).
        let (_, linked) = real_repo("entry-written");
        let real = linked.canonicalize().unwrap();
        let local = shown(&real.to_string_lossy());
        let (drive, rest) = local.split_once(":\\").expect("a drive path");
        let shared = format!(r"\\localhost\{drive}$\{rest}");
        if std::fs::metadata(&shared).is_err() {
            eprintln!("{shared} cannot be reached: skipped");
            return;
        }
        let entry = |path: &str| Listed {
            path: path.to_string(),
            head: None,
            branch: None,
            bare: false,
            detached: false,
            locked: None,
            prunable: false,
        };
        let listed = [entry(&shared), entry(&local)];
        assert_eq!(entry_of(&listed, &real), Some(1));
        // Only through the share: then by what the folder is.
        assert_eq!(entry_of(&listed[..1], &real), Some(0));
    }

    #[test]
    fn a_worktree_is_made_when_a_hook_leaves_something_running() {
        // A post-checkout hook starts a watcher that keeps git's output open: git ended
        // well and the worktree is there, so that is what counts (#178 D2).
        let (main, _) = real_repo("add-hook-leaves");
        let hook = main.join(".git").join("hooks").join("post-checkout");
        // It runs far longer than any limit here: what is measured is whether git's
        // answer waited for it, not how fast a loaded machine is.
        std::fs::write(&hook, "#!/bin/sh\nsleep 120 &\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let dir = main.parent().unwrap().join("watched");
        let asked = std::time::Instant::now();
        add_worktree(&main, "feat/watched", &dir, None).unwrap();
        let took = asked.elapsed();
        assert!(dir.join("cart.txt").exists());
        assert!(
            took < std::time::Duration::from_secs(60),
            "waited {took:?} for what the hook left"
        );
    }

    #[test]
    fn a_clean_worktree_has_nothing_against_it_and_goes_while_its_branch_stays() {
        let (main, linked) = real_repo("rm-clean");
        // A commit only on its branch: the branch keeps it.
        std::fs::write(linked.join("cart.txt"), "two\n").unwrap();
        run_git(&linked, &["commit", "-q", "-am", "only here"]);
        let mine = run_git(&linked, &["rev-parse", "HEAD"]);
        let f = facts(&linked);
        assert_eq!(f.against, Vec::<String>::new());
        assert_eq!(f.branch.as_deref(), Some("feat/fix"));
        assert_eq!(f.head, mine.trim());
        assert_eq!(f.last.2, "only here");
        // No remote: nothing can be said about pushing.
        assert_eq!(f.unpushed, None);
        assert!(within(Path::new(&f.main), &main) && within(&main, Path::new(&f.main)));
        assert_eq!(remove_worktree(&f), Removed::Done);
        assert!(!linked.exists());
        let kept = run_git(&main, &["rev-parse", "feat/fix"]);
        assert_eq!(kept.trim(), mine.trim(), "the branch still has the commit");
    }

    #[test]
    fn ignored_files_folders_and_links_are_named_before_they_would_go() {
        let (_, linked) = real_repo("rm-ignored");
        std::fs::write(linked.join(".env"), "TOKEN=x\n").unwrap();
        std::fs::create_dir_all(linked.join("target/debug")).unwrap();
        std::fs::write(linked.join("target/debug/app"), vec![7u8; 5000]).unwrap();
        let f = facts(&linked);
        assert_eq!(f.against, Vec::<String>::new());
        assert_eq!(f.files, vec![".env".to_string()]);
        assert_eq!(f.folders, vec!["target/".to_string()]);
        // The sizes: the folder when it is done, the whole at the end.
        let sizes = std::sync::Mutex::new(Sizes::default());
        let stop = std::sync::atomic::AtomicBool::new(false);
        read_sizes(&linked, &f.folders, &stop, &sizes);
        let sizes = sizes.into_inner().unwrap();
        let target = sizes.folders[0].unwrap();
        assert!(target >= 5000, "{target}");
        assert!(sizes.total.unwrap() >= target);
        // Stopped: no total, never a 0.
        let stopped = std::sync::Mutex::new(Sizes::default());
        let stop = std::sync::atomic::AtomicBool::new(true);
        read_sizes(&linked, &f.folders, &stop, &stopped);
        assert_eq!(stopped.into_inner().unwrap().total, None);
    }

    /// A link at `link` to the folder `to`: a junction on Windows, else a symbolic link.
    pub fn link_to(to: &Path, link: &Path) {
        #[cfg(windows)]
        {
            let out = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(link)
                .arg(to)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, link).unwrap();
    }

    #[test]
    fn a_link_in_a_worktree_goes_and_what_it_points_to_stays() {
        let (main, linked) = real_repo("rm-link");
        let outside = linked.parent().unwrap().join("precious");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "keep\n").unwrap();
        std::fs::write(
            linked.join(".git").parent().unwrap().join(".gitignore"),
            ".env\ntarget/\nshared\nshared/\n",
        )
        .unwrap();
        run_git(&linked, &["commit", "-q", "-am", "ignore the link"]);
        link_to(&outside, &linked.join("shared"));
        let f = facts(&linked);
        assert_eq!(f.against, Vec::<String>::new());
        assert_eq!(f.links.len(), 1, "{f:?}");
        assert!(f.links[0].starts_with("shared"));
        // The size walk does not follow it either.
        let sizes = std::sync::Mutex::new(Sizes::default());
        read_sizes(
            &linked,
            &f.folders,
            &std::sync::atomic::AtomicBool::new(false),
            &sizes,
        );
        assert!(sizes.into_inner().unwrap().total.unwrap() < 4096 * 64);
        let removed = remove_worktree(&f);
        // Git leaves a junction, and so its folder, behind on Windows: halfway, said so.
        assert!(
            matches!(removed, Removed::Done | Removed::Halfway(_)),
            "{removed:?}"
        );
        assert_eq!(
            std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "keep\n"
        );
        assert!(!run_git(&main, &["worktree", "list"]).contains("fix"));
    }

    #[test]
    fn anything_that_would_be_lost_or_is_under_way_is_against_it() {
        let (main, linked) = real_repo("rm-against");
        // The main worktree never goes.
        assert!(facts(&main)
            .against
            .contains(&"it is the main worktree".to_string()));
        // A changed file and an untracked one.
        std::fs::write(linked.join("cart.txt"), "changed\n").unwrap();
        std::fs::write(linked.join("new.txt"), "new\n").unwrap();
        let f = facts(&linked);
        assert_eq!(f.against, vec!["2 changed or untracked files".to_string()]);
        assert_eq!(remove_worktree(&f), Removed::Refused(remove_refusal(&f)));
        assert!(
            linked.join("new.txt").exists(),
            "git refused: all is still there"
        );
        run_git(&linked, &["checkout", "-q", "--", "cart.txt"]);
        std::fs::remove_file(linked.join("new.txt")).unwrap();
        // A commit on a detached HEAD, on no branch.
        run_git(&linked, &["checkout", "-q", "--detach"]);
        std::fs::write(linked.join("cart.txt"), "detached\n").unwrap();
        run_git(&linked, &["commit", "-q", "-am", "nowhere else"]);
        let f = facts(&linked);
        assert_eq!(f.branch, None);
        assert_eq!(
            f.against,
            vec!["1 commit is on no branch, remote branch or tag: they would be lost".to_string()]
        );
        // A tag keeps it: then nothing is lost.
        run_git(&linked, &["tag", "kept"]);
        assert_eq!(facts(&linked).against, Vec::<String>::new());
        // Locked.
        let spelled = linked.to_string_lossy().to_string();
        run_git(
            &main,
            &["worktree", "lock", "--reason", "on a stick", &spelled],
        );
        assert_eq!(
            facts(&linked).against,
            vec!["git has it locked: on a stick".to_string()]
        );
        run_git(&main, &["worktree", "unlock", &spelled]);
        // A merge under way.
        run_git(&linked, &["checkout", "-q", "feat/fix"]);
        std::fs::write(linked.join("cart.txt"), "fix\n").unwrap();
        run_git(&linked, &["commit", "-q", "-am", "fix"]);
        std::fs::write(main.join("cart.txt"), "main\n").unwrap();
        run_git(&main, &["commit", "-q", "-am", "main"]);
        let merge = std::process::Command::new("git")
            .arg("-C")
            .arg(&linked)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "merge",
                "main",
            ])
            .output()
            .unwrap();
        assert!(!merge.status.success(), "the merge conflicts");
        let against = facts(&linked).against;
        assert!(
            against.contains(&"a merge is under way in it".to_string()),
            "{against:?}"
        );
    }

    /// What git says when it refuses a worktree with changes, as `remove_worktree` passes
    /// it on: read from git itself, since its words differ between versions.
    fn remove_refusal(f: &Facts) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&f.main)
            .args(["worktree", "remove", "--", &f.spelled])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        let last = said
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap();
        last.trim_start_matches("fatal: ")
            .trim_start_matches("error: ")
            .to_string()
    }

    #[test]
    fn a_worktree_inside_it_a_subfolder_or_a_failing_git_is_never_a_yes() {
        let (main, linked) = real_repo("rm-inside");
        // Another worktree inside this one.
        let inner = linked.join("inner");
        let spelled = inner.to_string_lossy().to_string();
        std::fs::write(
            linked.join(".git").parent().unwrap().join(".gitignore"),
            ".env\ntarget/\ninner/\n",
        )
        .unwrap();
        run_git(&linked, &["commit", "-q", "-am", "ignore inner"]);
        run_git(&main, &["worktree", "add", "-q", "-b", "inner", &spelled]);
        let against = facts(&linked).against;
        assert!(
            against
                .iter()
                .any(|a| a.starts_with("another worktree is inside it")),
            "{against:?}"
        );
        // A subfolder is not a worktree's top folder.
        std::fs::create_dir_all(main.join("src")).unwrap();
        assert!(removal_facts(&main.join("src")).is_err());
        // Git cannot read the worktree: no facts, an error that says why.
        std::fs::write(inner.join(".git"), "gitdir: /no/such/place\n").unwrap();
        assert!(removal_facts(&inner).is_err());
        // Git that does not answer in time.
        let slow = git_strict(&main, &["status"], Some(std::time::Duration::ZERO));
        assert!(slow.unwrap_err().contains("did not answer"));
        // Not a repository at all.
        let nowhere = std::env::temp_dir()
            .join(crate::test_dir())
            .join("rm-nowhere");
        std::fs::create_dir_all(&nowhere).unwrap();
        assert!(removal_facts(&nowhere).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_file_held_open_stops_git_halfway_and_what_is_left_is_left() {
        use std::os::windows::fs::OpenOptionsExt;
        let (main, linked) = real_repo("rm-open");
        std::fs::write(linked.join(".env"), "TOKEN=x\n").unwrap();
        let f = facts(&linked);
        // Open for reading, shared for reading only: it cannot be deleted meanwhile.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(linked.join(".env"))
            .unwrap();
        let removed = remove_worktree(&f);
        assert!(matches!(removed, Removed::Halfway(_)), "{removed:?}");
        drop(held);
        // Left as it was left: remora deleted nothing of it itself.
        assert!(linked.join(".env").exists());
        assert!(!run_git(&main, &["worktree", "list"]).contains("fix"));
    }

    /// A folder nobody may open (by this user), for as long as the guard lives. None
    /// when the system lets this user in anyway (root on Unix): nothing to test then.
    pub(crate) struct Shut(PathBuf);

    impl Shut {
        pub(crate) fn new(dir: &Path) -> Option<Shut> {
            #[cfg(windows)]
            {
                let user = std::env::var("USERNAME").unwrap();
                let out = std::process::Command::new("icacls")
                    .arg(dir)
                    .args(["/deny", &format!("{user}:(OI)(CI)(RD)")])
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{out:?}");
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o000)).unwrap();
            }
            let shut = Shut(dir.to_path_buf());
            std::fs::read_dir(dir).is_err().then_some(shut)
        }
    }

    impl Drop for Shut {
        fn drop(&mut self) {
            #[cfg(windows)]
            {
                let user = std::env::var("USERNAME").unwrap();
                let _ = std::process::Command::new("icacls")
                    .arg(&self.0)
                    .args(["/remove:d", &user])
                    .output();
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
            }
        }
    }

    #[test]
    fn files_git_is_told_not_to_look_at_are_against_it_unless_they_are_not_there() {
        let (_, linked) = real_repo("rm-unseen");
        // Edits git does not report: the status is clean, the edits would go.
        run_git(&linked, &["update-index", "--skip-worktree", "cart.txt"]);
        std::fs::write(linked.join("cart.txt"), "mine\n").unwrap();
        run_git(
            &linked,
            &["update-index", "--assume-unchanged", ".gitignore"],
        );
        std::fs::write(linked.join(".gitignore"), ".env\ntarget/\nmine/\n").unwrap();
        assert_eq!(run_git(&linked, &["status", "--porcelain"]), "");
        let against = facts(&linked).against;
        let said = against.join("\n");
        assert!(said.contains("told not to look at 2 files"), "{said}");
        assert!(
            said.contains("cart.txt") && said.contains(".gitignore"),
            "{said}"
        );
        // As a sparse checkout leaves it: marked, and not there. Nothing to lose.
        run_git(
            &linked,
            &["update-index", "--no-assume-unchanged", ".gitignore"],
        );
        run_git(&linked, &["checkout", "--", ".gitignore"]);
        std::fs::remove_file(linked.join("cart.txt")).unwrap();
        assert_eq!(facts(&linked).against, Vec::<String>::new());
    }

    #[test]
    fn a_folder_git_cannot_open_is_no_answer_and_the_walk_says_it_was_not_read() {
        let (_, linked) = real_repo("rm-shut");
        let locked = linked.join("notes");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("draft.txt"), "mine\n").unwrap();
        let Some(shut) = Shut::new(&locked) else {
            return;
        };
        // Git only warns and calls it clean; that is no answer.
        let e = removal_facts(&linked).unwrap_err();
        assert!(e.contains("warned"), "{e}");
        // The walk does not pass over it either.
        let sizes = std::sync::Mutex::new(Sizes::default());
        read_sizes(&linked, &[], &Default::default(), &sizes);
        let sizes = sizes.into_inner().unwrap();
        assert!(sizes.done && !sizes.clean(), "{sizes:?}");
        assert_eq!(sizes.unread, vec!["notes".to_string()]);
        drop(shut);
        assert!(locked.join("draft.txt").exists());
    }

    #[test]
    fn a_repository_of_its_own_or_a_submodule_inside_is_found_before_the_word() {
        let (main, linked) = real_repo("rm-repos");
        // A clone kept in an ignored folder: git would delete it without a word.
        let inner = linked.join("target").join("vendor").join("lib");
        std::fs::create_dir_all(&inner).unwrap();
        run_git(&inner, &["init", "-q"]);
        let f = facts(&linked);
        assert_eq!(f.against, Vec::<String>::new(), "git does not see it");
        assert_eq!(f.folders, vec!["target/".to_string()]);
        let sizes = std::sync::Mutex::new(Sizes::default());
        read_sizes(&linked, &f.folders, &Default::default(), &sizes);
        let sizes = sizes.into_inner().unwrap();
        assert_eq!(sizes.repos, vec!["target/vendor/lib".to_string()]);
        assert!(sizes.done && !sizes.clean());
        std::fs::remove_dir_all(linked.join("target")).unwrap();
        // A submodule that is checked out: in the plan, before git refuses.
        let lib = main.parent().unwrap().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        run_git(&lib, &["init", "-q", "-b", "main"]);
        std::fs::write(lib.join("a.txt"), "a\n").unwrap();
        run_git(&lib, &["add", "."]);
        run_git(&lib, &["commit", "-q", "-m", "lib"]);
        let from = lib.to_string_lossy().to_string();
        run_git(
            &linked,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                &from,
                "lib",
            ],
        );
        run_git(&linked, &["commit", "-q", "-m", "lib"]);
        let against = facts(&linked).against;
        assert!(
            against
                .iter()
                .any(|a| a.starts_with("submodule lib is checked out")),
            "{against:?}"
        );
    }

    #[test]
    fn whole_means_every_file_git_has_and_every_ignored_one_the_plan_named() {
        let (_, linked) = real_repo("rm-whole");
        std::fs::write(linked.join(".env"), "TOKEN=x\n").unwrap();
        let f = facts(&linked);
        assert!(whole(&f));
        std::fs::remove_file(linked.join(".env")).unwrap();
        assert!(!whole(&f), "an ignored file the plan named is gone");
        std::fs::write(linked.join(".env"), "TOKEN=x\n").unwrap();
        std::fs::remove_file(linked.join("cart.txt")).unwrap();
        assert!(!whole(&f), "a file git has is gone");
        // Refused and whole: nothing was removed. Git's own words.
        run_git(&linked, &["checkout", "--", "cart.txt"]);
        std::fs::write(linked.join("note.txt"), "mine\n").unwrap();
        let removed = remove_worktree(&f);
        assert!(
            matches!(removed, Removed::Refused(ref w) if w.contains("untracked")),
            "{removed:?}"
        );
        assert!(linked.join("note.txt").exists());
    }

    #[test]
    #[cfg(windows)]
    fn git_that_fails_on_its_own_entry_after_the_folder_went_says_it_is_gone() {
        use std::os::windows::fs::OpenOptionsExt;
        let (main, linked) = real_repo("rm-entry");
        let f = facts(&linked);
        // Another program holds git's own entry for it: git deletes the folder first,
        // then cannot delete the entry.
        let entry = main
            .join(".git")
            .join("worktrees")
            .join("fix")
            .join("gitdir");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&entry)
            .unwrap();
        let removed = remove_worktree(&f);
        drop(held);
        assert!(matches!(removed, Removed::Listed(_)), "{removed:?}");
        assert!(!linked.exists());
    }

    #[test]
    fn a_worktree_whose_folder_is_gone_blocks_no_other_removal() {
        let (main, linked) = real_repo("rm-ghost");
        let ghost = linked.parent().unwrap().join("ghost");
        let spelled = ghost.to_string_lossy().to_string();
        run_git(&main, &["worktree", "add", "-q", "-b", "ghost", &spelled]);
        // Moved away by hand: git still lists it.
        std::fs::rename(&ghost, main.parent().unwrap().join("moved")).unwrap();
        assert!(run_git(&main, &["worktree", "list"]).contains("ghost"));
        let f = facts(&linked);
        assert_eq!(f.against, Vec::<String>::new());
        // What is not there is judged by where it would be.
        assert_eq!(surely_within(&ghost, &linked), Some(false));
        assert_eq!(
            surely_within(&linked.join("gone").join("deeper"), &linked),
            Some(true)
        );
        assert_eq!(remove_worktree(&f), Removed::Done);
        // The ghost itself: git says its folder is gone.
        let e = removal_facts(&ghost).unwrap_err();
        assert!(e.contains("cannot be read"), "{e}");
    }

    #[test]
    fn a_walk_through_a_link_to_the_worktree_is_never_done() {
        let (_, linked) = real_repo("rm-walk-link");
        let alias = linked.parent().unwrap().join("alias");
        link_to(&linked, &alias);
        let sizes = std::sync::Mutex::new(Sizes::default());
        read_sizes(&alias, &[], &Default::default(), &sizes);
        let sizes = sizes.into_inner().unwrap();
        assert!(!sizes.done && !sizes.clean(), "{sizes:?}");
        // Nor a root that is no folder.
        let sizes = std::sync::Mutex::new(Sizes::default());
        read_sizes(&linked.join("cart.txt"), &[], &Default::default(), &sizes);
        assert!(!sizes.into_inner().unwrap().clean());
    }

    #[test]
    fn refused_is_said_only_for_a_refusal_with_the_folder_whole() {
        let said = || Some("cannot remove: it has untracked files".to_string());
        let judge = |code, whole: bool| judged(code, said(), Ok(true), Ok(true), || whole);
        // Git refused before it began: 128, and all is there.
        assert!(matches!(judge(Some(128), true), Removed::Refused(_)));
        // Git stopped while it emptied an ignored folder: 255; from the outside the
        // folder may look whole. Never "nothing was removed".
        assert!(matches!(judge(Some(255), true), Removed::Halfway(_)));
        // Killed, or no exit code at all: the same.
        assert!(matches!(judge(None, true), Removed::Halfway(_)));
        // A refusal with something missing is halfway too.
        assert!(matches!(judge(Some(128), false), Removed::Halfway(_)));
        // Gone and still listed; gone and not listed.
        assert!(matches!(
            judged(Some(255), said(), Ok(true), Ok(false), || true),
            Removed::Listed(_)
        ));
        assert_eq!(
            judged(Some(0), None, Ok(false), Ok(false), || true),
            Removed::Done
        );
        // What cannot be told is never a refusal.
        assert!(matches!(
            judged(Some(128), said(), Err("no".into()), Ok(true), || true),
            Removed::Halfway(_)
        ));
    }

    #[test]
    #[cfg(windows)]
    fn a_drive_that_is_not_connected_lies_outside_every_folder() {
        let (main, linked) = real_repo("rm-no-drive");
        let free = ('D'..='Z')
            .map(|c| format!("{c}:\\"))
            .find(|root| !Path::new(root).exists())
            .expect("a drive letter nothing uses");
        let gone = Path::new(&free).join("wt").join("fix");
        assert_eq!(listed_within(&gone, &linked), Some(false));
        assert_eq!(listed_within(&linked, &gone), Some(false));
        assert_eq!(listed_within(&gone, &gone), None);
        // What runs there now may be in it all the same, through a drive that was a
        // `subst` of it: that cannot be told (#175 A1).
        assert_eq!(surely_within(&gone, &linked), None);
        assert_eq!(surely_within(&linked, &gone), None);
        // A worktree git lists there blocks no other removal (#171 P1).
        let spelled = gone.to_string_lossy().replace('\\', "/");
        let admin = main.join(".git").join("worktrees").join("away");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(admin.join("gitdir"), format!("{spelled}/.git\n")).unwrap();
        std::fs::write(admin.join("HEAD"), "ref: refs/heads/away\n").unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        assert!(run_git(&main, &["worktree", "list"]).contains("away"));
        assert_eq!(facts(&linked).against, Vec::<String>::new());
    }

    /// A repository with one linked worktree, as git lays it out.
    pub(crate) fn repo(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(crate::test_dir()).join(name);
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

    #[test]
    fn a_merged_pull_request_says_how_far_its_deploy_got() {
        let rules = PrRules::parse(&json!({"deploys": [
            {"stage": "test", "workflow": "deploy-test.yaml"},
            {"stage": "live", "workflow": "release-live.yaml"}]}));
        assert_eq!(rules.deploys.len(), 2);
        assert!(rules
            .fields()
            .ends_with(",url,mergeCommit,mergedAt,baseRefName"));
        let v = json!({"number": 39, "state": "MERGED",
            "url": "https://github.com/owner/shop/pull/39",
            "mergeCommit": {"oid": "9b7c"}, "mergedAt": "2026-12-18T10:00:00Z"});
        let merged = Pr::from_gh(&v).unwrap();
        assert_eq!(merged.repo.as_deref(), Some("owner/shop"));
        assert_eq!(merged.merge_sha.as_deref(), Some("9b7c"));
        assert_eq!(merged.merged_at.as_deref(), Some("2026-12-18T10:00:00Z"));
        let pr = |deployed: Value, tested: Value| {
            Pr::from_short(&json!({"number": 39, "state": "merged",
                                   "deployed": deployed, "tested": tested}))
            .unwrap()
        };
        let none = pr(json!({"none": true}), Value::Null);
        assert_eq!(
            none.badge(),
            Badge {
                text: "#39 merged \u{b7} not deployed".into(),
                tone: Tone::Dim
            }
        );
        assert_eq!(none.short_badge().text, "#39 not deployed");
        let test = pr(json!({"on": "test", "unknown": "live"}), Value::Null);
        assert_eq!(test.badge().text, "#39 merged \u{b7} on test \u{b7} live ?");
        assert_eq!(test.short_badge().text, "#39 on test");
        let live = pr(json!({"on": "live", "last": true}), Value::Null);
        assert_eq!(
            live.badge(),
            Badge {
                text: "#39 merged \u{b7} on live".into(),
                tone: Tone::Good
            }
        );
        assert_eq!(
            live.short_badge(),
            Badge {
                text: "#39 on live".into(),
                tone: Tone::Good
            }
        );
        // "Not tested" asks for a person and comes first where room is short.
        let untried = pr(json!({"on": "live", "last": true}), json!(false));
        assert_eq!(
            untried.badge().text,
            "#39 merged \u{b7} on live \u{b7} not tested"
        );
        assert_eq!(
            untried.short_badge(),
            Badge {
                text: "#39 not tested".into(),
                tone: Tone::Wait
            }
        );
        // Not asked for, or not known yet: the badge is as before.
        assert_eq!(pr(Value::Null, Value::Null).badge().text, "#39 merged");
        assert_eq!(pr(json!({}), Value::Null).badge().text, "#39 merged");
        // An open pull request has no deploy words, whatever it carries.
        let open = Pr::from_short(&json!({"number": 40, "deployed": {"none": true}})).unwrap();
        assert_eq!(open.badge().text, "#40");
    }

    #[test]
    fn a_linked_thread_says_in_review_until_the_review_is_done() {
        let rules = PrRules::parse(&json!({"thread_line": "Review thread: ",
            "ready_label": "ready-for-merge"}));
        let green = json!([{"status": "COMPLETED", "conclusion": "SUCCESS"}]);
        let body = "Review thread: https://chat.example.com/t/24\n";
        let pr = |extra: Value| {
            let mut v = json!({"number": 24, "state": "OPEN", "isDraft": false,
                               "statusCheckRollup": green.clone(), "body": body});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            Pr::from_gh_by(&v, &rules).unwrap()
        };
        let open = pr(json!({}));
        assert_eq!(open.badge().text, "#24 checks pass \u{b7} in review");
        assert_eq!(open.badge().tone, Tone::Good, "a word, not a colour");
        assert_eq!(open.short_badge().text, "#24 in review");
        let draft = pr(json!({"isDraft": true}));
        assert_eq!(draft.badge().text, "#24 draft checks pass \u{b7} in review");
        // The label says the review is done: `reviewed`, not both.
        let done = pr(json!({"labels": [{"name": "ready-for-merge"}]}));
        assert_eq!(
            done.badge().text,
            "#24 checks pass \u{b7} reviewed \u{b7} merge: click"
        );
        // No thread linked, or no longer open: nothing claimed.
        let none = pr(json!({"body": "Fixes the header."}));
        assert_eq!(none.badge().text, "#24 checks pass");
        let merged = pr(json!({"state": "MERGED"}));
        assert!(!merged.badge().text.contains("in review"));
        assert!(!merged.short_badge().text.contains("in review"));
    }

    #[test]
    fn a_team_programs_review_state_says_whose_turn_it_is() {
        let pr = |v: Value| Pr::from_short(&v).unwrap();
        let review = |state, news| Some(TeamReview { state, news });
        let open = pr(json!({"number": 24, "checks": "passing",
            "thread": "https://chat.example.com/t/24"}));
        let full = |p: &Pr, r| p.badge_with(r).text;
        let short = |p: &Pr, r| p.short_badge_with(r).text;
        use ReviewState::*;
        assert_eq!(
            full(&open, review(Waiting, false)),
            "#24 checks pass \u{b7} in review"
        );
        assert_eq!(
            full(&open, review(Points, false)),
            "#24 checks pass \u{b7} review: points open"
        );
        assert_eq!(full(&open, review(Done, false)), "#24 checks pass");
        assert_eq!(
            full(&open, review(Unknown, false)),
            "#24 checks pass \u{b7} review ?"
        );
        // No program: part 1's word.
        assert_eq!(full(&open, None), "#24 checks pass \u{b7} in review");

        // A new question: the colour of news, never red, and gone once looked at.
        assert_eq!(open.badge_with(review(Asks, true)).tone, Tone::News);
        assert_eq!(open.badge_with(review(Asks, false)).tone, Tone::Good);
        assert_eq!(open.badge_with(review(Points, true)).tone, Tone::Good);
        let failing = pr(json!({"number": 24, "checks": "failing"}));
        assert_eq!(failing.badge_with(review(Asks, true)).tone, Tone::Bad);

        // Short: a question comes right after `conflict` and `changes asked`, before
        // failing checks; the other words come last, before `checks pass`.
        assert_eq!(short(&failing, review(Asks, false)), "#24 review asks you");
        assert_eq!(short(&failing, review(Points, false)), "#24 checks fail");
        assert_eq!(
            short(&open, review(Points, false)),
            "#24 review: points open"
        );
        let changes = pr(json!({"number": 24, "review": "changes"}));
        assert_eq!(short(&changes, review(Asks, false)), "#24 changes asked");
        let conflict = pr(json!({"number": 24, "conflict": true}));
        assert_eq!(short(&conflict, review(Asks, false)), "#24 conflict");
        let draft = pr(json!({"number": 24, "state": "draft"}));
        assert_eq!(short(&draft, review(Waiting, false)), "#24 draft");
        assert_eq!(short(&draft, review(Asks, false)), "#24 review asks you");

        // The label says reviewed: only a question to a person still shows.
        let ready = pr(json!({"number": 24, "checks": "passing", "ready": true,
            "auto_merge": true}));
        assert_eq!(
            full(&ready, review(Points, false)),
            "#24 checks pass \u{b7} reviewed \u{b7} auto-merge"
        );
        assert_eq!(
            full(&ready, review(Asks, false)),
            "#24 checks pass \u{b7} reviewed \u{b7} review asks you \u{b7} auto-merge"
        );
        assert_eq!(short(&ready, review(Asks, false)), "#24 review asks you");

        // Merged or closed: a review says nothing any more.
        let merged = pr(json!({"number": 24, "state": "merged"}));
        assert_eq!(full(&merged, review(Asks, true)), "#24 merged");
        assert_eq!(merged.badge_with(review(Asks, true)).tone, Tone::Dim);
    }

    #[test]
    fn a_repository_names_its_thread_line_ready_label_and_done_comment() {
        let rules = PrRules::parse(&json!({"thread_line": "Review thread: ",
            "ready_label": "ready-for-merge", "done_comment": "## Tried on test"}));
        let green = json!([{"status": "COMPLETED", "conclusion": "SUCCESS"}]);
        let pr = |extra: Value| {
            let mut v = json!({"number": 12, "state": "OPEN", "isDraft": false,
                               "statusCheckRollup": green.clone()});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            Pr::from_gh_by(&v, &rules).unwrap()
        };
        let body = "_by a bot_\nReview thread: https://chat.example.com/t/9\n\nFixes the header.";
        assert_eq!(
            pr(json!({"body": body})).thread.as_deref(),
            Some("https://chat.example.com/t/9")
        );
        // Only a plain https link with a host opens.
        for bad in [
            "Review thread: javascript:alert(1)",
            "Review thread: https:///x",
            "Review thread: http://chat.example.com/t/9",
            "Review thread: https://a b",
        ] {
            assert_eq!(pr(json!({"body": bad})).thread, None, "{bad}");
        }
        // Without the rule, no thread even with the line.
        let v = json!({"number": 12, "state": "OPEN", "body": body});
        assert_eq!(Pr::from_gh(&v).unwrap().thread, None);

        let labelled = json!({"labels": [{"name": "bug"}, {"name": "ready-for-merge"}]});
        let p = pr(labelled.clone());
        assert!(p.ready == Some(true) && p.needs_merge_click());
        assert_eq!(
            p.badge(),
            Badge {
                text: "#12 checks pass \u{b7} reviewed \u{b7} merge: click".into(),
                tone: Tone::Wait,
            }
        );
        assert_eq!(p.short_badge().text, "#12 merge: click");
        let mut on = labelled.clone();
        on["autoMergeRequest"] = json!({"mergeMethod": "SQUASH"});
        assert_eq!(
            pr(on.clone()).badge().text,
            "#12 checks pass \u{b7} reviewed \u{b7} auto-merge"
        );
        assert_eq!(pr(on).short_badge().text, "#12 auto-merge");
        // Not green, a conflict or a draft: no click to offer yet.
        let mut red = labelled.clone();
        red["statusCheckRollup"] = json!([{"status": "COMPLETED", "conclusion": "FAILURE"}]);
        assert!(!pr(red).needs_merge_click());
        let mut draft = labelled.clone();
        draft["isDraft"] = json!(true);
        assert!(!pr(draft).needs_merge_click());
        assert_eq!(pr(json!({"labels": [{"name": "bug"}]})).ready, Some(false));

        // The done comment counts once merged.
        let comments =
            |b: &str| json!({"state": "MERGED", "comments": [{"body": "nice"}, {"body": b}]});
        assert_eq!(
            pr(comments("## Tried on test\nall good")).tested,
            Some(true)
        );
        let untried = pr(comments("later"));
        assert_eq!(untried.tested, Some(false));
        assert_eq!(
            untried.badge(),
            Badge {
                text: "#12 merged \u{b7} not tested".into(),
                tone: Tone::Wait
            }
        );
        assert_eq!(untried.short_badge().text, "#12 not tested");
        assert_eq!(
            pr(json!({"comments": []})).tested,
            None,
            "open: not asked yet"
        );
        assert_eq!(
            PrRules::read(Path::new("/no/such/folder")),
            PrRules::default()
        );
    }

    fn all_green_again() -> Value {
        json!({"statusCheckRollup": [{"status": "COMPLETED", "conclusion": "SUCCESS"}],
               "reviewDecision": "APPROVED"})
    }

    #[test]
    fn a_repository_has_one_name_from_all_its_worktrees() {
        let root = std::env::temp_dir().join(format!("remora-names-{}", std::process::id()));
        // The repository's folder, and the name it should give.
        for (common, name) in [
            ("a/shop/.git", "shop"),
            ("b/shop.git", "shop"),
            ("c/shop/.bare", "shop"),
        ] {
            let common = root.join(common);
            for tree in ["zeta", "alpha"] {
                let own = common.join("worktrees").join(tree);
                let dir = common.parent().unwrap().join(format!("wt-{tree}"));
                std::fs::create_dir_all(&own).unwrap();
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(own.join("gitdir"), dir.join(".git").display().to_string()).unwrap();
                std::fs::write(dir.join(".git"), format!("gitdir: {}", own.display())).unwrap();
                assert_eq!(
                    repository_name(&dir).as_deref(),
                    Some(name),
                    "{common:?} {tree}"
                );
                // The same with the relative path git writes when told to.
                let folder = common.file_name().unwrap().to_str().unwrap();
                let relative = format!("gitdir: ../{folder}/worktrees/{tree}");
                std::fs::write(dir.join(".git"), relative).unwrap();
                assert_eq!(
                    repository_name(&dir).as_deref(),
                    Some(name),
                    "{common:?} {tree}, relative"
                );
            }
        }
        assert_eq!(
            repository_name(&root.join("a/shop")).as_deref(),
            Some("shop")
        );
        assert_eq!(repository_name(&root), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_script_gets_the_pull_request_as_fields() {
        let run =
            |status: &str, conclusion: &str| json!({"status": status, "conclusion": conclusion});
        let gh = json!({
            "number": 12, "state": "OPEN", "isDraft": false,
            "statusCheckRollup": [run("COMPLETED", "SUCCESS"), run("COMPLETED", "SKIPPED"),
                                  run("IN_PROGRESS", ""), run("COMPLETED", "FAILURE"),
                                  {"state": "SUCCESS"}],
            "reviewDecision": "CHANGES_REQUESTED", "mergeable": "CONFLICTING",
            "baseRefName": "feat/cart",
            "url": "https://code.example.com/owner/shop/pull/12",
        });
        let pr = Pr::from_gh(&gh).unwrap();
        // Every check is counted once, under the outcome that gave the one word.
        assert_eq!(
            pr.counts,
            CheckCounts {
                passed: 3,
                failed: 1,
                pending: 1
            }
        );
        assert_eq!(pr.checks, "failing");
        assert_eq!(pr.base.as_deref(), Some("feat/cart"));
        // Nobody asked for the comments, so there is no number: not 0.
        assert_eq!(pr.comments, None);
        assert_eq!(
            pr.to_json(None),
            json!({
                "number": 12, "state": "open", "checks": "failing",
                "counts": {"passed": 3, "failed": 1, "pending": 1},
                "review": "changes", "conflict": true, "auto_merge": false,
                "repo": "owner/shop", "url": "https://code.example.com/owner/shop/pull/12",
                "base": "feat/cart",
            })
        );

        // Not known is left out, not false: GitHub still works out whether it conflicts, and
        // without a label in the rules nobody asked whether it is ready.
        let conflict = |mergeable: &str| {
            let mut v = gh.clone();
            v["mergeable"] = json!(mergeable);
            Pr::from_gh(&v)
                .unwrap()
                .to_json(None)
                .get("conflict")
                .cloned()
        };
        assert_eq!(conflict("UNKNOWN"), None);
        assert_eq!(conflict("MERGEABLE"), Some(json!(false)));
        let labelled = PrRules {
            ready_label: Some("ready-for-merge".into()),
            ..PrRules::default()
        };
        let mut with_labels = gh.clone();
        with_labels["labels"] = json!([]);
        let pr = Pr::from_gh_by(&with_labels, &labelled).unwrap();
        assert_eq!(pr.to_json(None)["ready"], false);

        // The comments are counted where the repository's rules read them anyway.
        let rules = PrRules {
            done_comment: Some("## Tested".into()),
            ..PrRules::default()
        };
        assert!(rules.fields().contains(",comments"));
        assert!(rules.fields().contains("baseRefName"));
        assert!(!PrRules::default().fields().contains("comments"));
        let mut with_comments = gh.clone();
        with_comments["comments"] = json!([{"body": "one"}, {"body": "two"}]);
        let pr = Pr::from_gh_by(&with_comments, &rules).unwrap();
        assert_eq!(pr.to_json(None)["comments"], 2);

        // Whose turn it is comes from a team program, and only while the review is open.
        let asks = Some(TeamReview {
            state: ReviewState::Asks,
            news: true,
        });
        assert_eq!(pr.to_json(asks)["turn"], "asks");
        let merged = Pr::from_short(&json!({"number": 7, "state": "merged"})).unwrap();
        assert!(merged.to_json(asks).get("turn").is_none());
        assert!(merged.to_json(None).get("base").is_none());

        // A scenario states the same in remora's short form.
        let short = Pr::from_short(&json!({"number": 8, "base": "feat/cart", "comments": 4,
                                           "counts": {"passed": 2, "pending": 1}}))
        .unwrap();
        assert_eq!(
            (short.base.as_deref(), short.comments, short.counts.passed),
            (Some("feat/cart"), Some(4), 2)
        );
        assert_eq!(
            short.to_json(None)["counts"],
            json!({"passed": 2, "failed": 0, "pending": 1})
        );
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

    #[test]
    fn a_worktree_says_what_it_holds_that_is_nowhere_else() {
        use crate::update::tests::{commit, repos};
        let (up, clone) = repos("git-unfinished");
        assert_eq!(unfinished(&clone, false), None, "as cloned");
        std::fs::write(clone.join("new.txt"), "x").unwrap();
        std::fs::write(clone.join("file.txt"), "changed").unwrap();
        assert_eq!(unfinished(&clone, false).as_deref(), Some("2 uncommitted"));
        commit(&clone, "local");
        assert_eq!(
            unfinished(&clone, false).as_deref(),
            Some("1 uncommitted \u{b7} 1 unpushed")
        );
        // Squash-merged: its commits are on no remote, and that is fine.
        assert_eq!(unfinished(&clone, true).as_deref(), Some("1 uncommitted"));
        std::fs::remove_file(clone.join("new.txt")).unwrap();
        assert_eq!(unfinished(&clone, true), None);
        // No remote at all: nothing to push to.
        commit(&up, "second");
        assert_eq!(unfinished(&up, false), None);
        // git cannot say: nothing keeps the tile.
        assert_eq!(unfinished(&up.join("gone"), false), None);
    }
}
