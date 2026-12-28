//! All in temporary directories.

use super::*;
use crate::cli::orca::test_call;
use crate::requests::Asked;

fn directory(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-host-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("directory");
    root.canonicalize().expect("path")
}

#[test]
fn another_account_is_selected_only_with_force() {
    let root = directory("accounts");
    let file = root.join("config.toml");
    let written = "# mine\n[[agents.accounts]]\nagent = \"claude\"\nname = \"work\"\ndirectory = \"/w\"\n\
                   [[agents.accounts]]\nagent = \"claude\"\nname = \"home\"\ndirectory = \"/h\"\n";
    fs::write(&file, written).expect("write");
    let call = |words: &[&str]| test_call("account select", &root, words);
    let chosen = |file: &Path| read_config(file).expect("read").agents.selected;
    assert!(select_in(&call(&["none", "--agent", "claude"]), &file).is_err());
    select_in(&call(&["work", "--agent", "claude"]), &file).expect("selected");
    assert_eq!(
        chosen(&file).get("claude").map(String::as_str),
        Some("work")
    );
    let refused = select_in(&call(&["home", "--agent", "claude"]), &file);
    assert_eq!(refused.err().map(|f| f.code), Some("confirmation_required"));
    select_in(&call(&["system", "--agent", "claude", "--force"]), &file).expect("selected");
    assert!(chosen(&file).is_empty());
    assert!(
        fs::read_to_string(&file)
            .expect("read")
            .starts_with("# mine\n")
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_hooks_are_switched_in_a_home_of_their_own_and_off_only_with_force() {
    let root = directory("hooks");
    let places = Places {
        home: root.join("home"),
        config: root.join("home/.config"),
        variables: std::collections::BTreeMap::new(),
    };
    let file = root.join("config.toml");
    let nothing = OsStr::new("");
    let call = |words: &[&str]| test_call("agent hooks off", &root, words);
    let refused = switch_hooks(&call(&[]), false, &places, nothing, &file);
    assert_eq!(refused.err().map(|f| f.code), Some("confirmation_required"));
    assert!(!file.exists());
    let off = switch_hooks(&call(&["--force"]), false, &places, nothing, &file).expect("off");
    assert_eq!(off.text, "Agent status hooks are off.");
    assert!(!read_config(&file).expect("read").agents.status_hooks);
    switch_hooks(&call(&[]), true, &places, nothing, &file).expect("on");
    assert!(read_config(&file).expect("read").agents.status_hooks);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn open_starts_a_window_only_when_none_listens() {
    let root = directory("open");
    let socket = root.join("window.sock");
    // A program of the system that ends at once. One written here could still be open for
    // writing in a child that another test thread has just forked, and then it cannot be run
    // ("Text file busy").
    let ends = Path::new("/bin/false");
    let limit = Duration::from_secs(10);
    let ended = open_with(&socket, ends, limit).err().expect("ended");
    assert!(ended.message.contains("orcxide ended"), "{}", ended.message);
    let _listener = requests::listen(&socket).expect("listen");
    // A window listens, so nothing is started: a missing program would fail.
    let missing = root.join("missing");
    let open = open_with(&socket, &missing, limit).expect("open");
    assert_eq!(open.text, "orcxide is already open.");
    assert_eq!(
        readiness(true, false).text,
        "appRunning: true\nruntimeState: not_running"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_changed_files_are_opened_and_memory_is_told() {
    let root = directory("changed");
    let init = Command::new("git")
        .current_dir(&root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["init", "-q"])
        .status()
        .expect("git");
    assert!(init.success());
    let inside = root.join("sub");
    fs::create_dir_all(&inside).expect("directory");
    fs::write(inside.join("a"), "a\n").expect("write");
    let sockets = directory("changed-socket");
    let socket = sockets.join("window.sock");
    let call = |words: &[&str]| test_call("file open-changed", &inside, words);
    assert!(open_changed_in(&call(&["--mode", "new"]), &socket).is_err());
    assert!(open_changed_in(&call(&[]), &socket).is_err(), "no window");
    let listener = requests::listen(&socket).expect("listen");
    let opened = open_changed_in(&call(&[]), &socket).expect("opened");
    assert_eq!(opened.text, "Opened 1 changed files.");
    let diff = Asked::Diff {
        workspace: top_of(&inside).expect("top"),
        path: "sub/a".to_owned(),
        focus: false,
    };
    assert_eq!(requests::take(&listener), std::slice::from_ref(&diff));
    open_changed_in(&call(&["--mode", "both"]), &socket).expect("opened");
    assert_eq!(
        requests::take(&listener),
        [
            Asked::Open {
                workspace: Some(top_of(&inside).expect("top")),
                path: top_of(&inside).expect("top").join("sub/a"),
                line: None,
                column: None,
                focus: false,
            },
            diff
        ]
    );
    open_changed_in(&call(&["--mode", "both", "--focus"]), &socket).expect("opened");
    assert!(requests::take(&listener).iter().all(|asked| matches!(
        asked,
        Asked::Open { focus: true, .. } | Asked::Diff { focus: true, .. }
    )));

    let proc = sockets.join("proc");
    fs::create_dir_all(proc.join("12")).expect("directory");
    fs::write(
        proc.join("12/status"),
        "Name:\torcxide\nVmRSS:\t  2048 kB\n",
    )
    .expect("write");
    let own = own_processes(&proc, "orcxide");
    assert_eq!(own, [(12, 2 * 1024 * 1024)]);
    let told = measured(&own, &[("/w".into(), 3, 1024 * 1024)]);
    assert_eq!(told.text, "orcxide 12\t2 MB\n/w\t1 MB\t3 processes");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&sockets);
}
