//! The list of worktrees that could go (#170 step 2, decision 105): every worktree of the
//! repositories on the board, on the board or not, with how long nothing happened in it,
//! its pull request and, while the list is open, its size. It removes nothing: Enter opens
//! the plan of step 1, with every check of step 1. No notice, no light, no message.
//!
//! Reading 100 worktrees never holds up the board: a worker reads, at most `READERS` gits
//! at a time, one `gh` per repository, and one walk through a folder at a time.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::removal::{size, Plan};
use super::Hub;
use crate::board::{WorktreeRow, WorktreesView};
use crate::git::{self, Glance, PrMark, Prs};

/// How long nothing may have happened in a worktree before it could go: a commit, a
/// changed file git has, or Claude Code writing a conversation there.
pub const IDLE_DAYS: u64 = 14;

/// How many worktrees git reads at once.
const READERS: usize = 4;

const DAY: u64 = 86_400;

/// What is known of something that is looked up.
#[derive(Clone, Debug, PartialEq)]
enum Seen<T> {
    Waiting,
    /// It was asked and could not say: why.
    Unknown(String),
    Known(T),
}

/// One worktree as read so far.
#[derive(Clone, Debug)]
pub(super) struct Row {
    /// As git names it.
    path: String,
    name: String,
    under: String,
    /// Its repository's main worktree, as git names it.
    repo: String,
    branch: Option<String>,
    main: bool,
    detached: bool,
    locked: bool,
    prunable: bool,
    pr: Seen<Option<PrMark>>,
    glance: Option<Result<Glance, String>>,
    /// What remora knows against it: a terminal in it, Claude Code running there, ...
    remora: Vec<String>,
    /// When Claude Code last wrote a conversation in it.
    conversation: Option<u64>,
    /// What it holds, and whether part of it could not be read (then at least that).
    size: Option<(u64, bool)>,
    sizing: bool,
    /// For a repository whose worktrees git could not list: why. The row stands for it.
    unlisted: Option<String>,
}

impl Row {
    fn new(path: String, name: String) -> Row {
        Row {
            path,
            name,
            under: String::new(),
            repo: String::new(),
            branch: None,
            main: false,
            detached: false,
            locked: false,
            prunable: false,
            pr: Seen::Waiting,
            glance: None,
            remora: Vec::new(),
            conversation: None,
            size: None,
            sizing: false,
            unlisted: None,
        }
    }

    /// Whether git is asked about it: not the main one, not one whose folder is gone.
    fn readable(&self) -> bool {
        !self.main && !self.prunable && self.unlisted.is_none()
    }

    /// The newest of: its last commit, a changed file written, a conversation there.
    fn active(&self, glance: &Glance) -> u64 {
        let touched = glance.touched.unwrap_or(0);
        glance
            .commit
            .max(touched)
            .max(self.conversation.unwrap_or(0))
    }

    /// The first reason it cannot go, `now` in seconds since 1970; None: it could go.
    fn against(&self, now: u64) -> Option<String> {
        if let Some(why) = &self.unlisted {
            return Some(why.clone());
        }
        if self.main {
            return Some("the main worktree".into());
        }
        if self.prunable {
            return Some("its folder is gone: git worktree prune tidies that up".into());
        }
        if self.locked {
            return Some("git keeps it locked".into());
        }
        if let Some(why) = self.remora.first() {
            return Some(why.clone());
        }
        let glance = match &self.glance {
            None => return Some("not read yet".into()),
            Some(Err(e)) => return Some(format!("git could not say: {e}")),
            Some(Ok(glance)) => glance,
        };
        if self.branch.is_some() {
            match &self.pr {
                Seen::Known(Some(pr)) if pr.state == "open" => {
                    return Some(format!("pull request #{} is open", pr.number))
                }
                Seen::Unknown(_) => {
                    return Some("whether a pull request is open cannot be told".into())
                }
                Seen::Waiting => return Some("its pull request is being looked up".into()),
                Seen::Known(_) => {}
            }
        }
        match glance.changed {
            0 => {}
            1 => return Some("1 changed or new file".into()),
            n => return Some(format!("{n} changed or new files")),
        }
        match glance.lost {
            0 => {}
            1 => return Some("1 commit on no branch".into()),
            n => return Some(format!("{n} commits on no branch")),
        }
        match now.saturating_sub(self.active(glance)) / DAY {
            0 => Some("active today".into()),
            d if d < IDLE_DAYS => Some(format!("active {d} d ago")),
            _ => None,
        }
    }

