//! Removing one worktree on request (#170, decision 103). remora never removes a
//! worktree on its own judgment: only when the user asks, after a plan and the typed
//! word, and only when a fresh check right before the call still says what the plan
//! said. Git does the removing, never with `--force`; remora deletes nothing itself and
//! no branch. When in doubt, it refuses.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::Hub;
use crate::board::RemovalView;
use crate::git::{self, Facts, Removed, Sizes};

/// The word the user types to remove a worktree.
pub const WORD: &str = "remove";

/// How many ignored files and folders the window's plan names; it says how many more
/// there are. `ctl` names all.
const FILES_SHOWN: usize = 10;
const FOLDERS_SHOWN: usize = 8;

/// A plan to remove one worktree: what git says, what remora knows against it, and what
/// the user should know before saying yes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub dir: PathBuf,
    /// None when git could not answer; `against` says why.
    pub facts: Option<Facts>,
    /// Reasons it cannot go now: git's and remora's.
    pub against: Vec<String>,
    /// What the user should know that loses nothing: an open pull request.
    pub points: Vec<String>,
}

impl Plan {
    /// Whether git and remora have nothing against it. The word also waits for the walk
    /// through what it holds (`Sizes::clean`).
    pub fn can_go(&self) -> bool {
        self.facts.is_some() && self.against.is_empty()
    }

    /// What a yes is given to: all git said, which folder, which commit and branch, and
    /// every ignored file, folder and link by name. Another id is another plan.
    pub fn id(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match &self.facts {
            Some(f) => f.hash(&mut h),
            None => self.dir.hash(&mut h),
        }
        self.can_go().hash(&mut h);
        format!("{:08x}", h.finish() as u32)
    }
}

/// Why a removal did not happen.
#[derive(Debug)]
enum Refusal {
    /// The fresh check says something else than the plan the user said yes to.
    Changed(Box<Plan>),
    /// It could not be done, or git stopped: what to tell the user.
    Failed(String),
}

/// The plan the window has open, and what is done with it.
pub(super) struct Removal {
    /// Which opening of a plan this is: a worker of an older one writes nothing.
    gen: u64,
    key: String,
    dir: PathBuf,
    step: Step,
    /// Stops the walk through what it holds when the plan closes.
    stop: Arc<AtomicBool>,
    sizes: Arc<Mutex<Sizes>>,
    /// When that walk began: the plan says for how long it reads.
    walked: std::time::Instant,
    /// Said once above the plan: why it is another plan than before.
    note: Option<String>,
    /// Counts the plans put in place: the window shows a new one from its top.
    serial: u64,
    /// False once the user closed it while git removes: the outcome is still said.
    shown: bool,
}

enum Step {
    Checking,
    Planned(Box<Plan>),
    Removing,
}

/// The reason against when `place` is in `dir` (`inside`), or when that cannot be told
/// (`unknown`): a plan never says more than remora knows. None when it is elsewhere.
fn where_is(place: &Path, dir: &Path, inside: String, unknown: String) -> Option<String> {
    match git::surely_within(place, dir) {
        Some(false) => None,
        Some(true) => Some(inside),
        None => Some(unknown),
    }
}

/// What Claude Code's sessions say against removing `dir`: `found` from their files,
/// `running` what runs now. A file whose pid is no Claude Code any more says nothing; one
/// whose pid runs with arguments that cannot be read cannot be told (#171 P2).
fn claude_reasons(
    dir: &Path,
    found: &[(u32, Option<PathBuf>)],
    running: &crate::hooks::Running,
) -> Vec<String> {
    let mut against = Vec::new();
    for (pid, cwd) in found {
        let (inside, unknown) = if running.claude.contains(pid) {
            (
                format!("Claude Code runs in it, pid {pid}"),
                format!("whether Claude Code (pid {pid}) runs in it cannot be told"),
            )
        } else if running.unsure.contains(pid) {
            let unsure = format!(
                "whether pid {pid}, named by a Claude Code session, is Claude Code cannot be \
                 told: its arguments cannot be read"
            );
            (unsure.clone(), unsure)
        } else {
            continue;
        };
        match cwd {
            Some(cwd) => against.extend(where_is(cwd, dir, inside, unknown)),
            None => against.push(format!(
                "pid {pid} runs, and its Claude Code session file names no folder"
            )),
        }
    }
    against
}

/// Claude Code's sessions as read once: where each runs, and which processes run now.
/// None where they are not looked at (tests).
pub(super) type ClaudeSessions =
    Option<Result<(Vec<(u32, Option<PathBuf>)>, crate::hooks::Running), String>>;

impl Hub {
    /// The plan to remove the worktree at `dir`, read now. Slow: git runs.
    pub fn removal_plan(&self, dir: &Path) -> Plan {
        self.plan_with(dir, false)
    }

    /// Reads Claude Code's sessions and the processes that run now.
    pub(super) fn claude_sessions(&self) -> ClaudeSessions {
        let sessions = self.agent_sessions.lock().unwrap().clone()?;
        Some(
            crate::hooks::claude_folders(&sessions)
                .and_then(|found| Ok((found, crate::hooks::claude_pids()?))),
        )
    }

    /// The same; `mine` while this very removal holds the folder (its fresh check).
    fn plan_with(&self, dir: &Path, mine: bool) -> Plan {
        let (facts, against) = match git::removal_facts(dir) {
            Ok(f) => {
                let against = f.against.clone();
                (Some(f), against)
            }
            Err(e) => (None, vec![format!("git could not say: {e}")]),
        };
        let mut plan = Plan {
            dir: dir.to_path_buf(),
            facts,
            against,
            points: Vec::new(),
        };
        let claude = self.claude_sessions();
        self.add_reasons(&mut plan, self.home.as_deref(), mine, &claude);
        plan
    }

