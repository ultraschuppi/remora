//! Removing one worktree on request (#170, decision 102). remora never removes a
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

/// How many ignored files and folders a plan names; it says how many more there are.
const FILES_SHOWN: usize = 10;
const FOLDERS_SHOWN: usize = 8;

/// How long `remora ctl remove-worktree` reads sizes before it prints the plan.
const CTL_SIZES: std::time::Duration = std::time::Duration::from_secs(5);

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
    /// Whether the word removes it.
    pub fn can_go(&self) -> bool {
        self.facts.is_some() && self.against.is_empty()
    }

    /// What a yes is given to: the path, the commit, the branch and the ignored files
    /// by name. Another id is another plan.
    pub fn id(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match &self.facts {
            Some(f) => (&f.spelled, &f.head, &f.branch, &f.files, &f.links).hash(&mut h),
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
    /// Stops the size walk when the plan closes.
    stop: Arc<AtomicBool>,
    sizes: Arc<Mutex<Sizes>>,
    /// Said once above the plan: why it is another plan than before.
    note: Option<String>,
    /// False once the user closed it while git removes: the outcome is still said.
    shown: bool,
}

enum Step {
    Checking,
    Planned(Box<Plan>),
    Removing,
}

impl Hub {
    /// The plan to remove the worktree at `dir`, read now. Slow: git runs.
    pub fn removal_plan(&self, dir: &Path) -> Plan {
        self.plan_with(dir, false)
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
        self.add_reasons(&mut plan, self.home.as_deref(), mine);
        plan
    }

    /// What remora knows against the plan, or that the user should know: where it
    /// started (`home`), terminals and agents in it, a worktree still made or removed.
    fn add_reasons(&self, plan: &mut Plan, home: Option<&Path>, mine: bool) {
        let dir = plan.dir.clone();
        let dir = dir.as_path();
        let (against, points) = (&mut plan.against, &mut plan.points);
        if home.is_some_and(|h| git::within(h, dir)) {
            against.push("remora started in it".into());
        }
        if self
            .making
            .lock()
            .unwrap()
            .iter()
            .any(|d| git::within(d, dir))
        {
            against.push("it is still being made".into());
        }
        if !mine && self.being_removed(dir) {
            against.push("it is being removed".into());
        }
        let mut open = Vec::new();
        for s in self.list() {
            let key = PathBuf::from(s.group().key);
            let places = [s.dir(), s.start_dir.clone(), Some(key)];
            if !places.iter().flatten().any(|p| git::within(p, dir)) {
                continue;
            }
            if let Some(pid) = s.outside() {
                against.push(format!("agent runs outside remora, pid {pid}"));
            }
            if !s.dormant && !s.dismissed() {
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
        }
        match open.len() {
            0 => {}
            1 => against.push(format!("a terminal is open in it: {}", open[0])),
            n => against.push(format!("{n} terminals are open in it: {}", open.join(", "))),
        }
        against.dedup();
    }

    /// Whether a removal holds the folder `dir` is in: no terminal starts there.
    pub(super) fn being_removed(&self, dir: &Path) -> bool {
        self.removing
            .lock()
            .unwrap()
            .iter()
            .any(|d| git::within(dir, d))
    }

    /// Opens a plan to remove the worktree at `dir` (`D` on the board): git is read on a
    /// worker, then the sizes, while the plan is open.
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
            note: None,
            shown: true,
        });
        drop(held);
        // A scenario's plan: as stated, sizes and all, and no git.
        let staged = self.staged_removals.lock().unwrap().get(dir).cloned();
        if let Some((plan, sizes)) = staged {
            let mut held = self.removal.lock().unwrap();
            if let Some(r) = held.as_mut() {
                r.step = Step::Planned(Box::new(plan));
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
        let dir = plan.dir.clone();
        self.staged_removals
            .lock()
            .unwrap()
            .insert(dir, (plan, sizes));
    }

    /// Puts a plan in place of whatever was read for the open removal `gen`, and starts
    /// reading its sizes.
    fn planned(self: &Arc<Self>, gen: u64, plan: Plan, note: Option<String>) {
        let mut held = self.removal.lock().unwrap();
        let Some(r) = held.as_mut().filter(|r| r.gen == gen) else {
            return;
        };
        let folders = plan.facts.as_ref().map(|f| f.folders.clone());
        r.step = Step::Planned(Box::new(plan));
        r.note = note;
        // A new walk for each plan: its folders may be others.
        r.stop.store(true, Ordering::Relaxed);
        r.stop = Arc::new(AtomicBool::new(false));
        r.sizes = Arc::new(Mutex::new(Sizes::default()));
        if let Some(folders) = folders {
            let (stop, sizes, dir) = (r.stop.clone(), r.sizes.clone(), r.dir.clone());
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
    /// removes the worktree of the plan shown, if a fresh check says the same; else the
    /// fresh plan is shown, with a note.
    pub fn confirm_removal(self: &Arc<Self>, word: &str) -> Result<(), String> {
        if word.trim() != WORD {
            return Err(format!("type {WORD}, then enter: nothing was removed"));
        }
        let mut held = self.removal.lock().unwrap();
        let r = held.as_mut().ok_or("no plan is open")?;
        let id = match &r.step {
            Step::Planned(plan) if plan.can_go() => plan.id(),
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
                let reading = !r.stop.load(Ordering::Relaxed);
                lines.extend(plan_lines(plan, &sizes, reading));
                (plan.can_go(), None)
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
            lines,
            ready,
            removing: matches!(r.step, Step::Removing),
            busy,
        })
    }

    /// `remora ctl remove-worktree PATH`: the plan as it is now, with the sizes read for
    /// a few seconds at most, and its id for the confirm.
    pub fn removal_plan_for_ctl(&self, dir: &Path) -> (Plan, Vec<(String, bool)>) {
        let plan = self.removal_plan(dir);
        let sizes = Mutex::new(Sizes::default());
        if let Some(f) = &plan.facts {
            let (stop, done) = (AtomicBool::new(false), AtomicBool::new(false));
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    git::read_sizes(dir, &f.folders, &stop, &sizes);
                    done.store(true, Ordering::Relaxed);
                });
                let start = std::time::Instant::now();
                while !done.load(Ordering::Relaxed) && start.elapsed() < CTL_SIZES {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                stop.store(true, Ordering::Relaxed);
            });
        }
        let sizes = sizes.into_inner().unwrap();
        let lines = plan_lines(&plan, &sizes, false);
        (plan, lines)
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
                // As the plan is now, sizes too.
                let (now, lines) = self.removal_plan_for_ctl(dir);
                let text: Vec<String> = lines.into_iter().map(|(l, _)| l).collect();
                let next = match now.can_go() {
                    true => "plan {id} is not what it is now; nothing was removed. The plan now",
                    false => "it cannot go now; nothing was removed",
                };
                Err(format!(
                    "{}:\n\n{}\n\nplan {}",
                    next.replace("{id}", id),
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
        {
            let mut removing = self.removing.lock().unwrap();
            if removing.iter().any(|d| git::within(dir, d)) {
                return Err(Refusal::Failed("it is being removed already".into()));
            }
            removing.push(dir.to_path_buf());
        }
        let tiles: Vec<_> = self
            .list()
            .into_iter()
            .filter(|s| s.dormant && s.start_dir.as_deref().is_some_and(|d| git::within(d, dir)))
            .collect();
        let step = |s: Option<&str>| {
            for t in &tiles {
                t.set_making(s);
            }
            self.wake();
        };
        step(Some("checking again"));
        let fresh = self.plan_with(dir, true);
        let release = || {
            step(None);
            self.removing.lock().unwrap().retain(|d| d != dir);
        };
        let facts = match (&fresh.facts, fresh.can_go() && fresh.id() == id) {
            (Some(f), true) => f.clone(),
            _ => {
                release();
                return Err(Refusal::Changed(Box::new(fresh)));
            }
        };
        // `making` keeps the time from the first step on.
        step(Some("removing"));
        let removed = git::remove_worktree(&facts);
        release();
        let shown = dir.display();
        match removed {
            Removed::Done => {
                for t in &tiles {
                    self.close(t);
                }
                Ok(match &facts.branch {
                    Some(b) => format!("removed {shown}; its branch {b} stays"),
                    None => format!("removed {shown}"),
                })
            }
            Removed::Refused(why) => Err(Refusal::Failed(format!(
                "git refused, nothing was removed: {why}"
            ))),
            Removed::Halfway(why) => Err(Refusal::Failed(format!(
                "git stopped halfway{}: {shown} is still there in part, and remora deletes none of it",
                why.map(|w| format!(" ({w})")).unwrap_or_default()
            ))),
        }
    }
}

/// The plan in lines, for the window and for `ctl`: the text, and whether it is against
/// removing. `reading` while the sizes are still being read.
pub fn plan_lines(plan: &Plan, sizes: &Sizes, reading: bool) -> Vec<(String, bool)> {
    let mut lines = vec![(plan.dir.display().to_string(), false)];
    let said = |n: Option<u64>| match (n, reading) {
        (Some(n), _) => size(n),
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
    let Some(f) = &plan.facts else {
        return lines;
    };
    let total = match sizes.total {
        Some(n) => format!("it holds {} in all", size(n)),
        None if reading => "it holds \u{2026} (reading sizes)".into(),
        None => "its size was not read".into(),
    };
    if f.files.is_empty() && f.folders.is_empty() && f.links.is_empty() {
        lines.push(("nothing ignored: git has all it holds".into(), false));
        lines.push((total, false));
        return lines;
    }
    lines.push(("goes with it, and git does not have it:".into(), false));
    for file in f.files.iter().take(FILES_SHOWN) {
        lines.push((format!("  {file}"), false));
    }
    if f.files.len() > FILES_SHOWN {
        let more = f.files.len() - FILES_SHOWN;
        lines.push((format!("  and {more} more files, not shown"), false));
    }
    for (i, folder) in f.folders.iter().enumerate().take(FOLDERS_SHOWN) {
        let n = sizes.folders.get(i).copied().flatten();
        lines.push((format!("  {folder}  {}", said(n)), false));
    }
    if f.folders.len() > FOLDERS_SHOWN {
        let more = f.folders.len() - FOLDERS_SHOWN;
        lines.push((format!("  and {more} more folders, not shown"), false));
    }
    for link in &f.links {
        lines.push((format!("  {link}  a link: what it points to stays"), false));
    }
    lines.push((total, false));
    lines
}

/// A size as people say it: `512 B`, `4.1 KB`, `2.3 GB`.
fn size(bytes: u64) -> String {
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
        let (plan, _) = hub.removal_plan_for_ctl(&linked);
        let old = plan.id();
        std::fs::write(linked.join("cart.txt"), "two\n").unwrap();
        run_git(&linked, &["commit", "-q", "-am", "a new commit"]);
        let stale = hub.remove_for_ctl(&linked, "remove", &old).unwrap_err();
        assert!(stale.contains("is not what it is now"), "{stale}");
        assert!(linked.exists());
        let (plan, _) = hub.removal_plan_for_ctl(&linked);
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
        hub.add_reasons(&mut plan, Some(&linked.join("src")), false);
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
        hub.removing.lock().unwrap().push(linked.clone());
        let refused = hub.spawn(&[], Some(&linked)).err().unwrap();
        assert!(refused.contains("being removed"), "{refused}");
        let plan = hub.removal_plan(&linked);
        assert!(plan.against.contains(&"it is being removed".to_string()));
        hub.removing.lock().unwrap().clear();
        assert!(hub.removal_plan(&linked).can_go());
    }

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(4200), "4.1 KB");
        assert_eq!(size(3 * 1024 * 1024 * 1024), "3.0 GB");
        assert_eq!(size(350 * 1024 * 1024 * 1024), "350 GB");
    }
}
