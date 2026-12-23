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

/// The part of a path that keeps the profile `$ORCXIDE_PROFILE` apart: empty without one, and absent for a name that
/// would lead elsewhere.
#[must_use]
pub fn profile_part(chosen: Option<&str>) -> Option<PathBuf> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    match chosen {
        None | Some("") => Some(PathBuf::new()),
        Some(name) if name.chars().all(plain) => Some(Path::new("profiles").join(name)),
        Some(_) => None,
    }
}

/// [`profile_part`] of `$ORCXIDE_PROFILE`.
#[must_use]
pub fn profile() -> Option<PathBuf> {
    let chosen = std::env::var_os("ORCXIDE_PROFILE");
    match chosen {
        Some(name) => profile_part(Some(name.to_str()?)),
        None => profile_part(None),
    }
}

/// `$ORCXIDE_RUNTIME_DIR`, else `$XDG_RUNTIME_DIR/orcxide`, else `~/.cache/orcxide/run`; the last two with [`profile`] under them.
#[must_use]
pub fn runtime_directory() -> Option<RuntimeDirectory> {
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    variable("ORCXIDE_RUNTIME_DIR")
        .or_else(|| {
            variable("XDG_RUNTIME_DIR")
                .map(|path| path.join("orcxide"))
                .or_else(|| variable("HOME").map(|path| path.join(".cache/orcxide/run")))
                .zip(profile())
                .map(|(path, profile)| path.join(profile))
        })
        .map(RuntimeDirectory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_a_plain_name() {
        assert_eq!(profile_part(None), Some(PathBuf::new()));
        assert_eq!(profile_part(Some("work")), Some("profiles/work".into()));
        assert_eq!(profile_part(Some("../x")), None);
    }
}
