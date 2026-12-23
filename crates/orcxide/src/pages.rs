//! The pages of a PDF as pictures, made by `pdftoppm` of poppler when it is installed.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How many pages of a long document are made.
pub const MOST: usize = 20;

/// Make pictures of the first pages of `pdf` in `into`, which is emptied first.
pub fn render(program: &OsStr, pdf: &Path, into: &Path) -> Result<Vec<PathBuf>, String> {
    let _ = fs::remove_dir_all(into);
    fs::create_dir_all(into).map_err(|error| error.to_string())?;
    let output = Command::new(program)
        .args(["-png", "-r", "96", "-l", &MOST.to_string()])
        .arg(pdf)
        .arg(into.join("page"))
        .stdin(Stdio::null())
        .output()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => {
                "A PDF is shown with pdftoppm of poppler-utils, which is not installed".to_owned()
            }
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
        let pages =
            render(stand_in.as_os_str(), Path::new("/a.pdf"), &base.join("out")).expect("rendered");
        let names: Vec<_> = pages.iter().filter_map(|p| p.file_name()).collect();
        assert_eq!(names, ["page-01.png", "page-02.png"]);
        let missing = render(
            base.join("none").as_os_str(),
            Path::new("/a.pdf"),
            &base.join("out"),
        );
        assert!(missing.expect_err("missing").contains("poppler"));
        fs::remove_dir_all(&base).expect("remove");
    }
}
