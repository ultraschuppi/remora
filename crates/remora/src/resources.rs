//! A line about what remora itself uses, written to `remora.log` in the state folder once
//! a minute (#82): enough to compare a work day against another app and to spot a leak
//! (memory that grows with uptime or with the number of terminals). No user interface.

use std::io::Write;
use std::path::{Path, PathBuf};

/// How often a line is written.
pub const EVERY_SECS: u64 = 60;
/// How many one-second buckets the chart keeps: two minutes.
pub const RING: usize = 120;
/// How many of them the chart draws: the last half minute, a bar each.
pub const BARS: usize = 30;
/// Past this, output waiting for a frame is lag a person notices, and the chart says so.
pub const LOUD_PAINT_MS: f32 = 100.0;
/// How long a terminal's processes must burn more than one core before its tile says so.
pub const BUSY_SECS: u64 = 30;
/// How often the processes below the terminals are measured: it lists every process.
pub const TREE_EVERY_SECS: u64 = 5;
/// The newest lines kept: a week at one a minute.
pub const KEEP_LINES: usize = 7 * 24 * 60;

/// What remora used at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    /// Resident memory of remora's own process, in MiB.
    pub rss_mb: u64,
    /// CPU since the last sample, in percent of one core (as `ps` and `top` count).
    pub cpu_pct: u32,
    /// Terminals on the board that run.
    pub terminals: usize,
    /// Processes below remora: shells, agents and what they started.
    pub children: usize,
    /// Threads of remora's own process, where the system says (Linux).
    pub threads: Option<usize>,
    /// 95th percentile since the last line of drawing a frame, and of output waiting
    /// for the next frame, in milliseconds. None when no frame was drawn (`serve`, or
    /// an idle window).
    pub frame_p95_ms: Option<f32>,
    pub paint_p95_ms: Option<f32>,
}

/// `2026-12-22T08:00:00Z rss_mb=545 cpu_pct=77 terminals=12 children=31 threads=40`.
pub fn line(at_secs: u64, s: &Sample) -> String {
    let mut line = format!(
        "{} rss_mb={} cpu_pct={} terminals={} children={}",
        utc(at_secs),
        s.rss_mb,
        s.cpu_pct,
        s.terminals,
        s.children
    );
    if let Some(threads) = s.threads {
        line.push_str(&format!(" threads={threads}"));
    }
    if let Some(ms) = s.frame_p95_ms {
        line.push_str(&format!(" frame_p95_ms={ms:.1}"));
    }
    if let Some(ms) = s.paint_p95_ms {
        line.push_str(&format!(" paint_p95_ms={ms:.1}"));
    }
    line
}

/// Seconds since 1970 as `2026-12-22T08:00:00Z`.
pub fn utc(secs: u64) -> String {
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// How long things took since the last log line, in milliseconds (#87): drawing a frame,
/// and output waiting for the next frame. Events, not samples: each frame adds one.
#[derive(Debug, Default)]
pub struct Lag {
    frame_ms: Vec<f32>,
    paint_ms: Vec<f32>,
}

/// The most kept per kind between two log lines; past it, new ones are dropped. A
/// minute at a frame every few milliseconds stays well below.
const LAG_CAP: usize = 100_000;

impl Lag {
    pub fn frame(&mut self, ms: f32) {
        if self.frame_ms.len() < LAG_CAP {
            self.frame_ms.push(ms);
        }
    }

    pub fn paint(&mut self, ms: f32) {
        if self.paint_ms.len() < LAG_CAP {
            self.paint_ms.push(ms);
        }
    }

    /// The 95th percentile of each since the last call, and empties both. None where
    /// nothing happened: an idle board draws no frames, and says so rather than 0.
    pub fn take_p95(&mut self) -> (Option<f32>, Option<f32>) {
        (
            p95(&mut std::mem::take(&mut self.frame_ms)),
            p95(&mut std::mem::take(&mut self.paint_ms)),
        )
    }
}

/// The value 95 in a hundred are at or below (nearest rank).
pub fn p95(values: &mut [f32]) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f32::total_cmp);
    let rank = (values.len() * 95).div_ceil(100).max(1);
    Some(values[rank - 1])
}

