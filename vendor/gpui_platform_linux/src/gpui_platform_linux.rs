#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

pub use linux::{activate_next_with, current_platform, linux_platform};
