//! One window at a time for a profile. A second launch brings the first one forward and ends, as in Orca
//! (`acquireSingleInstanceLock`): two would take the requests of the command line from each other and write the same
//! files.

use std::fs::{self, File};
use std::io;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use crate::requests::{self, Asked};

/// Held by the window for as long as it runs. It is unlocked by name, not only closed with its file: a child that
/// is being started holds a copy of the file until it runs its program.
pub struct Instance(File);

impl Drop for Instance {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            eprintln!("orcxide: the lock of the window could not be released: {error}");
        }
    }
}

/// What a launch is.
pub enum Launch {
    /// The only one: it listens at once, so that what is asked while the window is made is kept for it.
    First(Instance, UnixListener),
    /// Another one is open and was told.
    Told,
}

/// Become the window of `directory`, or pass `request` to the one that is.
pub fn claim(directory: &Path, request: &Asked) -> io::Result<Launch> {
    fs::create_dir_all(directory)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join("window.lock"))?;
    let socket = directory.join("window.sock");
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match lock.try_lock() {
            Ok(()) => {
                let listener = requests::listen(&socket)?;
                return Ok(Launch::First(Instance(lock), listener));
            }
            Err(fs::TryLockError::Error(error)) => return Err(error),
            Err(fs::TryLockError::WouldBlock) => {}
        }
        // The other one may be between taking the lock and listening, or be ending.
        match requests::tell(&socket, request) {
            Ok(()) => return Ok(Launch::Told),
            Err(error) if Instant::now() > until => return Err(io::Error::other(error)),
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_launch_tells_the_first_and_does_not_take_its_socket() {
        let root = std::env::temp_dir().join(format!("orcxide-instance-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let asked = Asked::Launched {
            token: Some("t".to_owned()),
            command: None,
            directory: None,
        };
        let Ok(Launch::First(held, listener)) = claim(&root, &asked) else {
            panic!("the first launch is the only one");
        };
        assert_eq!(requests::take(&listener), [] as [Asked; 0]);
        assert!(matches!(claim(&root, &asked), Ok(Launch::Told)));
        assert_eq!(requests::take(&listener), std::slice::from_ref(&asked));
        // Once it has ended the next one is the first again.
        drop(held);
        drop(listener);
        assert!(matches!(claim(&root, &asked), Ok(Launch::First(..))));
        let _ = fs::remove_dir_all(&root);
    }
}