impl Lag {
    /// What came since the last call, as it came, and empties both.
    pub fn take(&mut self) -> (Vec<f32>, Vec<f32>) {
        (
            std::mem::take(&mut self.frame_ms),
            std::mem::take(&mut self.paint_ms),
        )
    }
}

/// One second of remora's own load.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bucket {
    /// Percent of one core.
    pub cpu: f32,
    pub rss_mb: u64,
    /// The 95th percentile of output waiting for a frame in this second; None without.
    pub paint_ms: Option<f32>,
}

/// The chart from the newest buckets, oldest first. Bars are CPU, against one core or
/// the most in view if more; the label says the newest CPU and memory, and the 95th
/// percentile of output waiting for a frame over what is in view, where there was any.
/// Loud past `LOUD_PAINT_MS`: a fixed line, so the chart never claims more than it knows.
pub fn meter_view(ring: &std::collections::VecDeque<Bucket>) -> Option<crate::board::Meter> {
    let last = ring.back()?;
    let shown: Vec<&Bucket> = ring.iter().skip(ring.len().saturating_sub(BARS)).collect();
    let top = shown.iter().map(|b| b.cpu).fold(100.0f32, f32::max);
    let bars = shown
        .iter()
        .map(|b| (b.cpu / top).clamp(0.0, 1.0))
        .collect();
    let mut paint: Vec<f32> = shown.iter().filter_map(|b| b.paint_ms).collect();
    let paint = p95(&mut paint);
    let mut label = format!("cpu {}% \u{b7} {}M", last.cpu.round() as u32, last.rss_mb);
    if let Some(ms) = paint {
        label.push_str(&format!(" \u{b7} {}ms", ms.round() as u32));
    }
    Some(crate::board::Meter {
        bars,
        label,
        loud: paint.is_some_and(|ms| ms > LOUD_PAINT_MS),
    })
}

/// What the processes of each terminal burn: a terminal's process and all below it, in
/// percent of one core. `procs` is (process, parent, cpu).
pub fn tree_cpu(top: u32, procs: &[(u32, u32, f32)]) -> f32 {
    let mut sum = procs.iter().find(|p| p.0 == top).map_or(0.0, |p| p.2);
    let mut level = vec![top];
    for _ in 0..16 {
        level = procs
            .iter()
            .filter(|(pid, parent, _)| level.contains(parent) && *pid != top)
            .map(|(pid, _, cpu)| {
                sum += cpu;
                *pid
            })
            .collect();
        if level.is_empty() {
            break;
        }
    }
    sum
}

/// When each terminal's processes went above one core, to say `busy` only after
/// `BUSY_SECS` of it.
#[derive(Debug, Default)]
pub struct Busy {
    since: std::collections::HashMap<u32, u64>,
}

impl Busy {
    /// Takes what terminal `id` burns at `now` (seconds); returns what to say: the
    /// percent once it stayed above one core for `BUSY_SECS`, else None.
    pub fn take(&mut self, id: u32, cpu: f32, now: u64) -> Option<u32> {
        if cpu <= 100.0 {
            self.since.remove(&id);
            return None;
        }
        let since = *self.since.entry(id).or_insert(now);
        (now.saturating_sub(since) >= BUSY_SECS).then_some(cpu.round() as u32)
    }

    /// Forgets terminals that are no longer there.
    pub fn keep(&mut self, ids: &[u32]) {
        self.since.retain(|id, _| ids.contains(id));
    }
}

/// `remora.log`, kept to its newest `keep` lines.
pub struct Log {
    file: PathBuf,
    lines: usize,
    keep: usize,
}

impl Log {
    pub fn open(file: &Path, keep: usize) -> Log {
        let lines = std::fs::read_to_string(file).map_or(0, |t| t.lines().count());
        Log {
            file: file.to_path_buf(),
            lines,
            keep,
        }
    }