    /// What remora knows against the plan, or that the user should know: where it
    /// started (`home`), terminals and agents in it, a worktree still made or removed.
    /// A place that cannot be resolved counts as in it.
    pub(super) fn add_reasons(
        &self,
        plan: &mut Plan,
        home: Option<&Path>,
        mine: bool,
        claude: &ClaudeSessions,
    ) {
        let dir = plan.dir.clone();
        let dir = dir.as_path();
        let (against, points) = (&mut plan.against, &mut plan.points);
        if let Some(home) = home {
            against.extend(where_is(
                home,
                dir,
                "remora started in it".into(),
                format!(
                    "whether remora started in it cannot be told ({})",
                    home.display()
                ),
            ));
        }
        // Copied first: the disk is never read while these are locked.
        let making = self.making.lock().unwrap().clone();
        let unmade = self.unmade.lock().unwrap().clone();
        for made in &making {
            // One that could not be made keeps its tile, with why: what git started may
            // still be at work there.
            let (inside, unknown) = match unmade.contains(made) {
                true => (
                    "it could not be made, and its tile is still open: close that first".into(),
                    format!(
                        "whether {}, which could not be made, is in it cannot be told",
                        made.display()
                    ),
                ),
                false => (
                    "it is still being made".into(),
                    format!(
                        "whether {} is being made in it cannot be told",
                        made.display()
                    ),
                ),
            };
            against.extend(where_is(made, dir, inside, unknown));
        }
        if !mine && self.being_removed(dir) {
            against.push("it is being removed".into());
        }
        let mut open = Vec::new();
        for s in self.list() {
            let key = PathBuf::from(s.group().key);
            let places = [s.dir(), s.start_dir.clone(), Some(key)];
            let found: Vec<Option<bool>> = places
                .iter()
                .flatten()
                .map(|p| git::surely_within(p, dir))
                .collect();
            let live = !s.dormant && !s.dismissed();
            if found.contains(&Some(true)) {
                if let Some(pid) = s.outside() {
                    against.push(format!("agent runs outside remora, pid {pid}"));
                }
                if live {
                    open.push(s.title());
                }
                if let Some(pr) = s.pr().filter(|p| p.state == "open" || p.state == "draft") {
                    let said = format!(
                        "pull request #{} is open: it and its branch stay",
                        pr.number
                    );
                    if !points.contains(&said) {
                        points.push(said);
                    }
                }
            } else if live && found.contains(&None) {
                against.push(format!("where terminal {} works cannot be told", s.title()));
            }
        }
        match open.len() {
            0 => {}
            1 => against.push(format!("a terminal is open in it: {}", open[0])),
            n => against.push(format!("{n} terminals are open in it: {}", open.join(", "))),
        }
        // Claude Code wherever it runs, by the file it keeps for each session (#171 M5),
        // when that pid still is Claude Code (N5).
        match claude {
            None => {}
            Some(Err(e)) => against.push(format!("Claude Code's sessions cannot be told: {e}")),
            Some(Ok((found, running))) => against.extend(claude_reasons(dir, found, running)),
        }
        against.dedup();
    }

    /// Whether a removal holds the folder `dir` is in: no terminal starts there.
    pub(super) fn being_removed(&self, dir: &Path) -> bool {
        let real = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let held = self.removing.lock().unwrap().clone();
        held.iter().any(|d| real.starts_with(d))
    }

    /// The folder of a removal that runs now, if any: a restart waits for it.
    pub fn removal_running(&self) -> Option<PathBuf> {
        self.removing.lock().unwrap().first().cloned()
    }

    /// Opens a plan to remove the worktree at `dir` (`D` on the board): git is read on a
    /// worker, then what it holds, while the plan is open.
    pub fn open_removal(self: &Arc<Self>, dir: &Path, key: &str) -> Result<(), String> {
        let mut held = self.removal.lock().unwrap();
        if let Some(r) = held.as_ref().filter(|r| matches!(r.step, Step::Removing)) {
            return Err(format!(
                "one at a time: {} is being removed",
                r.dir.display()
            ));
        }
        if let Some(old) = held.take() {
            old.stop.store(true, Ordering::Relaxed);
        }
        let gen = self.removal_gen.fetch_add(1, Ordering::Relaxed) + 1;
        *held = Some(Removal {
            gen,
            key: key.to_string(),
            dir: dir.to_path_buf(),
            step: Step::Checking,
            stop: Arc::new(AtomicBool::new(false)),
            sizes: Arc::new(Mutex::new(Sizes::default())),
            walked: std::time::Instant::now(),
            note: None,
            serial: 0,
            shown: true,
        });
        drop(held);
        // A scenario's plan: as stated, sizes and all, and no git.
        // By the folder as the file system has it: the board's key is resolved, the
        // scenario's folder written (on macOS `/home` is a link).
        let staged = self
            .staged_removals
            .lock()
            .unwrap()
            .get(&super::real(dir))
            .cloned();
        if let Some((plan, sizes)) = staged {
            let mut held = self.removal.lock().unwrap();
            if let Some(r) = held.as_mut() {
                r.step = Step::Planned(Box::new(plan));
                r.serial += 1;
                r.stop.store(true, Ordering::Relaxed);
                r.sizes = Arc::new(Mutex::new(sizes));
            }
            return Ok(());
        }
        let hub = self.clone();
        let dir = dir.to_path_buf();
        std::thread::spawn(move || {
            let plan = hub.removal_plan(&dir);
            hub.planned(gen, plan, None);
        });
        Ok(())
    }

    /// A plan a scenario states for a worktree, used when its plan opens (`removal`).
    pub fn stage_removal(&self, plan: Plan, sizes: Sizes) {
        let dir = super::real(&plan.dir);
        self.staged_removals
            .lock()
            .unwrap()
            .insert(dir, (plan, sizes));
    }

