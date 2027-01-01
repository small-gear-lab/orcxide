//! Putting text into a window through the clipboard, and holding modifiers over a click.

use std::io::Write as _;
use std::process::{Command, Stdio};
use std::time::Duration;

/// How long the window has to read the clipboard before what was there is put back.
const READ: Duration = Duration::from_millis(500);

/// The programs that read and write the clipboard; stand-ins in tests.
pub struct Clipboard<'a> {
    pub copy: &'a str,
    pub paste: &'a str,
}

pub const WAYLAND: Clipboard<'static> = Clipboard {
    copy: "wl-copy",
    paste: "wl-paste",
};

impl Clipboard<'_> {
    /// What is there, with its type; none when it is empty.
    fn held(&self) -> Option<(String, Vec<u8>)> {
        let asked = |arguments: &[&str]| {
            let done = Command::new(self.paste)
                .args(arguments)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            done.status.success().then_some(done.stdout)
        };
        let types = String::from_utf8(asked(&["--list-types"])?).ok()?;
        // Text is kept as text; anything else in the first of its forms.
        let kind = types
            .lines()
            .find(|kind| kind.starts_with("text/plain"))
            .or_else(|| types.lines().next())?;
        let held = asked(&["--no-newline", "--type", kind])?;
        Some((kind.to_owned(), held))
    }

    fn put(&self, kind: Option<&str>, bytes: &[u8]) -> Result<(), String> {
        let mut command = Command::new(self.copy);
        if let Some(kind) = kind {
            command.args(["--type", kind]);
        }
        let mut program = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("{}: {error}", self.copy))?;
        let written = program.stdin.take().map(|mut input| input.write_all(bytes));
        // It stays behind to serve the clipboard once its input ended.
        let done = program.wait().map_err(|error| error.to_string())?;
        match written {
            Some(Ok(())) if done.success() => Ok(()),
            _ => Err(format!("{} failed", self.copy)),
        }
    }

    /// Have `press` paste `text`, and put back what the clipboard held.
    pub fn paste_text(
        &self,
        text: &str,
        press: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let before = self.held();
        self.put(None, text.as_bytes())?;
        let pressed = press();
        std::thread::sleep(READ);
        match before {
            Some((kind, bytes)) => self.put(Some(&kind), &bytes)?,
            None => {
                let _ = Command::new(self.copy).arg("--clear").status();
            }
        }
        pressed
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::Clipboard;

    #[test]
    fn what_the_clipboard_held_is_put_back() {
        let root = crate::speech::tests::tempfile_directory("paste");
        let held = root.join("held");
        let script = |name: &str, body: String| {
            let path = root.join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("mode");
            path.to_string_lossy().into_owned()
        };
        let file = held.to_string_lossy().into_owned();
        let copy = script("copy", format!("cat > '{file}'"));
        let paste = script(
            "paste",
            format!("[ \"$1\" = --list-types ] && echo text/plain && exit; cat '{file}'"),
        );
        fs::write(&held, "before").expect("held");
        let clipboard = Clipboard {
            copy: &copy,
            paste: &paste,
        };
        let pasted = clipboard.paste_text("after", || {
            assert_eq!(fs::read_to_string(&held).expect("held"), "after");
            Ok(())
        });
        assert_eq!(pasted, Ok(()));
        assert_eq!(fs::read_to_string(&held).expect("held"), "before");
        let _ = fs::remove_dir_all(root);
    }
}
