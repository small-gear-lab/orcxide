//! Files that are shown as pictures, which other programs make when they are installed: the pages of a PDF by
//! `pdftoppm` of poppler, stills of a video and the wave of a sound by `ffmpeg`, a Mermaid diagram by `mmdc`.

use crate::i18n::tr;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many pages of a long document are made.
pub const MOST: usize = 20;
/// The dots per inch of the picture of a page of a PDF, finer than a screen so that it can be made larger.
pub const FINENESS: f32 = 144.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Pdf,
    Video,
    Sound,
    Diagram,
}

impl What {
    /// What a file with the extension `kind` is, when pictures are made of it.
    pub fn of(kind: &str) -> Option<Self> {
        match kind {
            "pdf" => Some(Self::Pdf),
            "mp4" | "webm" | "mkv" | "mov" | "avi" => Some(Self::Video),
            "mp3" | "wav" | "ogg" | "flac" | "m4a" | "opus" => Some(Self::Sound),
            "mmd" | "mermaid" => Some(Self::Diagram),
            _ => None,
        }
    }

    pub const fn program(self) -> &'static str {
        match self {
            Self::Pdf => "pdftoppm",
            Self::Video | Self::Sound => "ffmpeg",
            Self::Diagram => "mmdc",
        }
    }

    const fn missing(self) -> &'static str {
        match self {
            Self::Pdf => "A PDF is shown with pdftoppm of poppler-utils, which is not installed",
            Self::Video | Self::Sound => {
                "Sound and video are shown with ffmpeg, which is not installed"
            }
            Self::Diagram => "A diagram is drawn with mmdc of mermaid-cli, which is not installed",
        }
    }

    fn arguments(self, file: &Path, into: &Path) -> Vec<OsString> {
        let words = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        let mut arguments;
        match self {
            Self::Pdf => {
                let fineness = FINENESS.to_string();
                arguments = words(&["-png", "-r", &fineness, "-l", &MOST.to_string()]);
                arguments.extend([file.into(), into.join("page").into()]);
            }
            Self::Video => {
                arguments = words(&["-v", "error", "-nostdin", "-i"]);
                arguments.push(file.into());
                // One still of every five seconds of the first minute.
                arguments.extend(words(&["-vf", "fps=1/5,scale=480:-2", "-frames:v", "12"]));
                arguments.push(into.join("page-%02d.png").into());
            }
            Self::Sound => {
                arguments = words(&["-v", "error", "-nostdin", "-i"]);
                arguments.push(file.into());
                arguments.extend(words(&[
                    "-filter_complex",
                    "showwavespic=s=960x200",
                    "-frames:v",
                    "1",
                ]));
                arguments.push(into.join("page-01.png").into());
            }
            Self::Diagram => {
                arguments = words(&["-i"]);
                arguments.push(file.into());
                arguments.push("-o".into());
                arguments.push(into.join("page-01.png").into());
            }
        }
        arguments
    }
}

/// A directory for the next pictures, under `base`. Each time another one: a picture that was shown is remembered by
/// its path. The one before is removed.
pub fn next_directory(base: &Path) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = |number: usize| base.join(format!("{}-{number}", std::process::id()));
    if let Some(before) = number.checked_sub(1) {
        let _ = fs::remove_dir_all(name(before));
    }
    name(number)
}

/// Make the pictures of `file` in `into`, which is emptied first.
pub fn render(
    what: What,
    program: &OsStr,
    file: &Path,
    into: &Path,
) -> Result<Vec<PathBuf>, String> {
    let _ = fs::remove_dir_all(into);
    fs::create_dir_all(into).map_err(|error| error.to_string())?;
    let output = Command::new(program)
        .args(what.arguments(file, into))
        .stdin(Stdio::null())
        .output()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => tr(what.missing()).to_owned(),
            _ => error.to_string(),
        })?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let mut pages: Vec<PathBuf> = fs::read_dir(into)
        .map_err(|error| error.to_string())?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    // The numbers are padded with zeros.
    pages.sort();
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn the_pictures_of_one_file_are_not_taken_for_those_of_another() {
        let base = Path::new("/nowhere/pages");
        assert_ne!(next_directory(base), next_directory(base));
    }

    #[test]
    fn pages_are_listed_in_order_and_a_missing_program_is_said() {
        let base = std::env::temp_dir().join(format!("orcxide-pages-{}", std::process::id()));
        fs::create_dir_all(&base).expect("directory");
        // Stands in for pdftoppm: the last argument is the start of the names.
        let stand_in = base.join("pdftoppm");
        fs::write(
            &stand_in,
            "#!/bin/sh\nfor a; do last=$a; done\ntouch \"$last-02.png\" \"$last-01.png\"\n",
        )
        .expect("write");
        fs::set_permissions(&stand_in, fs::Permissions::from_mode(0o755)).expect("mode");
        let pages = render(
            What::Pdf,
            stand_in.as_os_str(),
            Path::new("/a.pdf"),
            &base.join("out"),
        )
        .expect("rendered");
        let names: Vec<_> = pages.iter().filter_map(|p| p.file_name()).collect();
        assert_eq!(names, ["page-01.png", "page-02.png"]);
        let missing = render(
            What::Pdf,
            base.join("none").as_os_str(),
            Path::new("/a.pdf"),
            &base.join("out"),
        );
        assert!(missing.expect_err("missing").contains("poppler"));
        assert_eq!(What::of("webm"), Some(What::Video));
        assert_eq!(What::of("rs"), None);
        let sound = What::Sound.arguments(Path::new("/a.ogg"), Path::new("/out"));
        assert!(sound.contains(&"showwavespic=s=960x200".into()));
        fs::remove_dir_all(&base).expect("remove");
    }
}
