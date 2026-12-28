//! Against the processes and files of this machine.

use std::fs;
use std::net::TcpListener;
use std::process::Command;

use orcxide_core::{Refused, disk_use, running, scan, stop_listener};

#[test]
fn ports_processes_and_size_of_a_workspace_are_seen() {
    let root = std::env::temp_dir().join(format!("orcxide-usage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("inner")).expect("directory");
    let root = root.canonicalize().expect("canonical");

    // A child that inherits a listening socket as its standard input.
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("address").port();
    let mut child = Command::new("sleep")
        .arg("30")
        .current_dir(&root)
        .stdin(std::os::fd::OwnedFd::from(listener))
        .spawn()
        .expect("sleep");
    let found = running(std::slice::from_ref(&root));
    let _ = child.kill();
    let _ = child.wait();
    let here = &found[&root];
    assert_eq!(here.processes, 1);
    assert!(here.ports.contains(&port));
    assert!(here.memory > 0);

    fs::write(root.join("inner/big"), vec![1; 1_000_000]).expect("write");
    fs::hard_link(root.join("inner/big"), root.join("inner/again")).expect("link");
    let all = disk_use(&root, &[]);
    assert!((1_000_000..2_000_000).contains(&all), "{all}");
    assert!(disk_use(&root, &[root.join("inner")]) < 100_000);
    let _ = fs::remove_dir_all(&root);
}

/// A `sleep` in `directory` that holds a listening socket, and the port of it.
fn listening_sleep(directory: &std::path::Path) -> (std::process::Child, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("address").port();
    let child = Command::new("sleep")
        .arg("30")
        .current_dir(directory)
        .stdin(std::os::fd::OwnedFd::from(listener))
        .spawn()
        .expect("sleep");
    (child, port)
}

#[test]
fn only_a_process_of_the_workspace_that_listens_there_is_stopped() {
    let root = std::env::temp_dir().join(format!("orcxide-stop-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for directory in ["mine/inner", "other"] {
        fs::create_dir_all(root.join(directory)).expect("directory");
    }
    let root = root.canonicalize().expect("canonical");
    let (mine, inner, other) = (
        root.join("mine"),
        root.join("mine/inner"),
        root.join("other"),
    );
    let workspaces = [mine.clone(), inner.clone()];

    let (mut theirs, their_port) = listening_sleep(&other);
    let (mut nested, nested_port) = listening_sleep(&inner);
    let (mut own, port) = listening_sleep(&mine);

    let seen = scan(&workspaces);
    let listener = &seen.running[&mine].listeners[0];
    assert_eq!((listener.port, listener.pid), (port, Some(own.id())));
    assert_eq!(listener.process, "sleep");
    assert_eq!(listener.address(), format!("127.0.0.1:{port}"));
    assert!(seen.external.iter().any(|l| l.port == their_port));
    assert!(seen.external.iter().all(|l| l.port != port));

    let stop = |pid, port| stop_listener(&workspaces, &mine, pid, port);
    assert_eq!(stop(theirs.id(), their_port), Err(Refused::NotOwned));
    // A workspace inside another is its own.
    assert_eq!(stop(nested.id(), nested_port), Err(Refused::NotOwned));
    assert_eq!(stop(own.id(), their_port), Err(Refused::Gone));
    assert_eq!(stop(std::process::id(), port), Err(Refused::NotOwned));
    assert!(own.try_wait().expect("status").is_none());

    assert_eq!(stop(own.id(), port), Ok(()));
    let status = own.wait().expect("ended");
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&status),
        Some(15)
    );
    for child in [&mut theirs, &mut nested] {
        assert!(child.try_wait().expect("status").is_none());
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_memory_of_a_terminal_is_that_of_its_session() {
    // A shell that leads a session of its own, with a program under it.
    let mut shell = Command::new("setsid")
        .args(["sh", "-c", "sleep 30 & echo ready; wait"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("setsid");
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(shell.stdout.take().expect("output")),
        &mut line,
    )
    .expect("ready");
    let loads = orcxide_core::terminal_loads(&[shell.id()]);
    let of_session = loads[&shell.id()].memory;
    // The shell and what runs under it.
    assert!(loads[&shell.id()].ticks.len() >= 2);
    let own = std::process::id();
    assert_eq!(orcxide_core::parent_of(shell.id()), Some(own));
    let _ = Command::new("pkill")
        .args(["-s", &shell.id().to_string()])
        .status();
    let _ = shell.wait();
    assert!(of_session > 0);
    assert!(orcxide_core::machine_memory() > of_session);
    assert!(orcxide_core::process_load(own).memory > 0);
}

#[test]
fn the_top_of_a_directory_is_listed_by_size() {
    let root = std::env::temp_dir().join(format!("orcxide-breakdown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let worktree = root.join("worktree");
    let inner = worktree.join("inner");
    let outside = root.join("outside");
    for directory in [&worktree.join("big"), &inner, &outside] {
        std::fs::create_dir_all(directory).expect("directory");
    }
    std::fs::write(worktree.join("big/a"), vec![1; 200_000]).expect("write");
    std::fs::write(worktree.join("small"), vec![1; 10_000]).expect("write");
    std::fs::write(inner.join("b"), vec![1; 500_000]).expect("write");
    std::fs::write(outside.join("c"), vec![1; 900_000]).expect("write");
    std::os::unix::fs::symlink(&outside, worktree.join("link")).expect("link");
    let without = [inner];
    let (total, entries) = orcxide_core::disk_breakdown(&worktree, &without);
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["big", "small", "link"]);
    assert!(entries[0].folder && !entries[2].folder);
    assert!((200_000..400_000).contains(&total), "{total}");
    assert_eq!(total, orcxide_core::disk_use(&worktree, &without));
    let _ = std::fs::remove_dir_all(root);
}
