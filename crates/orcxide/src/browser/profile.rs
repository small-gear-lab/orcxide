//! Where a profile of the browser lives: in the data directory, so that what was signed in to outlasts the session
//! of the desktop. It used to be in the runtime directory, which goes at logout; a profile found there is moved over.

use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use super::Session;

/// What a running browser and its guard keep in a profile. None of it belongs in a copy.
const OF_A_RUN: [&str; 5] = [
    "DevToolsActivePort",
    "SingletonCookie",
    "SingletonLock",
    "SingletonSocket",
    "orcxide-holders",
];

/// The directory of the profiles under `data`, which only its user may read: it holds what signs in to sites.
pub fn directory(data: &Path) -> Result<PathBuf, String> {
    let directory = data.join("browser");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .and_then(|()| fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)))
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    Ok(directory)
}

/// The directory to use for the profile that was at `old` and belongs at `new`. The one at `old` is moved there, or
/// only copied when `keep` says it is another's too. It is used where it is while its browser runs, and when it cannot
/// be copied: nothing of it is removed before all of it is at `new`.
pub fn settled(old: &Path, new: &Path, keep: bool) -> Result<PathBuf, String> {
    if new.exists() || !old.is_dir() {
        return Ok(new.to_owned());
    }
    let lock = new.with_extension("lock");
    let failed = |error: std::io::Error| format!("{}: {error}", lock.display());
    let locked = fs::File::create(&lock).map_err(failed)?;
    locked.lock().map_err(failed)?;
    // Another may have moved it while this one waited.
    if new.exists() || !old.is_dir() {
        return Ok(new.to_owned());
    }
    if Session::connect(old).is_ok() {
        return Ok(old.to_owned());
    }
    let part = new.with_extension("part");
    // What a copy that was cut off left behind; the lock says nobody is writing it.
    if part.exists() {
        fs::remove_dir_all(&part).map_err(|error| format!("{}: {error}", part.display()))?;
    }
    if copy(old, &part)
        .and_then(|()| fs::rename(&part, new))
        .is_err()
    {
        // Without the room for it, or what it takes to read it, the profile stays the one it was.
        let _ = fs::remove_dir_all(&part);
        return Ok(old.to_owned());
    }
    if !keep {
        // All of it is at its new place: what cannot be removed of the old goes with the session.
        let _ = fs::remove_dir_all(old);
    }
    Ok(new.to_owned())
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if OF_A_RUN.iter().any(|of| name == *of) {
            continue;
        }
        let (source, target) = (entry.path(), to.join(&name));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy(&source, &target)?;
        } else if kind.is_file() {
            fs::copy(&source, &target)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&source)?, &target)?;
        }
        // Sockets and pipes are of a run.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("orcxide-profile-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let old = root.join("run/default");
        fs::create_dir_all(old.join("Default")).expect("directory");
        fs::write(old.join("Default/Cookies"), "signed in").expect("write");
        fs::write(old.join("orcxide-zoom.json"), "{}").expect("write");
        std::os::unix::fs::symlink("host-1", old.join("SingletonLock")).expect("link");
        let new = directory(&root.join("data"))
            .expect("directory")
            .join("default");
        (old, new)
    }

    fn cookies(profile: &Path) -> String {
        fs::read_to_string(profile.join("Default/Cookies")).expect("read")
    }

    #[test]
    fn the_profile_of_the_runtime_directory_is_moved_to_the_data_directory() {
        let (old, new) = scratch("moved");
        assert_eq!(settled(&old, &new, false), Ok(new.clone()));
        assert_eq!(cookies(&new), "signed in");
        assert!(new.join("orcxide-zoom.json").is_file());
        // The lock of the run that was is not one of the runs to come.
        assert!(new.join("SingletonLock").symlink_metadata().is_err());
        assert!(!old.exists());
        let mode = fs::metadata(new.parent().expect("parent")).expect("there");
        assert_eq!(mode.permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn a_profile_that_is_there_is_not_written_over() {
        let (old, new) = scratch("there");
        fs::create_dir_all(new.join("Default")).expect("directory");
        fs::write(new.join("Default/Cookies"), "newer").expect("write");
        assert_eq!(settled(&old, &new, false), Ok(new.clone()));
        assert_eq!(cookies(&new), "newer");
        assert_eq!(cookies(&old), "signed in");
    }

    #[test]
    fn a_profile_is_left_for_the_others_when_the_data_directory_is_of_this_run_only() {
        let (old, new) = scratch("kept");
        assert_eq!(settled(&old, &new, true), Ok(new.clone()));
        assert_eq!(
            (cookies(&new), cookies(&old)),
            ("signed in".into(), "signed in".into())
        );
    }

    #[test]
    fn a_profile_that_cannot_be_copied_stays_in_use() {
        let (old, new) = scratch("stays");
        let locked = old.join("Default/Cookies");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o0)).expect("mode");
        // Root reads it whatever it says.
        if fs::read(&locked).is_err() {
            assert_eq!(settled(&old, &new, false), Ok(old.clone()));
            assert!(!new.exists() && !new.with_extension("part").exists());
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).expect("mode");
        assert_eq!(cookies(&old), "signed in");
    }

    #[test]
    fn a_profile_whose_browser_runs_is_used_where_it_is() {
        let (old, new) = scratch("running");
        let (stand_in, browser) = crate::browser::tests::stand_in("profile-running", Vec::new());
        fs::copy(
            stand_in.join("DevToolsActivePort"),
            old.join("DevToolsActivePort"),
        )
        .expect("copy");
        assert_eq!(settled(&old, &new, false), Ok(old.clone()));
        assert!(!new.exists());
        browser.join().expect("asked");
    }
}
