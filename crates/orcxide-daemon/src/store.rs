//! The files of what outlives the daemon: each written in one step, for its owner alone, and of a bounded size.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The version of what is written. A file of a higher one is left to the program that understands it.
const VERSION: u32 = 1;
/// The largest state that is read or written.
pub const MAX_STATE: u64 = 4 * 1024 * 1024;
const STATE: &str = "state.json";

#[derive(Serialize)]
struct Written<'a, T> {
    version: u32,
    #[serde(flatten)]
    kept: &'a T,
}

#[derive(Deserialize)]
struct Version {
    version: u32,
}

/// A directory of the user alone.
pub struct Store {
    directory: PathBuf,
}

fn make(directory: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    fs::set_permissions(directory, Permissions::from_mode(0o700))
}

/// At most `limit` bytes of a file; an error for a larger one.
fn read_bounded(file: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(file)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// Move the directory out of the way, to a name that nothing has.
fn keep_aside(directory: &Path) -> io::Result<PathBuf> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let mut name = directory.as_os_str().to_owned();
    name.push(format!(".kept-{now}"));
    let mut aside = PathBuf::from(&name);
    let mut count = 1;
    while aside.exists() {
        count += 1;
        let mut next = name.clone();
        next.push(format!("-{count}"));
        aside = next.into();
    }
    fs::rename(directory, &aside)?;
    Ok(aside)
}

impl Store {
    /// The directory and what its state says. A state that is damaged or newer than this program is not written over:
    /// the whole directory is kept aside, and an empty one is begun.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, or the state cannot be read; nothing may be written then.
    pub fn open<T: DeserializeOwned + Default>(directory: PathBuf) -> io::Result<(Self, T)> {
        make(&directory)?;
        let kept = match read_bounded(&directory.join(STATE), MAX_STATE) {
            Ok(bytes) => serde_json::from_slice::<Version>(&bytes)
                .ok()
                .filter(|found| found.version <= VERSION)
                .and_then(|_| serde_json::from_slice(&bytes).ok()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(T::default()),
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => None,
            Err(error) => return Err(error),
        };
        let kept = if let Some(kept) = kept {
            kept
        } else {
            let aside = keep_aside(&directory)?;
            eprintln!(
                "orcxide daemon: what was kept cannot be read, and is now in {}",
                aside.display()
            );
            make(&directory)?;
            T::default()
        };
        Ok((Self { directory }, kept))
    }

    /// The state as it is written.
    pub fn state<T: Serialize>(kept: &T) -> io::Result<Vec<u8>> {
        let written = Written {
            version: VERSION,
            kept,
        };
        serde_json::to_vec(&written).map_err(io::Error::other)
    }

    /// At most `limit` bytes of a file of the directory.
    pub fn read(&self, name: &str, limit: u64) -> io::Result<Vec<u8>> {
        read_bounded(&self.directory.join(name), limit)
    }

    /// The names of the files of the directory.
    pub fn names(&self) -> Vec<String> {
        fs::read_dir(&self.directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect()
    }

    pub fn remove(&self, name: &str) {
        // Looked at again when the daemon starts next.
        let _ = fs::remove_file(self.directory.join(name));
    }

    pub fn write_state(&self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 > MAX_STATE {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.write(STATE, bytes)
    }

    /// Write a file in one step: a reader, also after the machine stopped at any moment, finds the old one or the new.
    pub fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let beside = self.directory.join(format!("{name}.new"));
        match fs::remove_file(&beside) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&beside)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&beside, self.directory.join(name))?;
        File::open(&self.directory)?.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    struct Kept {
        #[serde(default)]
        word: String,
    }

    fn place(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("orcxide-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        path
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("there").permissions().mode() & 0o777
    }

    #[test]
    fn what_is_written_is_read_again_and_is_the_owners_alone() {
        let root = place("own");
        let directory = root.join("sessions");
        let (store, kept) = Store::open::<Kept>(directory.clone()).expect("open");
        assert_eq!(kept, Kept::default());
        let kept = Kept {
            word: "tabs".into(),
        };
        let bytes = Store::state(&kept).expect("state");
        store.write_state(&bytes).expect("written");
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(&directory.join(STATE)), 0o600);
        assert_eq!(Store::open::<Kept>(directory).expect("open").1, kept);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_damaged_newer_or_oversized_state_is_kept_aside() {
        let root = place("aside");
        let directory = root.join("sessions");
        let large = " ".repeat(usize::try_from(MAX_STATE).expect("fits") + 1);
        let contents = ["not json", r#"{"version":2,"word":"new"}"#, &large];
        for (count, content) in contents.iter().enumerate() {
            make(&directory).expect("directory");
            fs::write(directory.join(STATE), content).expect("written");
            assert_eq!(
                Store::open::<Kept>(directory.clone()).expect("open").1,
                Kept::default()
            );
            let aside: Vec<_> = fs::read_dir(&root)
                .expect("root")
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().contains(".kept-"))
                .collect();
            assert_eq!(aside.len(), count + 1);
        }
        let _ = fs::remove_dir_all(root);
    }
}