    /// Puts a plan in place of whatever was read for the open removal `gen`, and starts
    /// the walk through what it holds.
    fn planned(self: &Arc<Self>, gen: u64, plan: Plan, note: Option<String>) {
        let mut held = self.removal.lock().unwrap();
        let Some(r) = held.as_mut().filter(|r| r.gen == gen) else {
            return;
        };
        // The folder git names, never the link it may have been reached by (#171 N1).
        let folders = plan
            .facts
            .as_ref()
            .map(|f| (PathBuf::from(&f.spelled), f.folders.clone()));
        r.step = Step::Planned(Box::new(plan));
        r.note = note;
        r.serial += 1;
        // A new walk for each plan: its folders may be others.
        r.stop.store(true, Ordering::Relaxed);
        r.stop = Arc::new(AtomicBool::new(false));
        r.sizes = Arc::new(Mutex::new(Sizes::default()));
        r.walked = std::time::Instant::now();
        if let Some((dir, folders)) = folders {
            let (stop, sizes) = (r.stop.clone(), r.sizes.clone());
            let hub = Arc::downgrade(self);
            std::thread::spawn(move || {
                git::read_sizes(&dir, &folders, &stop, &sizes);
                if let Some(hub) = hub.upgrade() {
                    hub.wake();
                }
            });
        }
        drop(held);
        self.wake();
    }

    /// Closes the plan (Escape). While git removes, only the view goes; the outcome is
    /// still said.
    pub fn close_removal(&self) {
        let mut held = self.removal.lock().unwrap();
        match held.as_mut() {
            Some(r) if matches!(r.step, Step::Removing) => r.shown = false,
            Some(r) => {
                r.stop.store(true, Ordering::Relaxed);
                *held = None;
            }
            None => {}
        }
    }

    /// The user typed `word` and Enter. Anything but the word removes nothing. The word
    /// removes the worktree of the plan shown, once all it holds is read, if a fresh
    /// check says the same; else the fresh plan is shown, with a note.
    pub fn confirm_removal(self: &Arc<Self>, word: &str) -> Result<(), String> {
        if word.trim() != WORD {
            return Err(format!("type {WORD}, then enter: nothing was removed"));
        }
        let mut held = self.removal.lock().unwrap();
        let r = held.as_mut().ok_or("no plan is open")?;
        let walked = r.sizes.lock().unwrap().clone();
        let id = match &r.step {
            Step::Planned(plan) if plan.can_go() && walked.clean() => plan.id(),
            Step::Planned(plan) if plan.can_go() && !walked.done => {
                return Err("the word works once all it holds is read".into())
            }
            Step::Planned(_) => return Err("it cannot go: see what is against it".into()),
            Step::Checking => return Err("the plan is still being read".into()),
            Step::Removing => return Err("it is being removed".into()),
        };
        r.step = Step::Removing;
        r.note = None;
        let (gen, dir) = (r.gen, r.dir.clone());
        drop(held);
        let hub = self.clone();
        std::thread::spawn(move || {
            let outcome = hub.carry_out(&dir, &id);
            let said = match outcome {
                Err(Refusal::Changed(fresh)) => {
                    let note = "something changed since the plan was shown: this is the new one";
                    return hub.planned(gen, *fresh, Some(note.into()));
                }
                Ok(said) | Err(Refusal::Failed(said)) => said,
            };
            let mut held = hub.removal.lock().unwrap();
            if held.as_ref().is_some_and(|r| r.gen == gen) {
                if let Some(r) = held.take() {
                    r.stop.store(true, Ordering::Relaxed);
                }
            }
            drop(held);
            *hub.removal_said.lock().unwrap() = Some(said);
            hub.wake();
        });
        Ok(())
    }

    /// What the last removal came to, once: for the window's bottom line.
    pub fn take_removal_said(&self) -> Option<String> {
        self.removal_said.lock().unwrap().take()
    }