    /// Adds a line. Past a tenth over the limit, the oldest lines go, so the file is not
    /// rewritten every minute.
    pub fn append(&mut self, line: &str) -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)?;
        writeln!(file, "{line}")?;
        drop(file);
        self.lines += 1;
        if self.lines > self.keep + self.keep / 10 {
            let text = std::fs::read_to_string(&self.file)?;
            let all: Vec<&str> = text.lines().collect();
            let newest = &all[all.len().saturating_sub(self.keep)..];
            let temp = self.file.with_extension("log.new");
            std::fs::write(&temp, newest.join("\n") + "\n")?;
            std::fs::rename(&temp, &self.file)?;
            self.lines = newest.len();
        }
        Ok(())
    }
}

/// Measures remora's own process. CPU is what was used since the last call, so the
/// first sample after `new` covers the time since then.
/// Measures remora and the processes below it. sysinfo gives a process's CPU over the
/// time since its `System` was last refreshed, so each pace has a `System` of its own: one
/// shared by the second, the five seconds and the minute made the slower figures about
/// five or sixty times too high (#91).
pub struct Meter {
    /// Refreshed every second: the chart.
    second: sysinfo::System,
    /// Every `TREE_EVERY_SECS`: the terminals' process trees.
    trees: sysinfo::System,
    /// Every minute: the log line.
    minute: sysinfo::System,
    me: sysinfo::Pid,
}

impl Meter {
    pub fn new() -> Option<Meter> {
        // Windows multiplies a process's share of the machine by the CPUs this `System`
        // knows, none until it lists them: every process read as about 0%.
        let system = || {
            let mut s = sysinfo::System::new().ok()?;
            s.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
            Some(s)
        };
        let mut meter = Meter {
            second: system()?,
            trees: system()?,
            minute: system()?,
            me: sysinfo::Pid::from_u32(std::process::id()),
        };
        Self::refresh_me(&mut meter.second, meter.me);
        Self::refresh_me(&mut meter.minute, meter.me);
        meter.all_cpu();
        Some(meter)
    }

    fn refresh_me(system: &mut sysinfo::System, me: sysinfo::Pid) {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate};
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[me]),
            true,
            ProcessRefreshKind::nothing().with_memory().with_cpu(),
        );
    }

    /// Own CPU (percent of one core) and memory (MiB) since the last call: cheap, once a
    /// second.
    pub fn own(&mut self) -> Option<(f32, u64)> {
        Self::refresh_me(&mut self.second, self.me);
        let me = self.second.process(self.me)?;
        Some((me.cpu_usage().max(0.0), me.memory() / (1024 * 1024)))
    }

    /// Every process with its parent and its CPU since the last call: (process, parent,
    /// percent of one core). Lists every process on the machine, so not too often.
    /// Threads are left out: on Linux sysinfo lists each one as a process below its own,
    /// whose CPU already counts them, so a tree read each busy thread twice.
    pub fn all_cpu(&mut self) -> Vec<(u32, u32, f32)> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate};
        self.trees.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().without_tasks(),
        );
        self.trees
            .processes()
            .iter()
            .filter(|(_, p)| p.thread_kind().is_none())
            .filter_map(|(pid, p)| Some((pid.as_u32(), p.parent()?.as_u32(), p.cpu_usage())))
            .collect()
    }

    /// A sample now, with the terminals that run given.
    pub fn sample(&mut self, terminals: usize) -> Option<Sample> {
        Self::refresh_me(&mut self.minute, self.me);
        let me = self.minute.process(self.me)?;
        let children = below(self.me.as_u32(), &crate::hooks::processes());
        Some(Sample {
            rss_mb: me.memory() / (1024 * 1024),
            cpu_pct: me.cpu_usage().round().max(0.0) as u32,
            terminals,
            children,
            threads: me.tasks().map(|t| t.len()),
            frame_p95_ms: None,
            paint_p95_ms: None,
        })
    }
}

