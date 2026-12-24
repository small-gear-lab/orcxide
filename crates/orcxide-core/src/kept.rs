//! A list in one file that the window and the command line both change, each under a lock.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// What `file` says; the usual when there is no such file.
///
/// # Errors
///
/// When it cannot be read; such a file is not written over.
pub fn read<T: DeserializeOwned + Default>(file: &Path) -> io::Result<T> {
    match fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

/// Read `file`, let `act` change what it says, and write it in one step for the owner alone. Nothing is written
/// when `act` refuses.
///
/// # Errors
///
/// What `act` says, or why the file cannot be read or written.
pub fn change<T: DeserializeOwned + Default + Serialize, A>(
    file: &Path,
    act: impl FnOnce(&mut T) -> Result<A, String>,
) -> Result<A, String> {
    let failed = |error: io::Error| format!("{}: {error}", file.display());
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    let held = File::create(file.with_extension("lock")).map_err(failed)?;
    held.lock().map_err(failed)?;
    let mut kept = read(file).map_err(failed)?;
    let answer = act(&mut kept)?;
    let beside = file.with_extension("next");
    let text = serde_json::to_vec(&kept).map_err(|error| error.to_string())?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&beside)
        .and_then(|mut opened| opened.write_all(&text))
        .and_then(|()| fs::rename(&beside, file))
        .map_err(failed)?;
    Ok(answer)
}