    /// Whether a plan is open in the window (or a removal it started still runs).
    pub fn removal_open(&self) -> bool {
        self.removal
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|r| r.shown)
    }

    /// What the window shows of the open plan.
    pub fn removal_view(&self) -> Option<RemovalView> {
        let held = self.removal.lock().unwrap();
        let r = held.as_ref().filter(|r| r.shown)?;
        let mut lines = Vec::new();
        if let Some(note) = &r.note {
            lines.push((note.clone(), true));
        }
        let (ready, busy) = match &r.step {
            Step::Checking => {
                lines.push((r.dir.display().to_string(), false));
                (false, Some(("reading what git says".to_string(), 0)))
            }
            Step::Planned(plan) => {
                let sizes = r.sizes.lock().unwrap().clone();
                let reading = !r.stop.load(Ordering::Relaxed) && !sizes.done;
                // Every name: the box scrolls, and no name is guessed to matter less.
                lines.extend(plan_lines(plan, &sizes, reading, true));
                // The word waits for the walk: a repository of its own may be inside.
                let busy = (plan.can_go() && !sizes.done).then(|| {
                    let ms = r.walked.elapsed().as_millis() as u64;
                    ("reading what it holds".to_string(), ms)
                });
                (plan.can_go() && sizes.clean(), busy)
            }
            Step::Removing => {
                lines.push((r.dir.display().to_string(), false));
                let step = self
                    .list()
                    .iter()
                    .filter(|s| s.dormant && s.start_dir.as_deref() == Some(r.dir.as_path()))
                    .find_map(|s| s.making());
                (false, Some(step.unwrap_or(("removing".into(), 0))))
            }
        };
        Some(RemovalView {
            key: r.key.clone(),
            name: r
                .dir
                .file_name()
                .map_or(String::new(), |n| n.to_string_lossy().to_string()),
            lines,
            ready,
            removing: matches!(r.step, Step::Removing),
            serial: r.serial,
            busy,
        })
    }

    /// `remora ctl remove-worktree PATH`: the plan as it is now, everything it holds
    /// read, every file and folder named; its id for the confirm, and whether it can go.
    pub fn removal_plan_for_ctl(&self, dir: &Path) -> (Plan, Vec<(String, bool)>, bool) {
        let plan = self.removal_plan(dir);
        let sizes = Mutex::new(Sizes::default());
        if let Some(f) = &plan.facts {
            let root = Path::new(&f.spelled);
            git::read_sizes(root, &f.folders, &AtomicBool::new(false), &sizes);
        }
        let sizes = sizes.into_inner().unwrap();
        let lines = plan_lines(&plan, &sizes, false, true);
        let can_go = plan.can_go() && sizes.clean();
        (plan, lines, can_go)
    }

    /// `remora ctl remove-worktree PATH --confirm remove --plan ID`: removes it if the
    /// plan with that id is still the plan. What happened, or why not.
    pub fn remove_for_ctl(&self, dir: &Path, word: &str, id: &str) -> Result<String, String> {
        if word.trim() != WORD {
            return Err(format!("--confirm {WORD} removes it: nothing was removed"));
        }
        match self.carry_out(dir, id) {
            Ok(said) => Ok(said),
            Err(Refusal::Failed(e)) => Err(e),
            Err(Refusal::Changed(_)) => {
                // As the plan is now, all of it read.
                let (now, lines, can_go) = self.removal_plan_for_ctl(dir);
                let text: Vec<String> = lines.into_iter().map(|(l, _)| l).collect();
                let next = match can_go {
                    true => format!(
                        "plan {id} is not what it is now; nothing was removed. The plan now"
                    ),
                    false => "it cannot go now; nothing was removed".to_string(),
                };
                Err(format!(
                    "{next}:\n\n{}\n\nplan {}",
                    text.join("\n"),
                    now.id()
                ))
            }
        }
    }

    /// Removes the worktree at `dir` if a fresh check says it can go and gives the plan
    /// the user said yes to (`id`). Holds the folder meanwhile: nothing starts there,
    /// and no other removal takes it. Its tiles say what happens, with the time.
    fn carry_out(&self, dir: &Path, id: &str) -> Result<String, Refusal> {
        let real = dir
            .canonicalize()
            .map_err(|e| Refusal::Failed(format!("{} cannot be read: {e}", dir.display())))?;
        {
            // A terminal that passed its check before this is in the list by now: the
            // check below sees it (#171 S7).
            let _gate = self.spawn_gate.write().unwrap();
            let mut removing = self.removing.lock().unwrap();
            if removing
                .iter()
                .any(|d| real.starts_with(d) || d.starts_with(&real))
            {
                return Err(Refusal::Failed("it is being removed already".into()));
            }
            removing.push(real.clone());
            *self.removing_since.lock().unwrap() = Some(self.clock.now());
        }
        let tiles: Vec<_> = self
            .list()
            .into_iter()
            .filter(|s| {
                s.dormant
                    && s.start_dir
                        .as_deref()
                        .is_some_and(|d| git::surely_within(d, &real) == Some(true))
            })
            .collect();
        let step = |s: Option<&str>| {
            for t in &tiles {
                t.set_making(s);
            }
            self.wake();
        };
        step(Some("checking again"));
        let release = || {
            step(None);
            let mut removing = self.removing.lock().unwrap();
            removing.retain(|d| *d != real);
            if removing.is_empty() {
                *self.removing_since.lock().unwrap() = None;
            }
        };
        let fresh = self.plan_with(dir, true);
        let facts = match (&fresh.facts, fresh.can_go() && fresh.id() == id) {
            (Some(f), true) => f.clone(),
            _ => {
                release();
                return Err(Refusal::Changed(Box::new(fresh)));
            }
        };
        // All it holds once more: a repository of its own may have come since.
        let walked = Mutex::new(Sizes::default());
        let root = Path::new(&facts.spelled);
        git::read_sizes(root, &facts.folders, &AtomicBool::new(false), &walked);
        if !walked.into_inner().unwrap().clean() {
            release();
            return Err(Refusal::Changed(Box::new(fresh)));
        }
        // `making` keeps the time from the first step on.
        step(Some("removing"));
        let removed = git::remove_worktree(&facts);
        release();
        let shown = git::shown(&facts.spelled);
        let reason = |why: Option<String>| why.map(|w| format!(" ({w})")).unwrap_or_default();
        match removed {
            Removed::Done => {
                for t in &tiles {
                    self.close(t);
                }
                self.forget_listed(&facts.spelled);
                Ok(match &facts.branch {
                    Some(b) => format!("removed {shown}; its branch {b} stays"),
                    None => format!("removed {shown}"),
                })
            }
            Removed::Refused(why) => Err(Refusal::Failed(format!(
                "git refused, nothing was removed: {why}"
            ))),
            Removed::Listed(why) => Err(Refusal::Failed(format!(
                "{shown} is gone, but git still lists it{}: git worktree prune tidies that up",
                reason(why)
            ))),
            Removed::Halfway(why) => {
                let root = Path::new(&facts.spelled);
                let links: Vec<&String> = facts
                    .links
                    .iter()
                    .filter(|l| std::fs::symlink_metadata(root.join(l)).is_ok())
                    .collect();
                let at = match links.first() {
                    Some(link) => format!(", at the link {link}"),
                    None => String::new(),
                };
                Err(Refusal::Failed(format!(
                    "git stopped halfway{at}{}: {shown} is still there in part, and remora \
                     deletes none of it",
                    reason(why)
                )))
            }
        }
    }
}