/// How many processes stand below `top`, at any depth.
pub fn below(top: u32, procs: &[(u32, u32)]) -> usize {
    let mut level = vec![top];
    let mut count = 0;
    // Deep enough for a shell, an agent and what it runs; a loop in the list ends too.
    for _ in 0..16 {
        level = procs
            .iter()
            .filter(|(pid, parent)| level.contains(parent) && *pid != top)
            .map(|(pid, _)| *pid)
            .collect();
        if level.is_empty() {
            break;
        }
        count += level.len();
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_when_and_what_in_words_a_grep_finds() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(1_797_926_400), "2026-12-22T08:00:00Z");
        assert_eq!(
            utc(951_782_400 + 3661),
            "2000-02-29T01:01:01Z",
            "a leap day"
        );
        let s = Sample {
            rss_mb: 545,
            cpu_pct: 77,
            terminals: 12,
            children: 31,
            threads: Some(40),
            frame_p95_ms: None,
            paint_p95_ms: None,
        };
        assert_eq!(
            line(1_797_926_400, &s),
            "2026-12-22T08:00:00Z rss_mb=545 cpu_pct=77 terminals=12 children=31 threads=40"
        );
        let unknown = Sample {
            threads: None,
            ..s.clone()
        };
        assert!(!line(0, &unknown).contains("threads"));
        let drawn = Sample {
            frame_p95_ms: Some(8.0),
            paint_p95_ms: Some(12.5),
            ..s
        };
        assert!(
            line(0, &drawn).ends_with(" threads=40 frame_p95_ms=8.0 paint_p95_ms=12.5"),
            "{}",
            line(0, &drawn)
        );
    }

    #[test]
    fn lag_is_the_95th_percentile_since_the_last_line() {
        assert_eq!(p95(&mut []), None);
        assert_eq!(p95(&mut [7.0]), Some(7.0));
        let mut hundred: Vec<f32> = (1..=100).rev().map(|v| v as f32).collect();
        assert_eq!(p95(&mut hundred), Some(95.0));
        let mut lag = Lag::default();
        for ms in [2.0, 3.0, 40.0] {
            lag.frame(ms);
        }
        lag.paint(5.0);
        assert_eq!(lag.take_p95(), (Some(40.0), Some(5.0)));
        // Emptied: an idle minute says nothing, not 0.
        assert_eq!(lag.take_p95(), (None, None));
    }

    #[test]
    fn the_log_keeps_its_newest_lines() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("resources-log");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("remora.log");
        let mut log = Log::open(&file, 10);
        for i in 0..11 {
            log.append(&format!("line {i}")).unwrap();
        }
        // Up to a tenth over the limit, nothing is rewritten.
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.lines().count(), 11);
        // Past it, the newest ten stay; a later start counts what is there.
        log.append("line 11").unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 10);
        assert_eq!((lines[0], lines[9]), ("line 2", "line 11"));
        assert_eq!(Log::open(&file, 10).lines, 10);
    }

    #[test]
    fn processes_below_count_at_every_depth() {
        // 1 ─ 2 ─ 3 ─ 4, and 1 ─ 5; 9 is elsewhere.
        let procs = [(2, 1), (3, 2), (4, 3), (5, 1), (9, 8)];
        assert_eq!(below(1, &procs), 4);
        assert_eq!(below(3, &procs), 1);
        assert_eq!(below(9, &procs), 0);
        // A loop in the list does not hang.
        assert_eq!(below(1, &[(2, 1), (1, 2)]), 1);
    }

    #[test]
    fn remora_measures_itself() {
        let mut meter = Meter::new().expect("own process");
        let s = meter.sample(3).expect("a sample");
        assert!(s.rss_mb > 0, "{s:?}");
        assert_eq!(s.terminals, 3);
        assert_eq!(s.threads.is_some(), cfg!(target_os = "linux"));
    }

    #[test]
    fn the_chart_shows_the_last_half_minute_and_turns_loud_only_past_its_line() {
        use std::collections::VecDeque;
        assert_eq!(meter_view(&VecDeque::new()), None);
        let mut ring: VecDeque<Bucket> = (0..40)
            .map(|i| Bucket {
                cpu: i as f32,
                rss_mb: 410,
                paint_ms: None,
            })
            .collect();
        let m = meter_view(&ring).unwrap();
        assert_eq!(m.bars.len(), BARS);
        // Against one core while nothing goes above it.
        assert_eq!((m.bars[0], m.bars[BARS - 1]), (0.10, 0.39));
        assert_eq!(m.label, "cpu 39% \u{b7} 410M");
        assert!(!m.loud);
        // Above one core: against the most in view.
        ring.push_back(Bucket {
            cpu: 200.0,
            rss_mb: 412,
            paint_ms: Some(12.0),
        });
        let m = meter_view(&ring).unwrap();
        assert_eq!(m.bars[BARS - 1], 1.0);
        assert_eq!(m.label, "cpu 200% \u{b7} 412M \u{b7} 12ms");
        assert!(!m.loud);
        ring.push_back(Bucket {
            cpu: 5.0,
            rss_mb: 412,
            paint_ms: Some(250.0),
        });
        assert!(meter_view(&ring).unwrap().loud, "past the line");
    }

    #[test]
    fn a_terminal_is_busy_only_after_more_than_a_core_for_half_a_minute() {
        // 10 runs a shell (1%) with an agent (90%) that runs a build (60%); 20 is idle.
        let procs = [
            (10, 1, 1.0),
            (11, 10, 90.0),
            (12, 11, 60.0),
            (20, 1, 0.0),
            (99, 1, 300.0),
        ];
        assert_eq!(tree_cpu(10, &procs), 151.0);
        assert_eq!(tree_cpu(20, &procs), 0.0);
        let mut busy = Busy::default();
        assert_eq!(busy.take(1, 151.0, 100), None, "just started");
        assert_eq!(busy.take(1, 180.0, 120), None);
        assert_eq!(busy.take(1, 180.0, 130), Some(180));
        // A dip below one core starts the count again.
        assert_eq!(busy.take(1, 40.0, 135), None);
        assert_eq!(busy.take(1, 180.0, 140), None);
        busy.keep(&[]);
        assert!(busy.since.is_empty());
    }

    /// Keeps one core busy: run alone, by `burner`, as a process of its own.
    #[test]
    #[ignore = "a helper: spins until killed"]
    fn spin() {
        let mut n = 0u64;
        loop {
            n = std::hint::black_box(n.wrapping_add(1));
        }
    }

    /// A process that keeps one core busy, until it is killed: this test binary, running
    /// `spin` alone. The same on every platform.
    /// A child process that spins one core until it is dropped, also when a test fails.
    struct Burner(std::process::Child);

    impl Drop for Burner {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn burner() -> Burner {
        Burner(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "resources::tests::spin",
                    "--test-threads=1",
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    #[test]
    fn a_tree_read_every_few_seconds_is_not_inflated_by_the_reads_every_second() {
        let mut meter = Meter::new().unwrap();
        let child = burner();
        let pid = child.0.id();
        // Seen once, then the start: on Windows sysinfo's first look at a process sets no
        // starting point, so its second reading counts from boot. A terminal is seen
        // many times; only a new one's first reading is off.
        meter.all_cpu();
        std::thread::sleep(std::time::Duration::from_millis(300));
        meter.all_cpu();
        // The chart's pace in between, as in the hub. Read three times: on a loaded
        // machine (the whole test suite at once) the child can be slow to start
        // spinning, which reads low. Too high is the bug and fails at once.
        let mut seen = Vec::new();
        for _ in 0..3 {
            for _ in 0..10 {
                std::thread::sleep(std::time::Duration::from_millis(250));
                meter.own();
            }
            let cpu = tree_cpu(pid, &meter.all_cpu());
            // One core: about 100%, never the five times that #91 saw.
            assert!(cpu <= 150.0, "one busy process read as {cpu}%");
            seen.push(cpu);
            if cpu >= 25.0 {
                break;
            }
        }
        drop(child);
        assert!(
            seen.iter().any(|cpu| *cpu >= 25.0),
            "one busy process read as {seen:?}%"
        );
    }
}
