//! `orcxide daemon` and `orcxide daemon stop`.

use std::io::Write as _;
use std::process::ExitCode;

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
                orcxide_daemon::serve(&directory, places).map_err(|error| error.to_string())
            })
            .map(|served| {
                if !served {
                    eprintln!("orcxide: a daemon runs already");
                }
            }),
        Some("stop") => stop(&directory),
        Some(other) => Err(format!("unknown daemon command {other:?}: expected `stop`")),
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

fn stop(directory: &RuntimeDirectory) -> Result<(), String> {
    match connect(directory) {
        Ok(mut stream) => write_frame(&mut stream, &Frame::message(&ClientMessage::Stop))
            .map_err(|error| error.to_string()),
        Err(ConnectError::Absent(_)) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
