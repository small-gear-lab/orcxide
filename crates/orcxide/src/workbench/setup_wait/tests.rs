use std::process::{Command, Stdio};

use orcxide_terminal::SpawnOptions;

use super::gated;

/// What the terminal of a gated `echo started` says once `status` is in the marker.
fn after(status: &str) -> String {
    let marker = std::env::temp_dir().join(format!(
        "orcxide-wait-{status}-{}.setup",
        std::process::id()
    ));
    std::fs::write(&marker, status).expect("write");
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("echo".to_owned(), vec!["started".to_owned()])),
        working_directory: None,
    };
    let (program, arguments) = gated(options, &marker).command.expect("command");
    let ran = Command::new(program)
        .args(arguments)
        .env("SHELL", "true")
        .stdin(Stdio::null())
        .output()
        .expect("bash");
    let _ = std::fs::remove_file(marker);
    [ran.stdout, ran.stderr]
        .map(|out| String::from_utf8_lossy(&out).into_owned())
        .concat()
}

#[test]
fn the_agent_starts_only_after_a_setup_that_succeeded() {
    let started = after("0");
    assert!(started.starts_with("started\n"), "{started}");
    assert!(
        started.contains("Setup finished; starting agent."),
        "{started}"
    );
    let failed = after("3");
    assert!(!failed.contains("started\n"), "{failed}");
    assert!(
        failed.contains("Setup failed (exit 3); skipping agent startup."),
        "{failed}"
    );
}
