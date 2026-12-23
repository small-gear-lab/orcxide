//! A directory of records that a test writes.

use std::fs;
use std::path::PathBuf;

use super::{Roots, sessions};

pub(super) struct Place(PathBuf);

impl Place {
    pub fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        Self(root)
    }

    pub fn path(&self, file: &str) -> PathBuf {
        self.0.join(file)
    }

    pub fn roots(&self) -> Roots {
        Roots::under(&self.0)
    }

    pub fn write(&self, file: &str, text: &str) {
        let file = self.path(file);
        fs::create_dir_all(file.parent().expect("a directory")).expect("directory");
        fs::write(file, text).expect("write");
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `agent id [title] directory text` of each session, in the order of agent and id.
pub(super) fn told(roots: &Roots) -> Vec<String> {
    let mut found: Vec<String> = sessions(roots, 100, None)
        .into_iter()
        .map(|s| {
            let directory = s.directory.unwrap_or_default();
            format!(
                "{} {} [{}] {} {}",
                s.agent,
                s.id,
                s.title,
                directory.display(),
                s.text.trim_end()
            )
        })
        .collect();
    found.sort();
    found
}