/// The plan in lines, for the window and for `ctl`: the text, and whether it is against
/// removing. `reading` while what it holds is still read; `all` names every file and
/// folder (`ctl`), else a few and how many more.
pub fn plan_lines(plan: &Plan, sizes: &Sizes, reading: bool, all: bool) -> Vec<(String, bool)> {
    // The folder that goes, as git names it, not the link it may have been reached by.
    let folder = match &plan.facts {
        Some(f) => git::shown(&f.spelled),
        None => plan.dir.display().to_string(),
    };
    let mut lines = vec![(folder, false)];
    let at_least = if sizes.unread.is_empty() {
        ""
    } else {
        "at least "
    };
    let said = |n: Option<u64>| match (n, reading) {
        (Some(n), _) => format!("{at_least}{}", size(n)),
        (None, true) => "reading\u{2026}".into(),
        (None, false) => "not read".into(),
    };
    if let Some(f) = &plan.facts {
        lines.push((
            match &f.branch {
                Some(b) => format!("branch {b}: it stays, with its commits"),
                None => format!("no branch: HEAD is at {}", &f.head[..7.min(f.head.len())]),
            },
            false,
        ));
        let (id, time, subject) = &f.last;
        lines.push((
            format!("last commit {id}, {}: {subject}", age(*time)),
            false,
        ));
        match (f.unpushed, &f.branch) {
            (Some(n), Some(b)) if n > 0 => {
                let what = if n == 1 { "commit is" } else { "commits are" };
                lines.push((format!("{n} {what} on no remote: they stay on {b}"), false));
            }
            (None, _) => lines.push(("the repository has no remote".into(), false)),
            _ => {}
        }
    }
    for p in &plan.points {
        lines.push((p.clone(), false));
    }
    for a in &plan.against {
        lines.push((format!("against: {a}"), true));
    }
    for repo in &sizes.repos {
        lines.push((
            format!("against: a repository of its own is inside it, and would go: {repo}"),
            true,
        ));
    }
    for gap in &sizes.unread {
        let said = match gap.as_str() {
            "." => {
                "against: what it holds cannot be read: its folder is a link or no folder".into()
            }
            _ => format!("against: {gap} cannot be read, so what would go there is not known"),
        };
        lines.push((said, true));
    }
    let Some(f) = &plan.facts else {
        return lines;
    };
    let total = match sizes.total {
        Some(n) => format!("it holds {at_least}{} in all", size(n)),
        None if reading => "it holds \u{2026} (reading)".into(),
        None => "what it holds was not all read".into(),
    };
    if f.files.is_empty() && f.folders.is_empty() && f.links.is_empty() {
        lines.push(("nothing ignored: git has all it holds".into(), false));
        lines.push((total, false));
        return lines;
    }
    let (files, folders) = match all {
        true => (usize::MAX, usize::MAX),
        false => (FILES_SHOWN, FOLDERS_SHOWN),
    };
    lines.push(("goes with it, and git does not have it:".into(), false));
    for file in f.files.iter().take(files) {
        lines.push((format!("  {file}"), false));
    }
    if f.files.len() > files {
        let more = f.files.len() - files;
        lines.push((format!("  and {more} more files, not shown"), false));
    }
    for (i, folder) in f.folders.iter().enumerate().take(folders) {
        let n = sizes.folders.get(i).copied().flatten();
        lines.push((format!("  {folder}  {}", said(n)), false));
    }
    if f.folders.len() > folders {
        let more = f.folders.len() - folders;
        lines.push((format!("  and {more} more folders, not shown"), false));
    }
    // On Windows git can stop at a link and leave the rest (#171 S3).
    let stops = match cfg!(windows) {
        true => "; git can stop there and leave the rest",
        false => "",
    };
    for link in &f.links {
        lines.push((
            format!("  {link}  a link: what it points to stays{stops}"),
            false,
        ));
    }
    lines.push((total, false));
    lines
}

/// A size as people say it: `512 B`, `4.1 KB`, `2.3 GB`.
pub(super) fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut u) = (bytes as f64, 0);
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    match (u, v < 10.0) {
        (0, _) => format!("{bytes} B"),
        (_, true) => format!("{v:.1} {}", UNITS[u]),
        _ => format!("{v:.0} {}", UNITS[u]),
    }
}

