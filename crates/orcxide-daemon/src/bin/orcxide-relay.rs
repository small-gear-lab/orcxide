//! `orcxide-relay`, which orcxide puts on an SSH host to keep the terminals there. See [`orcxide_daemon::relay`].

use std::process::ExitCode;

fn main() -> ExitCode {
    orcxide_daemon::relay::command(std::env::args().skip(1).collect())
}
