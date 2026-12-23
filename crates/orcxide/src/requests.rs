//! What the command line asks of the window that is open, over a socket in the runtime directory.

use crate::i18n::tr;
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the window listens.
pub fn socket() -> Option<PathBuf> {
    Some(
        orcxide_protocol::runtime_directory()?
            .path()
            .join("window.sock"),
    )
}

/// Listen for requests. The window that was opened last is the one that is asked.
pub fn listen(socket: &Path) -> std::io::Result<UnixListener> {
    if let Some(directory) = socket.parent() {
        fs::create_dir_all(directory)?;
    }
    let _ = fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Ask the window to show `file`.
pub fn ask(socket: &Path, file: &Path) -> Result<(), String> {
    let mut stream = UnixStream::connect(socket).map_err(|_| tr("no window is open").to_owned())?;
    stream
        .write_all(file.as_os_str().as_encoded_bytes())
        .map_err(|error| error.to_string())
}

/// The files that were asked for since the last look.
pub fn take(listener: &UnixListener) -> Vec<PathBuf> {
    std::iter::from_fn(|| listener.accept().ok())
        .filter_map(|(stream, _)| {
            stream.set_nonblocking(false).ok()?;
            stream
                .set_read_timeout(Some(Duration::from_millis(100)))
                .ok()?;
            let mut said = String::new();
            stream.take(4096).read_to_string(&mut said).ok()?;
            Some(PathBuf::from(said)).filter(|file| file.is_absolute())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_asked_for_arrives() {
        let socket = std::env::temp_dir()
            .join(format!("orcxide-requests-{}", std::process::id()))
            .join("window.sock");
        assert_eq!(
            ask(&socket, Path::new("/a")),
            Err("no window is open".into())
        );
        let listener = listen(&socket).expect("listen");
        assert_eq!(take(&listener), Vec::<PathBuf>::new());
        ask(&socket, Path::new("/a b")).expect("asked");
        ask(&socket, Path::new("relative")).expect("asked");
        assert_eq!(take(&listener), [PathBuf::from("/a b")]);
        fs::remove_dir_all(socket.parent().expect("directory")).expect("remove");
    }
}
