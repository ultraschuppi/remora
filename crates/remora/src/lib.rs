//! remora: a GPU-drawn home for agent terminals.

pub mod board;
pub mod gpu;
pub mod keys;
pub mod render;

#[cfg(not(target_arch = "wasm32"))]
pub mod app;
#[cfg(not(target_arch = "wasm32"))]
pub mod control;
#[cfg(not(target_arch = "wasm32"))]
pub mod cost;
#[cfg(not(target_arch = "wasm32"))]
pub mod deploy;
#[cfg(not(target_arch = "wasm32"))]
pub mod git;
#[cfg(not(target_arch = "wasm32"))]
pub mod hooks;
#[cfg(not(target_arch = "wasm32"))]
pub mod hub;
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
pub mod team;
pub mod ui;
#[cfg(not(target_arch = "wasm32"))]
pub mod update;

#[cfg(target_arch = "wasm32")]
mod web;

/// The folder in the temp folder where tests keep their files: one per test run, so two
/// runs at once (from two checkouts, or `cargo test` beside `cargo xtask ci`) never
/// remove each other's repositories.
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub fn test_dir() -> String {
    format!("remora-test-{}", std::process::id())
}
