//! Files that are shown as pictures, which other programs make when they are installed: the pages of a PDF by
//! `pdftoppm` of poppler, stills of a video that is not played here by `ffmpeg`, a Mermaid diagram by `mmdc`.

use crate::i18n::tr;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The dots per inch of the picture of a page of a PDF, finer than a screen so that it can be made larger.
pub const FINENESS: f32 = 144.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Pdf,
    Video,
    Diagram,
}

impl What {
    /// What a file with the extension `kind` is, when pictures are made of it.
    pub fn of(kind: &str) -> Option<Self> {
        match kind {
            "pdf" => Some(Self::Pdf),
            // The videos that are played are not among them.
            "mkv" | "avi" => Some(Self::Video),
            "mmd" | "mermaid" => Some(Self::Diagram),
            _ => None,
        }
    }

    pub const fn program(self) -> &'static str {
        match self {
            Self::Pdf => "pdftoppm",
            Self::Video => "ffmpeg",
            Self::Diagram => "mmdc",
        }
    }

    const fn missing(self) -> &'static str {
        match self {
            Self::Pdf => "A PDF is shown with pdftoppm of poppler-utils, which is not installed",
            Self::Video => "A video of this kind is shown with ffmpeg, which is not installed",
            Self::Diagram => "A diagram is drawn with mmdc of mermaid-cli, which is not installed",
        }
    }

    fn arguments(self, file: &Path, into: &Path) -> Vec<OsString> {
        let words = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        let mut arguments;
        match self {
            Self::Pdf => {
                let fineness = FINENESS.to_string();
                arguments = words(&["-png", "-cropbox", "-r", &fineness]);
                arguments.extend([file.into(), into.join("page").into()]);
            }
            Self::Video => {
                arguments = words(&["-v", "error", "-nostdin", "-i"]);
                arguments.push(file.into());
                // One still of every five seconds of the first minute.
                arguments.extend(words(&["-vf", "fps=1/5,scale=480:-2", "-frames:v", "12"]));
                arguments.push(into.join("page-%02d.png").into());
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

/// The width and height of every page of a PDF in points, turned as it is shown, by `pdfinfo` of poppler.
pub fn pdf_sizes(program: &OsStr, file: &Path) -> Result<Vec<(f32, f32)>, String> {
    let said = run(
        What::Pdf,
        Command::new(program)
            .args(["-f", "1", "-l", "1000000"])
            .arg(file)
            .env("LC_ALL", "C"),
    )?;
    Ok(sizes(&String::from_utf8_lossy(&said)))
}

fn sizes(said: &str) -> Vec<(f32, f32)> {
    let mut pages: Vec<(f32, f32)> = Vec::new();
    for line in said.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("Page") || words.next().is_none_or(|n| n.parse::<u32>().is_err()) {
            continue;
        }
        match words.next() {
            Some("size:") => {
                let mut number = || words.next().and_then(|word| word.parse::<f32>().ok());
                let width = number();
                if let (Some(width), Some(height)) =
                    (width, words.nth(1).and_then(|w| w.parse().ok()))
                {
                    pages.push((width, height));
                }
            }
            Some("rot:") => {
                let turned = matches!(words.next(), Some("90" | "270"));
                if let Some(page) = pages.last_mut().filter(|_| turned) {
                    *page = (page.1, page.0);
                }
            }
            _ => {}
        }
    }
    pages
}

/// Where the picture of the page `number`, counted from 0, is kept in `into`.
pub fn page_file(into: &Path, number: usize) -> PathBuf {
    into.join(format!("page-{:06}.png", number + 1))
}

/// Make the picture of one page of a PDF. It is there only when it is whole.
pub fn render_page(program: &OsStr, file: &Path, into: &Path, number: usize) -> Result<(), String> {
    fs::create_dir_all(into).map_err(|error| error.to_string())?;
    let page = (number + 1).to_string();
    let whole = page_file(into, number);
    let part = whole.with_extension("part");
    run(
        What::Pdf,
        Command::new(program)
            .args([
                "-png",
                "-cropbox",
                "-singlefile",
                "-r",
                &FINENESS.to_string(),
            ])
            .args(["-f", &page, "-l", &page])
            .arg(file)
            .arg(&part),
    )?;
    let mut made = part.into_os_string();
    made.push(".png");
    fs::rename(made, whole).map_err(|error| error.to_string())
}

/// What `command` prints.
fn run(what: What, command: &mut Command) -> Result<Vec<u8>, String> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => tr(what.missing()).to_owned(),
            _ => error.to_string(),
        })?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(output.stdout)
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
    render_with(what, program, file, into, &[])
}

/// The same, with the words `extra` for the program after those it is always given.
pub fn render_with(
    what: What,
    program: &OsStr,
    file: &Path,
    into: &Path,
    extra: &[OsString],
) -> Result<Vec<PathBuf>, String> {
    let _ = fs::remove_dir_all(into);
    fs::create_dir_all(into).map_err(|error| error.to_string())?;
    run(
        what,
        Command::new(program)
            .args(what.arguments(file, into))
            .args(extra),
    )?;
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
    use super::*;

    #[test]
    fn the_pictures_of_one_file_are_not_taken_for_those_of_another() {
        let base = Path::new("/nowhere/pages");
        assert_ne!(next_directory(base), next_directory(base));
    }

    #[test]
    fn every_page_has_a_size_turned_as_it_is_shown() {
        let said = "Pages:           3\nPage    1 size:  612 x 792 pts (letter)\nPage    1 rot:   0\n\
                    Page    2 size:  612 x 792 pts\nPage    2 rot:   90\nPage    3 size: 100.5 x 50 pts\n\
                    Page    3 rot:   180\nPage size: nonsense\n";
        assert_eq!(sizes(said), [(612.0, 792.0), (792.0, 612.0), (100.5, 50.0)]);
    }

    #[test]
    fn pages_are_listed_in_order_and_a_missing_program_is_said() {
        let base = std::env::temp_dir().join(format!("orcxide-pages-{}", std::process::id()));
        fs::create_dir_all(&base).expect("directory");
        // Stands in for pdftoppm: the last argument is the start of the names.
        let stand_in = base.join("pdftoppm");
        crate::stand_in::write(
            &stand_in,
            "#!/bin/sh\nfor a; do last=$a; done\ntouch \"$last-02.png\" \"$last-01.png\"\n",
        );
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
        assert_eq!(What::of("mkv"), Some(What::Video));
        // What the player plays has no stills.
        assert_eq!(What::of("webm"), None);
        assert_eq!(What::of("rs"), None);
        fs::remove_dir_all(&base).expect("remove");
    }

    #[test]
    fn one_page_is_made_and_is_there_only_when_whole() {
        let base = std::env::temp_dir().join(format!("orcxide-page-{}", std::process::id()));
        fs::create_dir_all(&base).expect("directory");
        let stand_in = base.join("pdftoppm");
        // It writes to the last argument, and fails for the third page.
        crate::stand_in::write(
            &stand_in,
            "#!/bin/sh\nfor a; do last=$a; done\necho x > \"$last.png\"\ncase \"$*\" in *'-f 3'*) exit 1;; esac\n",
        );
        let into = base.join("out");
        let make = |number| render_page(stand_in.as_os_str(), Path::new("/a.pdf"), &into, number);
        make(1).expect("made");
        assert!(page_file(&into, 1).ends_with("page-000002.png"));
        assert!(page_file(&into, 1).exists());
        assert!(make(2).is_err());
        assert!(!page_file(&into, 2).exists(), "half a picture is not shown");
        fs::remove_dir_all(&base).expect("remove");
    }
}
