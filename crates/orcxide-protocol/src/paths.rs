//! Where the socket of the daemon is.

use std::path::{Path, PathBuf};

/// The directory of the socket and of the lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeDirectory(PathBuf);

impl RuntimeDirectory {
    #[must_use]
    pub const fn new(path: PathBuf) -> Self {
        Self(path)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    #[must_use]
    pub fn socket(&self) -> PathBuf {
        self.0.join("daemon.sock")
    }

    #[must_use]
    pub fn lock(&self) -> PathBuf {
        self.0.join("daemon.lock")
    }
}

/// `$ORCXIDE_RUNTIME_DIR`, else `$XDG_RUNTIME_DIR/orcxide`, else `~/.cache/orcxide/run`.
#[must_use]
pub fn runtime_directory() -> Option<RuntimeDirectory> {
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    variable("ORCXIDE_RUNTIME_DIR")
        .or_else(|| variable("XDG_RUNTIME_DIR").map(|path| path.join("orcxide")))
        .or_else(|| variable("HOME").map(|path| path.join(".cache/orcxide/run")))
        .map(RuntimeDirectory)
}
