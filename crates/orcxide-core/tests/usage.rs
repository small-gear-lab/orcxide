//! Against the processes and files of this machine.

use std::fs;
use std::net::TcpListener;
use std::process::Command;

use orcxide_core::{disk_use, running};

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
