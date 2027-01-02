// Which files of a message are fetched, what the agent is told of them and what the sender is told of those that are
// not, follow Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/main/external-conversations/connector-inbound-attachments.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The files that come with a message of a chat app: kept in the home of the bot, and named to the agent.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use super::Attachment;

/// The most files of one message, and the most bytes of one.
const MOST: usize = 4;
pub const MOST_BYTES: u64 = 20 * 1024 * 1024;

/// Why a file was not fetched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfetched {
    TooLarge,
    Failed,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Taken {
    /// One line of the prompt for each file.
    pub lines: Vec<String>,
    /// What the sender is told.
    pub notice: Option<String>,
}

/// A name that can't leave its folder, or end or break its line of the prompt.
fn name(given: &str, picture: bool) -> String {
    let clean: String = given
        .chars()
        .map(|c| match c {
            c if c.is_control() => ' ',
            '/' | '[' | ']' | '\u{2028}' | '\u{2029}' => ' ',
            c => c,
        })
        .collect();
    let mut clean = clean.trim().trim_start_matches('.').to_owned();
    // The names of files are at most 255 bytes; the end of one says what it is.
    while clean.len() > 120 {
        clean.remove(0);
    }
    let clean = clean.trim();
    match clean {
        "" if picture => "image".to_owned(),
        "" => "file".to_owned(),
        clean => clean.to_owned(),
    }
}

/// Write `bytes` as `name` in `directory`, which only the owner reads. A file that is there is not written over.
fn keep(directory: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    for number in 1.. {
        let path = match number {
            1 => directory.join(name),
            number => directory.join(format!("{number}-{name}")),
        };
        let opened = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        match opened {
            Ok(mut file) => {
                file.write_all(bytes)?;
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && number < 100 => {}
            Err(error) => return Err(error),
        }
    }
    unreachable!("the numbers do not end")
}

/// Fetch the files of one message into `directory`.
pub fn take(
    directory: &Path,
    files: &[Attachment],
    fetch: impl Fn(&Attachment) -> Result<Vec<u8>, Unfetched>,
) -> Taken {
    let mut lines = Vec::new();
    let mut notices = Vec::new();
    for file in files.iter().take(MOST) {
        let name = name(&file.name, file.picture);
        let about = |size: Option<u64>| {
            let size = size.map(|size| format!("{size} bytes"));
            let said: Vec<String> = [Some(file.mime.clone()).filter(|m| !m.is_empty()), size]
                .into_iter()
                .flatten()
                .collect();
            if said.is_empty() {
                name.clone()
            } else {
                format!("{name} ({})", said.join(", "))
            }
        };
        let fetched = if file.size.is_some_and(|size| size > MOST_BYTES) {
            Err(Unfetched::TooLarge)
        } else {
            fetch(file)
        };
        let failed = |size: Option<u64>, reason: &str| {
            format!("[file: {}, not attached: {reason}]", about(size))
        };
        let download = || format!("Could not download {name}; please resend it or paste its text.");
        let line = match fetched {
            Ok(bytes) if bytes.is_empty() => {
                notices.push(format!("Skipped empty file {name}."));
                failed(Some(0), "empty file")
            }
            Ok(bytes) if bytes.len() as u64 > MOST_BYTES => {
                notices.push(format!("Skipped {name} (over the 20 MB limit)."));
                failed(Some(bytes.len() as u64), "over the 20 MB limit")
            }
            Ok(bytes) => match keep(directory, &name, &bytes) {
                Ok(path) => {
                    let kind = if file.picture { "image" } else { "file" };
                    format!(
                        "[{kind}: {}, saved at {}]",
                        about(Some(bytes.len() as u64)),
                        path.display()
                    )
                }
                Err(error) => {
                    eprintln!("orcxide: chat app: {error}");
                    notices.push(download());
                    failed(Some(bytes.len() as u64), "could not be saved")
                }
            },
            Err(Unfetched::TooLarge) => {
                notices.push(format!("Skipped {name} (over the 20 MB limit)."));
                failed(file.size, "over the 20 MB limit")
            }
            Err(Unfetched::Failed) => {
                notices.push(download());
                failed(file.size, "could not be downloaded")
            }
        };
        lines.push(line);
    }
    if files.len() > MOST {
        notices.push(format!(
            "Only the first {MOST} attachments were attached; send the rest separately."
        ));
    }
    notices.dedup();
    Taken {
        lines,
        notice: Some(notices.join("\n")).filter(|n| !n.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn file(name: &str) -> Attachment {
        Attachment {
            key: name.to_owned(),
            name: name.to_owned(),
            mime: "text/plain".to_owned(),
            ..Attachment::default()
        }
    }

    #[test]
    fn files_are_kept_under_safe_names_and_the_others_are_said() {
        let root = std::env::temp_dir().join(format!("orcxide-inbound-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let directory = root.join("1");
        let big = Attachment {
            size: Some(MOST_BYTES + 1),
            ..file("big")
        };
        let files = [
            file("../a[1].txt"),
            file("../a[1].txt"),
            big,
            file("gone"),
            file("five"),
        ];
        let taken = take(&directory, &files, |file| match file.name.as_str() {
            "gone" => Err(Unfetched::Failed),
            _ => Ok(b"abc".to_vec()),
        });
        let first = directory.join("a 1 .txt");
        assert_eq!(fs::read(&first).expect("kept"), b"abc");
        assert_eq!(
            taken.lines[0],
            format!(
                "[file: a 1 .txt (text/plain, 3 bytes), saved at {}]",
                first.display()
            )
        );
        assert!(taken.lines[1].contains("2-a 1 .txt"), "{:?}", taken.lines);
        assert_eq!(
            taken.lines[2],
            format!(
                "[file: big (text/plain, {} bytes), not attached: over the 20 MB limit]",
                MOST_BYTES + 1
            )
        );
        assert_eq!(taken.lines.len(), 4);
        assert_eq!(
            taken.notice.as_deref(),
            Some(
                "Skipped big (over the 20 MB limit).\nCould not download gone; please resend it or paste its text.\n\
                 Only the first 4 attachments were attached; send the rest separately."
            )
        );
        let _ = fs::remove_dir_all(&root);
    }
}
