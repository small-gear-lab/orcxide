//! Programs that tests write to stand in for others.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

/// Write `script` to `path` as a program that can be run at once.
///
/// A file that this process wrote itself may be "busy" (`ETXTBSY`): a program that another test starts at the same
/// moment holds the handle that wrote it until it has started. So a shell writes it, and only that process ever holds
/// such a handle.
pub fn write(path: impl AsRef<Path>, script: &str) {
    let mut shell = Command::new("/bin/sh")
        .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path.as_ref())
        .stdin(Stdio::piped())
        .spawn()
        .expect("a shell");
    let mut input = shell.stdin.take().expect("its input");
    input.write_all(script.as_bytes()).expect("written");
    drop(input);
    let written = shell.wait().expect("the shell").success();
    assert!(written, "{} was not written", path.as_ref().display());
}
