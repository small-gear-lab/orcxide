//! The key that seals the saved passwords: 32 random bytes in the keyring of the desktop, kept and read through
//! `secret-tool`, which gets it on its input. It is never in a file of orcxide, in a log or on a command line.

use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::rand::{SecureRandom as _, SystemRandom};

/// How long the keyring may take, with the person asked to unlock it.
const TIME: Duration = Duration::from_secs(60);
/// What the key is filed under.
const ATTRIBUTES: [&str; 4] = ["service", "orcxide", "account", "browser-passwords"];
const LABEL: &str = "Orcxide browser passwords";

pub const LENGTH: usize = 32;

#[derive(Debug, Clone)]
pub struct Keyring {
    /// `secret-tool`, or what stands in for it in a test.
    pub program: PathBuf,
}

impl Default for Keyring {
    fn default() -> Self {
        Self {
            program: PathBuf::from("secret-tool"),
        }
    }
}

/// What the keyring said of the key.
pub enum Found {
    Key([u8; LENGTH]),
    /// It answered, and holds none.
    None,
}

struct Ran {
    success: bool,
    out: Vec<u8>,
    said: bool,
}

impl Keyring {
    fn run(&self, arguments: &[&str], input: &str) -> Result<Ran, ()> {
        let mut child = Command::new(&self.program)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| ())?;
        if let Some(mut stdin) = child.stdin.take() {
            // One that does not read it says so by how it ends.
            let _ = stdin.write_all(input.as_bytes());
        }
        let deadline = Instant::now() + TIME;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|_| ())? {
                break status;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(());
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        // What it writes is a key and a line or two, which a pipe holds until the end.
        let mut out = Vec::new();
        let mut error = Vec::new();
        if let Some(mut pipe) = child.stdout.take() {
            pipe.read_to_end(&mut out).map_err(|_| ())?;
        }
        if let Some(mut pipe) = child.stderr.take() {
            pipe.read_to_end(&mut error).map_err(|_| ())?;
        }
        Ok(Ran {
            success: status.success(),
            out,
            said: !error.is_empty(),
        })
    }

    /// The key that is there. An error is not the same as none: a new one would leave the passwords unreadable.
    pub fn find(&self) -> Result<Found, ()> {
        let mut arguments = vec!["lookup"];
        arguments.extend(ATTRIBUTES);
        let ran = self.run(&arguments, "")?;
        if !ran.success {
            // `secret-tool` ends so without a word when nothing matches.
            return if ran.said || !ran.out.is_empty() {
                Err(())
            } else {
                Ok(Found::None)
            };
        }
        let text = String::from_utf8(ran.out).map_err(|_| ())?;
        let bytes = STANDARD.decode(text.trim()).map_err(|_| ())?;
        bytes.try_into().map(Found::Key).map_err(|_| ())
    }

    /// Make a key and keep it, and read it back.
    pub fn make(&self) -> Result<[u8; LENGTH], ()> {
        let mut key = [0; LENGTH];
        SystemRandom::new().fill(&mut key).map_err(|_| ())?;
        let mut arguments = vec!["store", "--label", LABEL];
        arguments.extend(ATTRIBUTES);
        if !self.run(&arguments, &STANDARD.encode(key))?.success {
            return Err(());
        }
        match self.find()? {
            Found::Key(kept) if kept == key => Ok(key),
            _ => Err(()),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use super::Keyring;

    /// A `secret-tool` that keeps the value in a file of `directory`. A file `locked` there makes it fail as a
    /// keyring that was not unlocked does.
    pub fn stand_in(directory: &Path) -> Keyring {
        let program = directory.join("secret-tool");
        let script = "#!/bin/sh\nhere=$(dirname \"$0\")\n\
             if [ -e \"$here/locked\" ]; then echo 'secret-tool: Cannot unlock' >&2; exit 1; fi\n\
             case \"$1\" in\n\
             lookup) [ -e \"$here/kept\" ] || exit 1; cat \"$here/kept\" ;;\n\
             store) cat > \"$here/kept\" ;;\n\
             *) exit 2 ;;\n\
             esac\n";
        if !program.exists() {
            fs::write(&program, script).expect("script");
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).expect("mode");
            // A test beside this one that started a program while the script was written holds it open until that
            // program runs, and the script cannot be started until then.
            while std::process::Command::new(&program)
                .status()
                .is_err_and(|error| error.kind() == std::io::ErrorKind::ExecutableFileBusy)
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        Keyring { program }
    }
}