    fn view(&self, now: u64) -> WorktreeRow {
        let idle = match &self.glance {
            Some(Ok(g)) => match now.saturating_sub(self.active(g)) / DAY {
                0 => "today".into(),
                d => format!("{d} d"),
            },
            _ => String::new(),
        };
        let pr = match (&self.pr, &self.branch) {
            (Seen::Known(Some(pr)), _) => format!("#{} {}", pr.number, pr.state),
            (Seen::Unknown(_), Some(_)) => "PR ?".into(),
            _ => String::new(),
        };
        let size = match (self.size, self.sizing) {
            (Some((total, false)), _) => size(total),
            (Some((total, true)), _) => format!("{}+", size(total)),
            (None, true) => "reading".into(),
            (None, false) => String::new(),
        };
        WorktreeRow {
            path: self.path.clone(),
            name: self.name.clone(),
            branch: self.branch.clone().unwrap_or_default(),
            under: self.under.clone(),
            idle,
            pr,
            size,
            against: self.against(now),
            read: self.glance.is_some() || !self.readable(),
        }
    }
}

/// The list while it is open.
pub(super) struct Listing {
    stop: Arc<AtomicBool>,
    rows: Arc<Mutex<Vec<Row>>>,
    repos: Arc<AtomicUsize>,
    /// True once all is read.
    done: Arc<AtomicBool>,
}

/// Seconds since 1970, now.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The folder `path` lives under, as people know it: inside its repository's main
/// worktree by the repository's name (`shop/.claude/worktrees`), in the home folder with
/// `~`, else as it is. Never a guess at which tool made it.
fn under_of(path: &str, main: &str, repo: &str, home: Option<&str>) -> String {
    let path = path.replace('\\', "/");
    let main = main.replace('\\', "/");
    let main = main.trim_end_matches('/');
    let Some((parent, _)) = path.trim_end_matches('/').rsplit_once('/') else {
        return String::new();
    };
    if parent == main {
        return repo.to_string();
    }
    if let Some(rest) = parent.strip_prefix(&format!("{main}/")) {
        return format!("{repo}/{rest}");
    }
    if let Some(home) = home.map(|h| h.replace('\\', "/")) {
        if let Some(rest) = parent.strip_prefix(&format!("{}/", home.trim_end_matches('/'))) {
            return format!("~/{rest}");
        }
    }
    git::shown(parent)
}

/// The list as the window and `ctl` show it: those that could go first, largest first.
fn view_of(rows: &[Row], repos: usize, done: bool, now: u64) -> WorktreesView {
    let mut shown: Vec<(WorktreeRow, &Row)> = rows.iter().map(|r| (r.view(now), r)).collect();
    shown.sort_by_key(|(v, r)| {
        let active = match &r.glance {
            Some(Ok(g)) => r.active(g),
            _ => u64::MAX,
        };
        (
            v.against.is_some(),
            r.main,
            std::cmp::Reverse(r.size.map_or(0, |(total, _)| total)),
            active,
            v.name.clone(),
        )
    });
    let could = shown.iter().filter(|(v, _)| v.against.is_none()).count();
    let held: u64 = shown
        .iter()
        .filter(|(v, _)| v.against.is_none())
        .filter_map(|(_, r)| r.size.map(|(total, _)| total))
        .sum();
    let worktrees = match rows.len() {
        1 => "1 worktree".to_string(),
        n => format!("{n} worktrees"),
    };
    let repos = match repos {
        1 => "1 repository".to_string(),
        n => format!("{n} repositories"),
    };
    let mut head = format!("{worktrees} in {repos}: {could} could go");
    if held > 0 {
        head.push_str(&format!(", holding {} as read so far", size(held)));
    }
    // What stops every row of a repository is said once, with why.
    if let Some(why) = rows.iter().find_map(|r| match &r.pr {
        Seen::Unknown(why) => Some(why),
        _ => None,
    }) {
        head.push_str(&format!(
            "; whether pull requests are open cannot be told ({why})"
        ));
    }
    let unread = shown.iter().filter(|(v, _)| !v.read).count();
    let sizing = rows.iter().any(|r| r.sizing);
    let busy = match (done, unread, sizing) {
        (true, _, _) => None,
        (false, 0, true) => Some("reading what they hold".to_string()),
        (false, 0, false) if rows.is_empty() => Some("asking git".to_string()),
        (false, 0, false) => Some("reading what they hold".to_string()),
        (false, n, _) => Some(format!("asking git about {n} of them")),
    };
    WorktreesView {
        rows: shown.into_iter().map(|(v, _)| v).collect(),
        head,
        busy,
    }
}

