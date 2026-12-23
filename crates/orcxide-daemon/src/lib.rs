//! The daemon: it owns the PTYs, so that they live on when the window is closed. See `docs/ARCHITECTURE.md`.

mod client;
mod log;
mod server;

pub use server::serve;
