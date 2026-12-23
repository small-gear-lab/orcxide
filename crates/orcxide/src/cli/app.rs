//! Putting this program where the user and the desktop find it, and taking it away again.

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

/// Where an installation goes.
pub struct Places {
    binary: PathBuf,
    entry: PathBuf,
}

impl Places {
    /// Under `~/.local`, or `XDG_DATA_HOME` for the entry of the desktop.
    fn new(home: &Path, data: Option<OsString>) -> Self {
        let data = data
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        Self {
            binary: home.join(".local/bin/orcxide"),
            entry: data.join("applications/orcxide.desktop"),
        }
    }

    /// Whether what is at these places was put there by this command.
    fn ours(&self) -> bool {
        let mark = format!("X-Orcxide-Binary={}\n", self.binary.display());
        fs::read_to_string(&self.entry).is_ok_and(|entry| entry.contains(&mark))
    }
}

fn entry(binary: &Path) -> String {
    let path = binary.display().to_string();
    // Quoted as the desktop entry rules say, for a home with a space in its name.
    let quoted = path.replace('\\', "\\\\\\\\").replace('"', "\\\\\"");
    format!(
        "[Desktop Entry]\nType=Application\nName=orcxide\nComment=Work with agents in git worktrees\n\
         Exec=\"{quoted}\"\nTerminal=false\nCategories=Development;\nStartupWMClass=orcxide\n\
         X-Orcxide-Binary={path}\n"
    )
}

fn install(from: &Path, places: &Places) -> Result<(), String> {
    let failed = |path: &Path, error: std::io::Error| format!("{}: {error}", path.display());
    if places.binary.exists() && !places.ours() {
        return Err(format!(
            "{} is there and was not installed by this command",
            places.binary.display()
        ));
    }
    for path in [&places.binary, &places.entry] {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory).map_err(|error| failed(directory, error))?;
        }
    }
    // Beside it and then over it: the program that is running keeps its file.
    let next = places.binary.with_extension("next");
    fs::copy(from, &next)
        .and_then(|_| fs::set_permissions(&next, fs::Permissions::from_mode(0o755)))
        .and_then(|()| fs::rename(&next, &places.binary))
        .map_err(|error| failed(&places.binary, error))?;
    fs::write(&places.entry, entry(&places.binary)).map_err(|error| failed(&places.entry, error))
}

fn uninstall(places: &Places) -> Result<(), String> {
    if !places.ours() {
        return Err("there is no installation of this command".to_owned());
    }
    // The entry last: it says that the program is ours.
    for path in [&places.binary, &places.entry] {
        match fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{}: {error}", path.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn run(words: &[String], out: &mut impl Write) -> Result<(), String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("HOME is not set")?;
    let places = Places::new(&home, std::env::var_os("XDG_DATA_HOME"));
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let said = match words[..] {
        ["install"] => {
            let from = std::env::current_exe().map_err(|error| error.to_string())?;
            install(&from, &places)?;
            format!(
                "installed {}\nA daemon that runs keeps the old program until `orcxide daemon restart`.\n",
                places.binary.display()
            )
        }
        ["uninstall"] => {
            uninstall(&places)?;
            "uninstalled; the configuration and what orcxide keeps stay where they are\n".to_owned()
        }
        _ => return Err(super::usage()),
    };
    out.write_all(said.as_bytes())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installation_is_made_updated_and_removed() {
        let root = std::env::temp_dir().join(format!("orcxide-install-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let places = Places::new(&root.join("a home"), None);
        let built = root.join("built");
        fs::write(&built, "one").expect("write");
        assert!(uninstall(&places).is_err());
        install(&built, &places).expect("install");
        fs::write(&built, "two").expect("write");
        install(&built, &places).expect("update");
        assert_eq!(fs::read_to_string(&places.binary).expect("binary"), "two");
        let entry = fs::read_to_string(&places.entry).expect("entry");
        assert!(entry.contains("a home/.local/bin/orcxide\"\n"), "{entry}");
        uninstall(&places).expect("uninstall");
        assert!(!places.binary.exists() && !places.entry.exists());
        // What someone else put there is left alone.
        fs::write(&places.binary, "theirs").expect("write");
        assert!(install(&built, &places).is_err());
        assert_eq!(
            fs::read_to_string(&places.binary).expect("binary"),
            "theirs"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
