//! remora: a GPU-drawn home for agent terminals.

pub mod board;
pub mod gpu;
#[cfg(not(target_arch = "wasm32"))]
pub mod icon;
pub mod keys;
pub mod link;
pub mod preview;
pub mod render;

#[cfg(not(target_arch = "wasm32"))]
pub mod app;
#[cfg(not(target_arch = "wasm32"))]
pub mod control;
#[cfg(not(target_arch = "wasm32"))]
pub mod cost;
#[cfg(not(target_arch = "wasm32"))]
pub mod deploy;
#[cfg(target_os = "macos")]
mod dictation;
#[cfg(target_os = "macos")]
mod dock;
#[cfg(not(target_arch = "wasm32"))]
pub mod git;
#[cfg(not(target_arch = "wasm32"))]
pub mod hooks;
#[cfg(not(target_arch = "wasm32"))]
pub mod hub;
#[cfg(not(target_arch = "wasm32"))]
pub mod model;
#[cfg(not(target_arch = "wasm32"))]
pub mod outside;
#[cfg(not(target_arch = "wasm32"))]
pub mod resources;
#[cfg(not(target_arch = "wasm32"))]
pub mod scenario;
#[cfg(not(target_arch = "wasm32"))]
pub mod server;
#[cfg(not(target_arch = "wasm32"))]
pub mod session;
#[cfg(not(target_arch = "wasm32"))]
pub mod shot;
#[cfg(not(target_arch = "wasm32"))]
pub mod signals;
#[cfg(not(target_arch = "wasm32"))]
pub mod team;
pub mod ui;
#[cfg(not(target_arch = "wasm32"))]
pub mod update;

#[cfg(target_arch = "wasm32")]
mod web;

/// The folder in the temp folder where tests keep their files: one per test run, so two
/// runs at once (from two checkouts, or `cargo test` beside `cargo xtask ci`) never
/// remove each other's repositories. The first call takes away the folders of runs that
/// have not touched theirs for a day, so they do not pile up.
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub fn test_dir() -> String {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    let own = format!("remora-test-{}", std::process::id());
    SWEPT.call_once(|| {
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        sweep_test_dirs(&std::env::temp_dir(), &own, day);
    });
    own
}

/// Removes the test folders in `parent` (`remora-test-<pid>`, and the one fixed folder
/// of older checkouts) other than `own` that were last changed at least `older_than` ago.
#[cfg(not(target_arch = "wasm32"))]
fn sweep_test_dirs(parent: &std::path::Path, own: &str, older_than: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let pid = name.strip_prefix("remora-test-");
        let a_run = name == "remora-test"
            || pid.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        if !a_run || name == own {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= older_than);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    #[test]
    fn old_test_runs_leave_but_this_one_and_other_folders_stay() {
        let parent = std::env::temp_dir().join(crate::test_dir()).join("sweep");
        let _ = std::fs::remove_dir_all(&parent);
        let names = [
            "remora-test",
            "remora-test-12",
            "remora-test-34",
            "remora-test-1x",
            "remora-test-",
            "other",
        ];
        for name in names {
            std::fs::create_dir_all(parent.join(name).join("repo")).unwrap();
        }
        super::sweep_test_dirs(&parent, "remora-test-34", std::time::Duration::ZERO);
        let left: Vec<_> = names.iter().filter(|n| parent.join(n).exists()).collect();
        assert_eq!(
            left,
            [
                &"remora-test-34",
                &"remora-test-1x",
                &"remora-test-",
                &"other"
            ]
        );
        // A run still going (changed within the limit) keeps its folder.
        super::sweep_test_dirs(&parent, "", std::time::Duration::from_secs(3600));
        assert!(parent.join("remora-test-34").exists());
        let _ = std::fs::remove_dir_all(&parent);
    }
}
