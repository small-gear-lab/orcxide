//! `orcxide daemon` and `orcxide daemon stop`.

use std::io::Write as _;
use std::process::ExitCode;
use std::thread;

use orcxide_core::Places;

use crate::service::Service;

pub fn command(action: Option<&str>) -> ExitCode {
    let Some(service) = Service::of_user() else {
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
                thread::spawn(crate::cli::chat_apps);
                orcxide_daemon::serve(&service.directory, places).map_err(|error| error.to_string())
            })
            .map(|served| {
                if !served {
                    eprintln!("orcxide: a daemon runs already");
                }
            }),
        Some("stop") => service.stop(),
        Some("restart") => restart(&service),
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
fn restart(service: &Service) -> Result<(), String> {
    service.stop()?;
    service.connect().map(drop)
}
