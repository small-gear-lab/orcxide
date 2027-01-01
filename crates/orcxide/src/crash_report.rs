//! What is kept of a crash, for the user to report it. Nothing of it leaves the computer by itself.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A message of a panic is cut here.
const LONGEST: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Crash {
    pub version: String,
    /// Seconds since 1970.
    pub at: u64,
    pub message: String,
    /// The file and line of the source that gave up.
    pub place: String,
    /// The user has answered the question about it.
    #[serde(default)]
    pub seen: bool,
}

/// `text` without the names of home directories.
pub fn without_homes(text: &str, home: Option<&str>) -> String {
    let mut text = match home {
        Some(home) if home.len() > 1 => text.replace(home, "~"),
        _ => text.to_owned(),
    };
    for root in ["/home/", "/Users/", "/run/media/"] {
        while let Some(start) = text.find(root) {
            let name = start + root.len();
            let end = text[name..]
                .find(|c: char| c == '/' || c.is_whitespace() || c == '"' || c == '\'')
                .map_or(text.len(), |at| name + at);
            text.replace_range(start..end, "~");
        }
    }
    text
}

impl Crash {
    pub fn read(file: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(file).ok()?).ok()
    }

    /// Only the user can read it.
    pub fn write(&self, file: &Path) -> std::io::Result<()> {
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)?;
        }
        let bytes = serde_json::to_vec(self)?;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(file)?
            .write_all(&bytes)
    }

    fn new(message: &str, place: &str) -> Self {
        let home = std::env::var("HOME").ok();
        let clean = |text: &str| without_homes(text, home.as_deref());
        Self {
            version: crate::updates::CURRENT.to_owned(),
            at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs()),
            message: clean(message).chars().take(LONGEST).collect(),
            place: clean(place),
            seen: false,
        }
    }
}

/// Keep in `file` what stops the program: a panic of the thread of the window.
pub fn keep_crashes(file: PathBuf) {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() == Some("main") {
            let payload = info.payload();
            let message = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("panic");
            let place = info
                .location()
                .map_or_else(String::new, ToString::to_string);
            // A crash that cannot be kept is still said by the hook before.
            let _ = Crash::new(message, &place).write(&file);
        }
        before(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_no_home_directory() {
        let said =
            "no /srv/u/x and /home/ada/.cargo/registry/lib.rs, \"/Users/bo\" /run/media/cy/disk";
        assert_eq!(
            without_homes(said, Some("/srv/u")),
            "no ~/x and ~/.cargo/registry/lib.rs, \"~\" ~/disk"
        );
    }

    #[test]
    fn a_crash_is_kept_and_read_again() {
        let file = std::env::temp_dir().join(format!("orcxide-crash-{}.json", std::process::id()));
        let crash = Crash::new("boom", "src/main.rs:1:1");
        crash.write(&file).expect("written");
        assert_eq!(Crash::read(&file), Some(crash));
        let _ = fs::remove_file(&file);
    }
}
