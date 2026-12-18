//! remora: a GPU-drawn home for agent terminals. This is the spike: one live terminal in a
//! native window, the same renderer in a browser, and a frame rendered to an image.

pub mod gpu;
pub mod keys;
pub mod render;

#[cfg(not(target_arch = "wasm32"))]
pub mod app;
#[cfg(not(target_arch = "wasm32"))]
pub mod server;
#[cfg(not(target_arch = "wasm32"))]
pub mod session;
#[cfg(not(target_arch = "wasm32"))]
pub mod shot;

#[cfg(target_arch = "wasm32")]
mod web;
