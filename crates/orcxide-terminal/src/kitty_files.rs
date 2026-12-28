// Which files a program may name for a picture, and how they are read, follow Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/runtime/terminal/output/terminal-kitty-file-read.ts
//   src/main/runtime/terminal/output/terminal-kitty-temporary-roots.ts
//   src/shared/terminal/images/terminal-kitty-file.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The file that a sequence of kitty's protocol names instead of sending its bytes. A program that writes to the
//! terminal is not trusted: only a plain file of the workspace or of a temporary folder is read.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::OFlags;

/// The most that is read of a file.
const MOST: u64 = 2 * 1024 * 1024;

/// The folders whose files may be shown in a terminal of `workspace`.
#[must_use]
pub fn roots(workspace: Option<&Path>) -> Vec<PathBuf> {
    workspace
        .map(Path::to_owned)
        .into_iter()
        .chain([std::env::temp_dir(), PathBuf::from("/tmp")])
        .filter_map(|root| fs::canonicalize(root).ok())
        // Not everything, whatever a variable says.
        .filter(|root| root.parent().is_some())
        .collect()
}

/// The bytes of the file that `named` names, from `offset`, `length` of them or all that follow.
pub fn read(named: &[u8], offset: u64, length: Option<u64>, roots: &[PathBuf]) -> Option<Vec<u8>> {
    let named = std::str::from_utf8(named).ok()?;
    let path = Path::new(named);
    if named.len() > 4096 || named.contains('\0') || !path.is_absolute() {
        return None;
    }
    let canonical = fs::canonicalize(path).ok()?;
    if !roots.iter().any(|root| canonical.starts_with(root)) {
        return None;
    }
    let expected = fs::symlink_metadata(&canonical).ok()?;
    if !expected.is_file() || expected.nlink() != 1 {
        return None;
    }
    let mut file: File = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NONBLOCK | OFlags::NOFOLLOW).bits().cast_signed())
        .open(&canonical)
        .ok()?;
    // It is still the file that was looked at.
    let opened = file.metadata().ok()?;
    if !opened.is_file()
        || opened.nlink() != 1
        || (opened.dev(), opened.ino()) != (expected.dev(), expected.ino())
        || fs::canonicalize(path).ok()? != canonical
    {
        return None;
    }
    let wanted = length.unwrap_or_else(|| opened.len().saturating_sub(offset));
    if wanted == 0 || wanted > MOST {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut data = Vec::new();
    file.take(wanted).read_to_end(&mut data).ok()?;
    (data.len() as u64 == wanted).then_some(data)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn only_a_plain_file_of_the_workspace_or_of_a_temporary_folder_is_read() {
        let base = std::env::temp_dir().join(format!("orcxide-kitty-{}", std::process::id()));
        let (inside, outside) = (base.join("inside"), base.join("outside"));
        fs::create_dir_all(&inside).expect("directory");
        fs::create_dir_all(&outside).expect("directory");
        let file = inside.join("picture");
        fs::write(&file, "0123456789").expect("written");
        fs::write(outside.join("secret"), "secret").expect("written");
        symlink(outside.join("secret"), inside.join("link")).expect("link");
        fs::write(inside.join("twice"), "x").expect("written");
        fs::hard_link(inside.join("twice"), inside.join("again")).expect("hard link");

        let roots = [fs::canonicalize(&inside).expect("there")];
        let read = |path: &Path, offset, length| {
            read(path.as_os_str().as_encoded_bytes(), offset, length, &roots)
        };
        assert_eq!(read(&file, 0, None), Some(b"0123456789".to_vec()));
        assert_eq!(read(&file, 2, Some(3)), Some(b"234".to_vec()));
        assert_eq!(read(&file, 8, Some(3)), None);
        for refused in [
            outside.join("secret"),
            inside.join("../outside/secret"),
            inside.join("link"),
            inside.join("twice"),
            inside.clone(),
            PathBuf::from("picture"),
        ] {
            assert_eq!(read(&refused, 0, None), None, "{}", refused.display());
        }
        let big = File::create(inside.join("big")).expect("made");
        big.set_len(MOST + 1).expect("grown");
        assert_eq!(read(&inside.join("big"), 0, None), None);
        fs::remove_dir_all(&base).expect("removed");
    }
}
