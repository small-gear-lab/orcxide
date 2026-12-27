//! Where a profile of the browser lives: in the data directory, so that what was signed in to outlasts the session
//! of the desktop. It used to be in the runtime directory, which goes at logout; a profile found there is moved over.

use std::fs;
use std::io::Read as _;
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

/// The name of the snap that `program` starts, where snaps are mounted and linked under `snaps`: a command of
/// `snaps/bin`, a file of a snap, a link to one of those, or a script that runs one, as the `chromium-browser` of
/// Ubuntu does.
pub fn snap_of(program: &Path, snaps: &Path) -> Option<String> {
    let mut at = program.to_owned();
    // As many links as the system follows.
    for _ in 0..40 {
        if let Ok(rest) = at.strip_prefix(snaps) {
            let mut parts = rest.components().map(|part| part.as_os_str().to_str());
            let first = parts.next()??;
            let name = if first == "bin" {
                parts.next()??
            } else {
                first
            };
            // A command of a snap with several is `snap.command`.
            return name.split('.').next().map(str::to_owned);
        }
        match fs::read_link(&at) {
            Ok(to) => {
                at = at
                    .parent()
                    .map_or_else(|| to.clone(), |parent| parent.join(&to));
            }
            Err(_) => break,
        }
    }
    of_script(&at, snaps)
}

/// The snap that the script at `file` runs.
fn of_script(file: &Path, snaps: &Path) -> Option<String> {
    let mut start = Vec::new();
    let opened = fs::File::open(file).ok()?;
    opened.take(64 * 1024).read_to_end(&mut start).ok()?;
    let script = std::str::from_utf8(start.strip_prefix(b"#!")?).ok()?;
    let command = format!("{}/", snaps.join("bin").display());
    let lines = script.lines().map(str::trim_start);
    let mut run = lines.filter(|line| !line.starts_with('#'));
    let named = run.find_map(|line| line.split_once(&command))?.1;
    let ends = |c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let name = named.split(ends).next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// Where the data of the browser of the snap `name` is kept for the data directory `data`. A snap writes under no
/// hidden directory of `home`, and `common` of its own is kept over its updates and the sessions of the desktop.
pub fn snap_data(home: &Path, name: &str, data: &Path) -> PathBuf {
    let common = home.join("snap").join(name).join("common/orcxide");
    // Each data directory has profiles of its own, also in the one place of the snap.
    data.strip_prefix(home.join(".local/share/orcxide"))
        .map_or_else(
            |_| {
                let apart = data.to_string_lossy().trim_matches('/').replace('/', "%");
                common.join("at").join(apart)
            },
            |within| common.join(within),
        )
}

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

/// The directory to use for the profile that belongs at `new`, brought there from the data directory, where it is
/// for a browser that is no snap, or else from the runtime directory, where it used to be.
pub fn brought(
    new: &Path,
    in_data: &Path,
    in_runtime: Option<&Path>,
    keep: bool,
) -> Result<PathBuf, String> {
    if new != in_data && !new.exists() && in_data.is_dir() {
        return settled(in_data, new, false);
    }
    in_runtime.map_or_else(|| Ok(new.to_owned()), |old| settled(old, new, keep))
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
    fn a_browser_of_a_snap_is_told_by_where_it_leads() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("orcxide-snap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (snaps, bin) = (root.join("snap"), root.join("bin"));
        fs::create_dir_all(snaps.join("bin")).expect("directory");
        fs::create_dir_all(&bin).expect("directory");
        // As snapd links them: every command of a snap is the program `snap`.
        symlink("/usr/bin/snap", snaps.join("bin/chromium")).expect("link");
        symlink(snaps.join("bin/chromium"), bin.join("linked")).expect("link");
        let script = format!(
            "#!/bin/sh\n# see {0}/bin/other\nexec {0}/bin/chromium \"$@\"\n",
            snaps.display()
        );
        fs::write(bin.join("chromium-browser"), script).expect("write");
        fs::write(
            bin.join("google-chrome"),
            "#!/bin/sh\nexec /opt/chrome \"$@\"\n",
        )
        .expect("write");
        let snap = |program: PathBuf| snap_of(&program, &snaps);
        let chromium = Some("chromium".to_owned());
        assert_eq!(snap(snaps.join("bin/chromium")), chromium);
        assert_eq!(snap(snaps.join("bin/chromium.other")), chromium);
        assert_eq!(
            snap(snaps.join("chromium/current/usr/lib/chrome")),
            chromium
        );
        assert_eq!(snap(bin.join("linked")), chromium);
        assert_eq!(snap(bin.join("chromium-browser")), chromium);
        assert_eq!(snap(bin.join("google-chrome")), None);
        assert_eq!(snap(bin.join("none")), None);
    }

    #[test]
    fn the_profiles_of_a_snap_are_where_it_may_write_and_apart_for_each_data_directory() {
        let home = Path::new("/home/a");
        let of = |data: &str| snap_data(home, "chromium", Path::new(data));
        let common = home.join("snap/chromium/common/orcxide");
        assert_eq!(of("/home/a/.local/share/orcxide"), common);
        assert_eq!(
            of("/home/a/.local/share/orcxide/profiles/work"),
            common.join("profiles/work")
        );
        assert_eq!(of("/srv/orcxide"), common.join("at/srv%orcxide"));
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
    fn a_profile_of_the_data_directory_or_the_runtime_directory_is_brought_to_the_snap() {
        let (old, in_data) = scratch("brought");
        let root = in_data.ancestors().nth(3).expect("root");
        let new = directory(&root.join("snap/common/orcxide"))
            .expect("directory")
            .join("default");
        assert_eq!(brought(&new, &in_data, Some(&old), false), Ok(new.clone()));
        assert_eq!(cookies(&new), "signed in");
        // And from the data directory, which is the later of the two.
        fs::remove_dir_all(&new).expect("removed");
        fs::create_dir_all(in_data.join("Default")).expect("directory");
        fs::write(in_data.join("Default/Cookies"), "later").expect("write");
        assert_eq!(brought(&new, &in_data, Some(&old), false), Ok(new.clone()));
        assert_eq!(cookies(&new), "later");
        assert!(!in_data.exists());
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
