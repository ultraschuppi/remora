//! A line about what remora itself uses, written to `remora.log` in the state folder once
//! a minute (#82): enough to compare a work day against another app and to spot a leak
//! (memory that grows with uptime or with the number of terminals). No user interface.

use std::io::Write;
use std::path::{Path, PathBuf};

/// How often a line is written.
pub const EVERY_SECS: u64 = 60;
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
pub struct Meter {
    system: sysinfo::System,
    me: sysinfo::Pid,
}

impl Meter {
    pub fn new() -> Option<Meter> {
        let system = sysinfo::System::new().ok()?;
        let mut meter = Meter {
            system,
            me: sysinfo::Pid::from_u32(std::process::id()),
        };
        meter.refresh();
        Some(meter)
    }

    fn refresh(&mut self) {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate};
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.me]),
            true,
            ProcessRefreshKind::nothing().with_memory().with_cpu(),
        );
    }

    /// A sample now, with the terminals that run given.
    pub fn sample(&mut self, terminals: usize) -> Option<Sample> {
        self.refresh();
        let me = self.system.process(self.me)?;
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
}