/// How long ago a commit time (seconds since 1970) was: `12 min ago`, `5 h ago`, `3 d ago`.
fn age(time: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let secs = now.saturating_sub(time);
    match secs {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86400 => format!("{} h ago", s / 3600),
        s => format!("{} d ago", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::{real_repo, run_git};
    use crate::session::Clock;
    use std::time::Duration;

    fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
        let start = std::time::Instant::now();
        while !check() {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "timed out: {what}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// A hub with the linked worktree of a real repository on its board, as a tile
    /// without a terminal; the main worktree, the linked one and the tile's key.
    fn board(name: &str) -> (Arc<Hub>, PathBuf, PathBuf, String) {
        let (main, linked) = real_repo(name);
        let hub = Hub::new(Clock::real(), || {});
        // Its own folder of Claude Code sessions, empty: never this machine's.
        let sessions = main.parent().unwrap().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        *hub.agent_sessions.lock().unwrap() = Some(sessions);
        let tile = hub.add_dormant(&linked, None);
        (hub, main, linked, tile.group().key)
    }

    fn text(view: &RemovalView) -> String {
        let lines: Vec<&str> = view.lines.iter().map(|(l, _)| l.as_str()).collect();
        lines.join("\n")
    }

    /// The view once the plan is read and its sizes too.
    fn ready(hub: &Hub) -> RemovalView {
        wait_for("the plan and its sizes", || {
            hub.removal_view()
                .is_some_and(|v| v.busy.is_none() && text(&v).contains(" in all"))
        });
        hub.removal_view().unwrap()
    }

    #[test]
    fn the_plan_names_what_goes_and_only_the_word_removes_it() {
        let (hub, main, linked, key) = board("hub-rm-word");
        std::fs::write(linked.join(".env"), "TOKEN=x\n").unwrap();
        std::fs::create_dir_all(linked.join("target")).unwrap();
        std::fs::write(linked.join("target/app"), vec![1u8; 3000]).unwrap();
        std::fs::write(linked.join("cart.txt"), "mine\n").unwrap();
        run_git(&linked, &["commit", "-q", "-am", "only on the branch"]);
        hub.open_removal(&linked, &key).unwrap();
        let view = ready(&hub);
        let said = text(&view);
        assert!(view.ready, "{said}");
        assert_eq!(view.key, key);
        for line in [
            "branch feat/fix: it stays",
            "  .env",
            "  target/  ",
            "only on the branch",
        ] {
            assert!(said.contains(line), "{line:?} in:\n{said}");
        }
        assert!(!view.lines.iter().any(|(_, against)| *against), "{said}");
        // Any other word removes nothing, and the plan stays open.
        let wrong = hub.confirm_removal("yes").unwrap_err();
        assert!(wrong.contains("nothing was removed"), "{wrong}");
        assert!(linked.exists() && hub.removal_open());
        // The word: removed, the branch stays with its commit, the tile goes.
        hub.confirm_removal(" remove ").unwrap();
        wait_for("the removal is said", || {
            hub.removal_said.lock().unwrap().is_some()
        });
        let said = hub.take_removal_said().unwrap();
        assert!(
            said.starts_with("removed ") && said.ends_with("its branch feat/fix stays"),
            "{said}"
        );
        assert!(!linked.exists());
        assert!(!hub.removal_open());
        let log = run_git(&main, &["log", "-1", "--format=%s", "feat/fix"]);
        assert_eq!(log.trim(), "only on the branch");
        wait_for("its tile is gone", || {
            hub.list().iter().all(|s| s.dismissed())
        });
    }

    #[test]
    fn a_change_between_the_plan_and_the_word_shows_the_new_plan_instead() {
        let (hub, _, linked, key) = board("hub-rm-changed");
        hub.open_removal(&linked, &key).unwrap();
        let first = ready(&hub);
        assert!(first.ready && !text(&first).contains(".env"));
        // An ignored file comes after the plan was shown: it would go unseen.
        std::fs::write(linked.join(".env"), "TOKEN=x\n").unwrap();
        hub.confirm_removal("remove").unwrap();
        wait_for("the new plan", || {
            hub.removal_view()
                .is_some_and(|v| text(&v).contains("something changed"))
        });
        let view = ready(&hub);
        assert!(text(&view).contains("  .env"), "{}", text(&view));
        assert!(linked.join(".env").exists(), "nothing was removed");
        assert_eq!(hub.take_removal_said(), None);
        // `ctl` too: an id of an older plan removes nothing.
        let (plan, _, _) = hub.removal_plan_for_ctl(&linked);
        let old = plan.id();
        std::fs::write(linked.join("cart.txt"), "two\n").unwrap();
        run_git(&linked, &["commit", "-q", "-am", "a new commit"]);
        let stale = hub.remove_for_ctl(&linked, "remove", &old).unwrap_err();
        assert!(stale.contains("is not what it is now"), "{stale}");
        assert!(linked.exists());
        let (plan, _, _) = hub.removal_plan_for_ctl(&linked);
        let wrong = hub
            .remove_for_ctl(&linked, "delete", &plan.id())
            .unwrap_err();
        assert!(wrong.contains("nothing was removed"), "{wrong}");
        let said = hub.remove_for_ctl(&linked, "remove", &plan.id()).unwrap();
        assert!(said.contains("its branch feat/fix stays"), "{said}");
        assert!(!linked.exists());
    }

    #[test]
    fn a_terminal_an_outside_agent_or_remoras_own_start_in_it_is_against_it() {
        let (hub, _, linked, key) = board("hub-rm-busy");
        // A terminal in a subfolder of it counts.
        std::fs::create_dir_all(linked.join("src")).unwrap();
        std::fs::write(linked.join("src/.gitkeep"), "").unwrap();
        run_git(&linked, &["add", "."]);
        run_git(&linked, &["commit", "-q", "-m", "src"]);
        let shell = hub.spawn(&[], Some(&linked.join("src"))).unwrap();
        let plan = hub.removal_plan(&linked);
        assert!(!plan.can_go());
        assert!(
            plan.against
                .iter()
                .any(|a| a.starts_with("a terminal is open in it")),
            "{:?}",
            plan.against
        );
        hub.close(&shell);
        // An agent that runs outside remora, as #110 finds one.
        let tile = hub
            .list()
            .into_iter()
            .find(|s| s.group().key == key)
            .unwrap();
        tile.set_outside(Some(4242));
        let plan = hub.removal_plan(&linked);
        assert!(plan
            .against
            .contains(&"agent runs outside remora, pid 4242".to_string()));
        tile.set_outside(None);
        // Where remora started.
        let mut plan = hub.removal_plan(&linked);
        assert!(plan.can_go(), "{:?}", plan.against);
        hub.add_reasons(&mut plan, Some(&linked.join("src")), false, &None);
        assert_eq!(plan.against, vec!["remora started in it".to_string()]);
        // Its word does nothing for a plan that cannot go.
        hub.open_removal(&linked, &key).unwrap();
        ready(&hub);
        tile.set_outside(Some(4242));
        hub.open_removal(&linked, &key).unwrap();
        let view = ready(&hub);
        assert!(!view.ready);
        assert!(hub.confirm_removal("remove").is_err());
        assert!(linked.exists());
    }

    #[test]
    fn nothing_starts_in_a_worktree_while_it_is_being_removed() {
        let (hub, _, linked, _) = board("hub-rm-hold");
        hub.removing
            .lock()
            .unwrap()
            .push(linked.canonicalize().unwrap());
        let refused = hub.spawn(&[], Some(&linked)).err().unwrap();
        assert!(refused.contains("being removed"), "{refused}");
        let plan = hub.removal_plan(&linked);
        assert!(plan.against.contains(&"it is being removed".to_string()));
        hub.removing.lock().unwrap().clear();
        assert!(hub.removal_plan(&linked).can_go());
    }

    #[test]
    fn a_new_ignored_folder_after_the_plan_is_another_plan() {
        let (hub, _, linked, key) = board("hub-rm-folder");
        let (plan, _, can_go) = hub.removal_plan_for_ctl(&linked);
        assert!(can_go);
        let old = plan.id();
        // Results that came after the plan, in a folder git ignores.
        std::fs::create_dir_all(linked.join("target")).unwrap();
        std::fs::write(linked.join("target/results.db"), "rows").unwrap();
        let stale = hub.remove_for_ctl(&linked, "remove", &old).unwrap_err();
        assert!(stale.contains("is not what it is now"), "{stale}");
        assert!(stale.contains("  target/"), "{stale}");
        assert!(linked.join("target/results.db").exists());
        // The window: the same.
        std::fs::remove_dir_all(linked.join("target")).unwrap();
        hub.open_removal(&linked, &key).unwrap();
        ready(&hub);
        std::fs::create_dir_all(linked.join("target")).unwrap();
        std::fs::write(linked.join("target/results.db"), "rows").unwrap();
        hub.confirm_removal("remove").unwrap();
        wait_for("the new plan", || {
            hub.removal_view()
                .is_some_and(|v| text(&v).contains("something changed"))
        });
        assert!(linked.join("target/results.db").exists());
    }

    #[test]
    fn a_session_file_counts_only_while_its_pid_is_claude_code() {
        let (hub, _, linked, _) = board("hub-rm-claude");
        let sessions = hub.agent_sessions.lock().unwrap().clone().unwrap();
        // This test runs, and is no Claude Code: its pid in a file is a reused one.
        let pid = std::process::id();
        let cwd = serde_json::to_string(&linked.join("src")).unwrap();
        let file = sessions.join(format!("{pid}.json"));
        std::fs::write(&file, format!(r#"{{"pid":{pid},"cwd":{cwd}}}"#)).unwrap();
        let plan = hub.removal_plan(&linked);
        assert!(plan.can_go(), "{:?}", plan.against);
        // A file that is there and cannot be understood: no.
        std::fs::write(&file, "{\"pid\":").unwrap();
        let against = hub.removal_plan(&linked).against;
        assert!(
            against
                .iter()
                .any(|a| a.starts_with("Claude Code's sessions cannot be told")),
            "{against:?}"
        );
    }

    #[test]
    fn claude_code_in_it_is_against_it_and_a_deleted_folder_counts_where_it_was() {
        let (_, main, linked, _) = board("hub-rm-claude-in");
        let running = crate::hooks::Running {
            claude: [7, 8].into(),
            unsure: [5].into(),
        };
        let at = |pid, cwd: Option<PathBuf>| claude_reasons(&linked, &[(pid, cwd)], &running);
        assert_eq!(
            at(7, Some(linked.join("src"))),
            vec!["Claude Code runs in it, pid 7".to_string()]
        );
        // Its folder in this one was deleted: still in it.
        assert_eq!(at(7, Some(linked.join("gone"))).len(), 1);
        // Elsewhere, there or deleted: nothing.
        assert!(at(7, Some(main.clone())).is_empty());
        assert!(at(8, Some(main.parent().unwrap().join("deleted"))).is_empty());
        // No folder named: no.
        assert_eq!(at(8, None).len(), 1);
        // A pid that is no Claude Code now: nothing.
        assert!(at(9, Some(linked.clone())).is_empty());
        // A pid whose arguments cannot be read, in it: that cannot be told (P2). Elsewhere:
        // nothing, whatever it is.
        let unsure = at(5, Some(linked.join("src")));
        assert!(
            unsure.len() == 1 && unsure[0].contains("cannot be told"),
            "{unsure:?}"
        );
        assert!(at(5, Some(main.clone())).is_empty());
    }

    #[test]
    #[cfg(windows)]
    fn what_runs_on_a_drive_that_is_gone_cannot_be_told() {
        // A drive that was a `subst` of the worktree is gone: a program working there may
        // still work in it (#175 A1).
        let (_, _, linked, _) = board("hub-rm-no-drive");
        let free = ('D'..='Z')
            .map(|c| format!("{c}:\\"))
            .find(|root| !Path::new(root).exists())
            .expect("a drive letter nothing uses");
        let away = Path::new(&free).join("src");
        let running = crate::hooks::Running {
            claude: [7].into(),
            unsure: Default::default(),
        };
        let said = claude_reasons(&linked, &[(7, Some(away.clone()))], &running);
        assert!(
            said.len() == 1 && said[0].contains("cannot be told"),
            "{said:?}"
        );
        let home = where_is(&away, &linked, "in it".into(), "cannot be told".into());
        assert_eq!(home.as_deref(), Some("cannot be told"));
    }
    #[cfg(windows)]
    #[test]
    fn an_agent_that_works_through_a_share_of_this_computer_works_in_it() {
        // Its folder written as `\\localhost\C$\...`: the same folder, so it is in the
        // worktree (#176). A folder beside it through the same share is not.
        let (_, _, linked, _) = board("hub-rm-share");
        std::fs::create_dir_all(linked.join("src")).unwrap();
        let local = linked.canonicalize().unwrap();
        let local = crate::git::shown(&local.to_string_lossy());
        let (drive, rest) = local.split_once(":\\").expect("a drive path");
        let shared = PathBuf::from(format!(r"\\localhost\{drive}$\{rest}"));
        if std::fs::metadata(&shared).is_err() {
            // No administrative share on this computer: nothing to try.
            eprintln!("{} cannot be reached: skipped", shared.display());
            return;
        }
        let running = crate::hooks::Running {
            claude: [7].into(),
            unsure: Default::default(),
        };
        let said = claude_reasons(&linked, &[(7, Some(shared.join("src")))], &running);
        assert_eq!(said, ["Claude Code runs in it, pid 7"]);
        let home = where_is(&shared.join("src"), &linked, "in".into(), "unknown".into());
        assert_eq!(home.as_deref(), Some("in"));
        // The other way round, and a folder that is not there yet.
        let at = where_is(&linked.join("new"), &shared, "in".into(), "unknown".into());
        assert_eq!(at.as_deref(), Some("in"));
        let beside = shared.parent().unwrap().join("elsewhere");
        std::fs::create_dir_all(&beside).unwrap();
        assert_eq!(
            where_is(&beside, &linked, "in".into(), "unknown".into()),
            None
        );
    }
    #[test]
    fn a_worktree_that_could_not_be_made_is_not_said_to_be_made_still() {
        // Its tile stays with why; the plan says that, not that it is being made.
        let (hub, _, linked, key) = board("hub-rm-unmade");
        hub.making.lock().unwrap().push(linked.clone());
        hub.unmade.lock().unwrap().push(linked.clone());
        hub.open_removal(&linked, &key).unwrap();
        wait_for("the plan", || {
            hub.removal_view()
                .is_some_and(|v| text(&v).contains("could not be made"))
        });
        let said = text(&hub.removal_view().unwrap());
        assert!(!said.contains("still being made"), "{said}");
        assert!(hub.confirm_removal("remove").is_err());
    }

    #[test]
    fn the_word_waits_for_the_walk_and_a_repository_inside_stops_it() {
        let (hub, _, linked, key) = board("hub-rm-walk");
        let inner = linked.join("target").join("lib");
        std::fs::create_dir_all(&inner).unwrap();
        run_git(&inner, &["init", "-q"]);
        hub.open_removal(&linked, &key).unwrap();
        wait_for("the walk", || {
            hub.removal_view()
                .is_some_and(|v| v.busy.is_none() && text(&v).contains(" in all"))
        });
        let view = hub.removal_view().unwrap();
        assert!(!view.ready, "{}", text(&view));
        assert!(text(&view).contains("a repository of its own is inside it"));
        assert!(hub.confirm_removal("remove").is_err());
        let (_, lines, can_go) = hub.removal_plan_for_ctl(&linked);
        assert!(!can_go, "{lines:?}");
        assert!(inner.join(".git").exists());
    }

    #[test]
    fn a_restart_waits_while_git_removes_a_worktree() {
        let (hub, _, linked, _) = board("hub-rm-restart");
        hub.removing
            .lock()
            .unwrap()
            .push(linked.canonicalize().unwrap());
        hub.request_restart(false);
        assert!(!hub.restart_due());
        // The header says what it waits for.
        let note = hub.header_note().unwrap_or_default();
        assert!(
            note.starts_with("restart waits for git to remove "),
            "{note}"
        );
        assert!(note.contains("fix"), "{note}");
        hub.removing.lock().unwrap().clear();
        assert!(hub.restart_due());
    }

    #[test]
    #[cfg(unix)]
    fn a_place_that_cannot_be_resolved_is_said_as_unknown() {
        use crate::git::tests::Shut;
        let (hub, main, linked, _) = board("hub-rm-unknown");
        let shut = main.parent().unwrap().join("shut");
        std::fs::create_dir_all(shut.join("inner")).unwrap();
        let Some(_guard) = Shut::new(&shut) else {
            return;
        };
        let home = shut.join("inner");
        assert_eq!(crate::git::surely_within(&home, &linked), None);
        let mut plan = hub.removal_plan(&linked);
        hub.add_reasons(&mut plan, Some(&home), false, &None);
        let said = plan.against.join("\n");
        assert!(
            said.contains("whether remora started in it cannot be told"),
            "{said}"
        );
        assert!(
            !said.contains("remora started in it\n")
                && !plan.against.contains(&"remora started in it".to_string())
        );
    }

    #[test]
    fn reached_through_a_link_the_walk_reads_the_worktree_itself() {
        let (hub, _, linked, _) = board("hub-rm-alias");
        let inner = linked.join("target").join("vendor").join("lib");
        std::fs::create_dir_all(&inner).unwrap();
        run_git(&inner, &["init", "-q"]);
        let alias = linked.parent().unwrap().join("alias");
        #[cfg(windows)]
        {
            let out = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&alias)
                .arg(&linked)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&linked, &alias).unwrap();
        let (plan, lines, can_go) = hub.removal_plan_for_ctl(&alias);
        assert!(
            plan.can_go(),
            "git has nothing against it: {:?}",
            plan.against
        );
        assert!(!can_go, "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|(l, _)| l.contains("a repository of its own is inside it")),
            "{lines:?}"
        );
        let stale = hub
            .remove_for_ctl(&alias, "remove", &plan.id())
            .unwrap_err();
        assert!(stale.contains("cannot go"), "{stale}");
        assert!(inner.join(".git").exists());
    }

    #[test]
    fn a_staged_plan_is_found_whichever_way_its_folder_is_reached() {
        // A scenario writes its folders as `/home/me/...`; on macOS `/home` is a link, and
        // the board's key is the resolved folder. A link here shows it on every system.
        let root = std::env::temp_dir()
            .join(crate::test_dir())
            .join("hub-rm-staged-link");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("real")).unwrap();
        crate::git::tests::link_to(&root.join("real"), &root.join("alias"));
        let written = root.join("alias").join("shop-wt").join("reports");
        let hub = Hub::new(Clock::real(), || {});
        hub.add_dormant(&written, None);
        let key = hub.list()[0].group().key;
        assert!(!key.contains("alias"), "{key}");
        let plan = Plan {
            dir: written.clone(),
            facts: None,
            against: vec!["as the scenario says".into()],
            points: Vec::new(),
        };
        let sizes = Sizes {
            done: true,
            ..Sizes::default()
        };
        hub.stage_removal(plan, sizes);
        hub.open_removal(Path::new(&key), &key).unwrap();
        let view = hub.removal_view().unwrap();
        assert!(
            view.lines
                .iter()
                .any(|(l, _)| l.contains("as the scenario says")),
            "{:?}",
            view.lines
        );
    }
    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(4200), "4.1 KB");
        assert_eq!(size(3 * 1024 * 1024 * 1024), "3.0 GB");
        assert_eq!(size(350 * 1024 * 1024 * 1024), "350 GB");
    }
}
