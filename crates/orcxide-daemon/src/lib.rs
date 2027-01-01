//! The daemon: it owns the PTYs, so that they live on when the window is closed. See `docs/ARCHITECTURE.md`.

mod client;
mod conversation;
mod keeper;
mod log;
pub mod relay;
mod server;
mod store;
mod tail;

pub use server::serve;
