//! `orcxide daemon` and `orcxide daemon stop`.

use std::io::Write as _;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use orcxide_core::Places;
use orcxide_protocol::{
    ClientMessage, ConnectError, Frame, RuntimeDirectory, connect, runtime_directory, write_frame,
};

pub fn command(action: Option<&str>) -> ExitCode {
    let Some(directory) = runtime_directory() else {
        eprintln!("orcxide: no directory for the daemon: set XDG_RUNTIME_DIR");
        return ExitCode::FAILURE;
    };
    let result = match action {
        None => Places::of_user()
            .ok_or_else(|| "there is no home directory".to_owned())
            .and_then(|places| {
                // Ends with the process, when the daemon does.
                thread::spawn(crate::cli::schedule);
                thread::spawn(crate::cli::wake_idle);
                orcxide_daemon::serve(&directory, places).map_err(|error| error.to_string())
            })
            .map(|served| {
                if !served {
                    eprintln!("orcxide: a daemon runs already");
                }
            }),
        Some("stop") => stop(&directory),
        Some("restart") => restart(&directory),
        Some(other) => Err(format!(
            "unknown daemon command {other:?}: expected `stop` or `restart`"
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Nothing can be done when standard error is gone.
            let _ = writeln!(std::io::stderr(), "orcxide: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Stop the daemon, which ends every session, and start a new one.
fn restart(directory: &RuntimeDirectory) -> Result<(), String> {
    stop(directory)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !matches!(connect(directory), Err(ConnectError::Absent(_))) {
        if Instant::now() > deadline {
            return Err("the daemon did not stop".to_owned());
        }
        thread::sleep(Duration::from_millis(10));
    }
    crate::backend::Backend::daemon().map(drop)
}

fn stop(directory: &RuntimeDirectory) -> Result<(), String> {
    match connect(directory) {
        Ok(mut stream) => write_frame(&mut stream, &Frame::message(&ClientMessage::Stop))
            .map_err(|error| error.to_string()),
        Err(ConnectError::Absent(_)) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