impl Hub {
    /// The folders whose repositories the list covers: every tile's worktree and the
    /// folder remora started in.
    fn list_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self
            .list()
            .iter()
            .map(|s| s.group().key)
            .filter(|k| !k.is_empty())
            .map(PathBuf::from)
            .collect();
        // Tests never read this machine's repositories: their hub starts in this one.
        roots.extend(self.home.clone().filter(|_| !cfg!(test)));
        roots
    }

    /// Opens the list of worktrees that could go: a worker reads it while it is open.
    pub fn open_worktree_list(self: &Arc<Self>) {
        self.close_worktree_list();
        let listing = Listing {
            stop: Arc::new(AtomicBool::new(false)),
            rows: Arc::new(Mutex::new(Vec::new())),
            repos: Arc::new(AtomicUsize::new(0)),
            done: Arc::new(AtomicBool::new(false)),
        };
        let (stop, rows, repos, done) = (
            listing.stop.clone(),
            listing.rows.clone(),
            listing.repos.clone(),
            listing.done.clone(),
        );
        self.listing_gen.fetch_add(1, Ordering::Relaxed);
        *self.listing.lock().unwrap() = Some(listing);
        if self.staged_list.lock().unwrap().is_some() {
            return;
        }
        let roots = self.list_roots();
        let hub = self.clone();
        std::thread::spawn(move || {
            hub.read_list(&roots, &rows, &stop, &repos, true);
            done.store(true, Ordering::SeqCst);
            hub.wake();
        });
    }

    /// Closes the list: what is still being read stops.
    pub fn close_worktree_list(&self) {
        if let Some(listing) = self.listing.lock().unwrap().take() {
            listing.stop.store(true, Ordering::SeqCst);
        }
    }

    pub fn worktree_list_open(&self) -> bool {
        self.listing.lock().unwrap().is_some()
    }

    /// The list as it stands, while it is open. Reads nothing from the disk.
    pub fn worktrees_view(&self) -> Option<WorktreesView> {
        let held = self.listing.lock().unwrap();
        let listing = held.as_ref()?;
        if let Some(staged) = self.staged_list.lock().unwrap().clone() {
            return Some(staged);
        }
        let rows = listing.rows.lock().unwrap().clone();
        let repos = listing.repos.load(Ordering::SeqCst);
        let done = listing.done.load(Ordering::SeqCst);
        Some(view_of(&rows, repos, done, now()))
    }

    /// A list a scenario states, shown in place of what git would say.
    pub fn stage_worktree_list(&self, view: WorktreesView) {
        *self.staged_list.lock().unwrap() = Some(view);
    }

    /// The list for `remora ctl worktrees`, read now; sizes too when asked. Slow.
    pub fn worktrees_for_ctl(&self, sizes: bool) -> WorktreesView {
        if let Some(staged) = self.staged_list.lock().unwrap().clone() {
            return staged;
        }
        let rows = Mutex::new(Vec::new());
        let repos = AtomicUsize::new(0);
        self.read_list(
            &self.list_roots(),
            &rows,
            &AtomicBool::new(false),
            &repos,
            sizes,
        );
        let rows = rows.into_inner().unwrap();
        view_of(&rows, repos.load(Ordering::SeqCst), true, now())
    }

    /// Takes a removed worktree out of the open list.
    pub(super) fn forget_listed(&self, spelled: &str) {
        if let Some(listing) = self.listing.lock().unwrap().as_ref() {
            listing.rows.lock().unwrap().retain(|r| r.path != spelled);
        }
    }

    /// Reads the list into `rows`: the worktrees of each repository, then, side by side,
    /// their pull requests and what git says of each, then (`sizes`) what each holds, those
    /// that could go first. Stops when `stop` is set. Returns how many worktrees git was
    /// asked about at once, at the most: never more than `READERS`.
    fn read_list(
        &self,
        roots: &[PathBuf],
        rows: &Mutex<Vec<Row>>,
        stop: &AtomicBool,
        repos: &AtomicUsize,
        sizes: bool,
    ) -> usize {
        // Each repository once, by git's folder for it: no git runs for that.
        let mut seen = HashSet::new();
        let firsts: Vec<&PathBuf> = roots
            .iter()
            .filter(|d| git::repository_of(d).is_some_and(|r| seen.insert(r)))
            .collect();
        repos.store(firsts.len(), Ordering::SeqCst);
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .ok();
        let mut mains = Vec::new();
        for dir in firsts {
            if stop.load(Ordering::SeqCst) {
                return 0;
            }
            let listed = match git::listed_worktrees(dir) {
                Ok(listed) => listed,
                Err(e) => {
                    let name = dir
                        .file_name()
                        .map_or(String::new(), |n| n.to_string_lossy().to_string());
                    let mut row = Row::new(dir.to_string_lossy().to_string(), name);
                    row.unlisted = Some(format!("git could not list its worktrees: {e}"));
                    rows.lock().unwrap().push(row);
                    continue;
                }
            };
            let main = listed[0].path.clone();
            let repo = git::repository_name(Path::new(&main))
                .or_else(|| Some(Path::new(&main).file_name()?.to_string_lossy().to_string()))
                .unwrap_or_default();
            let mut found = Vec::new();
            for (i, l) in listed.iter().enumerate().filter(|(_, l)| !l.bare) {
                let name = Path::new(&l.path)
                    .file_name()
                    .map_or(l.path.clone(), |n| n.to_string_lossy().to_string());
                let mut row = Row::new(l.path.clone(), name);
                row.under = under_of(&l.path, &main, &repo, home.as_deref());
                row.repo = main.clone();
                row.branch = l.branch.clone();
                row.main = i == 0;
                row.detached = l.detached;
                row.locked = l.locked.is_some();
                row.prunable = l.prunable;
                found.push(row);
            }
            rows.lock().unwrap().extend(found);
            mains.push(main);
            self.wake();
        }
        // When Claude Code last wrote a conversation in each, and where it runs now: once.
        let projects = self.agent_projects.lock().unwrap().clone();
        let conversations = projects
            .map(|p| crate::hooks::conversations(&p))
            .unwrap_or_default();
        for row in rows.lock().unwrap().iter_mut() {
            row.conversation = crate::hooks::last_conversation(&row.path, &conversations);
        }
        let claude = self.claude_sessions();
        let count = rows.lock().unwrap().len();
        let next = AtomicUsize::new(0);
        let (busy, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            // One `gh` per repository, beside the gits.
            scope.spawn(|| {
                for main in &mains {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let prs = git::prs_by_branch(Path::new(main));
                    for row in rows.lock().unwrap().iter_mut().filter(|r| r.repo == *main) {
                        row.pr = match (&prs, &row.branch) {
                            // Not on GitHub: no pull request to ask for, none against it.
                            (Prs::NoGitHub, _) | (_, None) => Seen::Known(None),
                            (Prs::Unknown(why), _) => Seen::Unknown(why.clone()),
                            (Prs::Known(prs), Some(branch)) => {
                                Seen::Known(prs.get(branch).cloned())
                            }
                        };
                    }
                    self.wake();
                }
            });
            for _ in 0..READERS {
                scope.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= count || stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let row = rows.lock().unwrap()[i].clone();
                    if !row.readable() {
                        continue;
                    }
                    let now = busy.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    let glance = git::glance(Path::new(&row.path), row.detached);
                    busy.fetch_sub(1, Ordering::SeqCst);
                    let mut plan = Plan {
                        dir: PathBuf::from(&row.path),
                        facts: None,
                        against: Vec::new(),
                        points: Vec::new(),
                    };
                    self.add_reasons(&mut plan, self.home.as_deref(), false, &claude);
                    let mut held = rows.lock().unwrap();
                    held[i].glance = Some(glance);
                    held[i].remora = plan.against;
                    drop(held);
                    self.wake();
                });
            }
        });
        let peak = peak.into_inner();
        if !sizes {
            return peak;
        }
        // What each holds, one at a time: those that could go first.
        let order: Vec<usize> = {
            let held = rows.lock().unwrap();
            let t = now();
            let mut order: Vec<usize> = (0..held.len()).filter(|&i| held[i].readable()).collect();
            order.sort_by_key(|&i| held[i].against(t).is_some());
            order
        };
        for i in order {
            if stop.load(Ordering::SeqCst) {
                return peak;
            }
            let path = {
                let mut held = rows.lock().unwrap();
                held[i].sizing = true;
                held[i].path.clone()
            };
            self.wake();
            let walked = Mutex::new(git::Sizes::default());
            git::read_sizes(Path::new(&path), &[], stop, &walked);
            let walked = walked.into_inner().unwrap();
            let mut held = rows.lock().unwrap();
            held[i].sizing = false;
            if let Some(total) = walked.total.filter(|_| walked.done) {
                held[i].size = Some((total, !walked.unread.is_empty()));
            }
            drop(held);
            self.wake();
        }
        peak
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::{real_repo, run_git};
    use crate::session::Clock;

    fn glance(commit_days_ago: u64, changed: usize) -> Glance {
        Glance {
            commit: NOW - commit_days_ago * DAY,
            changed,
            touched: None,
            lost: 0,
        }
    }

    const NOW: u64 = 2_000_000_000;

    fn idle_row() -> Row {
        let mut row = Row::new("/w/fix".into(), "fix".into());
        row.branch = Some("fix".into());
        row.pr = Seen::Known(None);
        row.glance = Some(Ok(glance(30, 0)));
        row
    }

    #[test]
    fn a_worktree_could_go_after_fourteen_quiet_days_and_no_open_pull_request() {
        assert_eq!(idle_row().against(NOW), None);
        let mut row = idle_row();
        row.glance = Some(Ok(glance(13, 0)));
        assert_eq!(row.against(NOW).unwrap(), "active 13 d ago");
        // A changed file written lately, or a conversation there, is activity too.
        let mut row = idle_row();
        row.glance = Some(Ok(Glance {
            touched: Some(NOW - 2 * DAY),
            ..glance(30, 1)
        }));
        assert_eq!(row.against(NOW).unwrap(), "1 changed or new file");
        let mut row = idle_row();
        row.conversation = Some(NOW - 3 * DAY);
        assert_eq!(row.against(NOW).unwrap(), "active 3 d ago");
        // Its pull request: open is against; merged or closed is not.
        let mut row = idle_row();
        row.pr = Seen::Known(Some(PrMark {
            number: 41,
            state: "open".into(),
        }));
        assert_eq!(row.against(NOW).unwrap(), "pull request #41 is open");
        row.pr = Seen::Known(Some(PrMark {
            number: 41,
            state: "merged".into(),
        }));
        assert_eq!(row.against(NOW), None);
        assert_eq!(row.view(NOW).pr, "#41 merged");
        // What cannot be told is against; a detached one has no pull request to ask for.
        row.pr = Seen::Unknown("gh is not installed".into());
        assert!(row.against(NOW).unwrap().contains("cannot be told"));
        // Said once for the whole list too, with why.
        let head = view_of(std::slice::from_ref(&row), 1, true, NOW).head;
        assert!(
            head.ends_with("cannot be told (gh is not installed)"),
            "{head}"
        );
        row.branch = None;
        row.detached = true;
        assert_eq!(row.against(NOW), None);
        row.glance = Some(Ok(Glance {
            lost: 2,
            ..glance(30, 0)
        }));
        assert_eq!(row.against(NOW).unwrap(), "2 commits on no branch");
        // The first of remora's reasons comes before git's.
        let mut row = idle_row();
        row.remora = vec!["a terminal is open in it: fix".into()];
        assert_eq!(row.against(NOW).unwrap(), "a terminal is open in it: fix");
        let mut row = idle_row();
        row.main = true;
        assert_eq!(row.against(NOW).unwrap(), "the main worktree");
    }

    #[test]
    fn those_that_could_go_come_first_and_the_largest_of_them_first() {
        let mut small = idle_row();
        small.name = "small".into();
        small.size = Some((1_000, false));
        let mut large = idle_row();
        large.name = "large".into();
        large.size = Some((9_000_000_000, false));
        let mut busy = idle_row();
        busy.name = "busy".into();
        busy.size = Some((50_000_000_000, false));
        busy.glance = Some(Ok(glance(1, 0)));
        let mut main = idle_row();
        main.name = "shop".into();
        main.main = true;
        let view = view_of(&[busy, small, main, large], 1, true, NOW);
        let names: Vec<&str> = view.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["large", "small", "busy", "shop"]);
        assert_eq!(
            view.head,
            "4 worktrees in 1 repository: 2 could go, holding 8.4 GB as read so far"
        );
        assert_eq!(view.busy, None);
    }

    #[test]
    fn the_folder_it_lives_under_is_named_as_people_know_it() {
        let home = Some("/home/me");
        let main = "/home/me/src/shop";
        let under = |p: &str| under_of(p, main, "shop", home);
        assert_eq!(
            under("/home/me/src/shop/.claude/worktrees/a1"),
            "shop/.claude/worktrees"
        );
        assert_eq!(under("/home/me/src/shop-wt/fix"), "~/src/shop-wt");
        assert_eq!(under("/home/me/src/shop"), "~/src");
        assert_eq!(
            under_of("/srv/wt/x", main, "shop", home),
            git::shown("/srv/wt")
        );
        assert_eq!(
            under_of(
                "C:/Users/me/shop/.orca/x",
                "C:/Users/me/shop",
                "shop",
                Some(r"C:\Users\me")
            ),
            "shop/.orca"
        );
    }

    #[test]
    fn the_list_reads_every_worktree_of_the_repository_on_the_board_or_not() {
        let (main, linked) = real_repo("list-all");
        // One more, made by some other tool inside the main checkout.
        let other = main.join(".claude").join("worktrees").join("a1");
        let spelled = other.to_string_lossy().to_string();
        run_git(&main, &["worktree", "add", "-q", "-b", "a1", &spelled]);
        std::fs::write(other.join("notes.txt"), "draft\n").unwrap();
        let hub = Hub::new(Clock::real(), || {});
        hub.add_dormant(&linked, None);
        let view = hub.worktrees_for_ctl(true);
        assert_eq!(view.rows.len(), 3, "{view:?}");
        let row = |name: &str| view.rows.iter().find(|r| r.name == name).unwrap().clone();
        // No remote here: no pull request to ask gh for, and none against it.
        assert_eq!(row("a1").pr, "");
        assert_eq!(row("a1").against.unwrap(), "1 changed or new file");
        assert!(
            row("a1").under.ends_with(".claude/worktrees"),
            "{:?}",
            row("a1")
        );
        assert_eq!(row("fix").against.unwrap(), "active today");
        assert_eq!(row("fix").idle, "today");
        assert_eq!(row("shop").against.unwrap(), "the main worktree");
        // Sizes were asked for: each that git was asked about has one.
        assert!(!row("fix").size.is_empty(), "{:?}", row("fix"));
        assert!(view
            .head
            .starts_with("3 worktrees in 1 repository: 0 could go"));
        assert!(!view.head.contains("cannot be told"), "{}", view.head);
        assert!(view.rows.iter().all(|r| r.read));
    }

    #[test]
    fn many_worktrees_are_read_a_few_at_a_time() {
        let (main, linked) = real_repo("list-many");
        for i in 0..12 {
            let dir = main
                .join(".claude")
                .join("worktrees")
                .join(format!("w{i:02}"));
            let spelled = dir.to_string_lossy().to_string();
            run_git(&main, &["worktree", "add", "-q", "--detach", &spelled]);
        }
        let hub = Hub::new(Clock::real(), || {});
        hub.add_dormant(&linked, None);
        let rows = Mutex::new(Vec::new());
        let repos = AtomicUsize::new(0);
        let peak = hub.read_list(
            &hub.list_roots(),
            &rows,
            &AtomicBool::new(false),
            &repos,
            false,
        );
        let rows = rows.into_inner().unwrap();
        assert_eq!(rows.len(), 14);
        assert!(rows
            .iter()
            .filter(|r| r.readable())
            .all(|r| r.glance.is_some()));
        assert!((1..=READERS).contains(&peak), "{peak} at once");
    }
    #[test]
    fn the_window_reads_the_list_on_a_worker_and_stops_when_it_closes() {
        let (_, linked) = real_repo("list-worker");
        let hub = Hub::new(Clock::real(), || {});
        hub.add_dormant(&linked, None);
        let start = std::time::Instant::now();
        hub.open_worktree_list();
        // Opening waited for no git.
        assert!(start.elapsed() < std::time::Duration::from_millis(500));
        assert!(hub.worktree_list_open());
        let view = loop {
            let view = hub.worktrees_view().unwrap();
            if view.busy.is_none() {
                break view;
            }
            assert!(start.elapsed().as_secs() < 30, "{view:?}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert_eq!(view.rows.len(), 2);
        hub.close_worktree_list();
        assert!(hub.worktrees_view().is_none());
    }
}
