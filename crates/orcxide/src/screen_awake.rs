//! `orcxide hold-screen`: keeps the screen from turning off for as long as its standard input is open.
//!
//! The desktop is asked on the session bus, which releases what was asked when the connection goes, also when
//! orcxide dies.

use std::collections::HashMap;
use std::io;
use std::process::ExitCode;

use zbus::blocking::Connection;
use zbus::zvariant::Value;

/// The word that starts this; no user types it.
pub const COMMAND: &str = "hold-screen";

const WHY: &str = "Agents are working";

/// Ask the screen saver of the desktop, or else the portal, which `8` asks not to let the session idle.
fn inhibit(connection: &Connection) -> zbus::Result<()> {
    let saver = connection.call_method(
        Some("org.freedesktop.ScreenSaver"),
        "/org/freedesktop/ScreenSaver",
        Some("org.freedesktop.ScreenSaver"),
        "Inhibit",
        &("orcxide", WHY),
    );
    if saver.is_ok() {
        return Ok(());
    }
    let options: HashMap<&str, Value> = HashMap::from([("reason", WHY.into())]);
    connection
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Inhibit"),
            "Inhibit",
            &("", 8_u32, options),
        )
        .map(drop)
}

pub fn hold() -> ExitCode {
    let held = Connection::session().and_then(|connection| {
        inhibit(&connection)?;
        Ok(connection)
    });
    match held {
        Ok(_connection) => {
            // Nothing is read but the end.
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("orcxide: the screen cannot be kept on: {error}");
            ExitCode::FAILURE
        }
    }
}
