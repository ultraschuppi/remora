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
    let mut gh = std::process::Command::new("gh");
    gh.args(["pr", "view", "--json"])
        .arg(rules.fields())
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
        let mut pr = Pr::from_gh_by(&value, &rules);
        if let Some(pr) = pr.as_mut().filter(|pr| pr.state == "merged") {
            pr.deployed = deployed_of(dir, &value, &rules);
        }
        return Some(pr);
    }
    let said = String::from_utf8_lossy(&out.stderr).to_lowercase();
    said.contains("no pull requests found").then_some(None)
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
        let mut gh = std::process::Command::new("gh");
        gh.args(["api", "--hostname", &host, path])
            .current_dir(dir)
            .env("GH_PROMPT_DISABLED", "1")
            .stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            gh.creation_flags(0x0800_0000);
        }
        match gh.output() {
            Ok(out) if out.status.success() => serde_json::from_slice(&out.stdout)
                .map(Api::Json)
                .unwrap_or(Api::Failed),
            Ok(out) if String::from_utf8_lossy(&out.stderr).contains("HTTP 404") => Api::NotFound,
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

/// What a worktree holds that is nowhere else, in words for its tile: `3 uncommitted`,
/// `2 unpushed`, or both. Unpushed commits count only while `merged` is false: a pull
/// request that was squash-merged leaves its commits on no remote. None when there is
/// nothing, and when git cannot say (an error, a folder gone): a failed check must not
/// keep a tile for ever.
pub fn unfinished(dir: &Path, merged: bool) -> Option<String> {
    let run = |args: &[&str]| -> Option<String> {
        let mut git = std::process::Command::new("git");
        git.arg("-C").arg(dir).args(args);
        git.env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            git.creation_flags(0x0800_0000);
        }
        let out = git.output().ok().filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).to_string())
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
    let quiet = |args: &[&str]| {
        let mut git = std::process::Command::new("git");
        git.arg("-C").arg(dir).args(args);
        // Never wait for someone to type a password.
        git.env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            git.creation_flags(0x0800_0000);
        }
        git.output()
    };
    let named = quiet(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|r| r.starts_with("origin/"));
    let found = named.or_else(|| {
        ["origin/main", "origin/master"]
            .into_iter()
            .find(|r| {
                quiet(&["rev-parse", "--verify", "--quiet", r]).is_ok_and(|o| o.status.success())
            })
            .map(str::to_string)
    });
    let Some(full) = found else {
        return Err(
            "origin has no main branch here: no origin/HEAD, origin/main or origin/master".into(),
        );
    };
    let branch = full.trim_start_matches("origin/");
    let out = quiet(&["fetch", "--quiet", "origin", branch])
        .map_err(|e| format!("git could not be started: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        let last = said
            .lines()
            .last()
            .unwrap_or("")
            .trim_start_matches("fatal: ");
        return Err(format!("could not fetch {full}: {last}"));
    }
    Ok(full)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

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
