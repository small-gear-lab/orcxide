use std::os::unix::fs::PermissionsExt as _;

use super::*;
use crate::cli::orca::test_call;

/// An `adb` that writes down what it was asked and answers as a device would.
const ADB: &str = r#"#!/bin/sh
echo "$*" >> "$(dirname "$0")/asked"
case "$*" in
  "devices -l") printf 'List of devices attached\nemulator-5554 device model:sdk\n' ;;
  *"emu avd name") printf 'Pixel\nOK\n' ;;
  *"getprop sys.boot_completed") echo 1 ;;
  *"dumpsys window displays") printf 'mDisplayId=0\n cur=1000x2000\n' ;;
  *"wm size") echo 'Physical size: 1000x2000' ;;
  *"cat /sdcard/window_dump.xml") echo '<hierarchy rotation="0"><node text="Sign in" bounds="[0,0][200,200]"/></hierarchy>' ;;
esac
"#;

#[test]
fn an_attached_device_is_driven_and_shut_down_only_with_force() {
    let root = std::env::temp_dir().join(format!("orcxide-emulator-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("directory");
    let adb = root.join("adb");
    fs::write(&adb, ADB).expect("written");
    fs::set_permissions(&adb, fs::Permissions::from_mode(0o755)).expect("executable");
    let world = World {
        sdk: Sdk {
            adb,
            emulator: None,
        },
        state: root.join("state"),
    };
    let call = |command: &str, words: &[&str]| test_call(command, &root, words);
    let run = |what: &str, words: &[&str]| {
        on_device(
            &world,
            &call(&format!("emulator {what}"), words),
            &root,
            what,
        )
    };
    let code = |reply: Result<Reply, Failure>| reply.err().expect("refused").code;

    assert_eq!(code(run("ax", &[])), "emulator_no_active");
    attach(&world, &call("emulator attach", &["Pixel"]), root.clone()).expect("attached");
    run("tap", &["0.5", "0.5"]).expect("tapped");
    run("tap", &["--label", "Sign in"]).expect("found");
    assert_eq!(
        code(run("tap", &["--label", "Nowhere"])),
        "emulator_element_not_found"
    );
    run("type", &["a%s b"]).expect("typed");
    assert_eq!(code(run("type", &["é"])), "emulator_unsupported");
    run("key", &["Esc"]).expect("pressed");
    assert_eq!(
        code(shutdown(&world, &call("emulator shutdown", &[]), &root)),
        "confirmation_required"
    );
    let asked = fs::read_to_string(root.join("asked")).expect("asked");
    for wanted in [
        "-s emulator-5554 shell input tap 500 1000",
        "-s emulator-5554 shell input tap 100 100",
        "-s emulator-5554 shell input text 'a%'",
        "-s emulator-5554 shell input text 's%sb'",
        "-s emulator-5554 shell input keyevent 111",
    ] {
        assert!(
            asked.lines().any(|line| line == wanted),
            "{wanted}\n{asked}"
        );
    }
    assert!(!asked.contains("emu kill"));
    shutdown(&world, &call("emulator shutdown", &["--force"]), &root).expect("shut down");
    assert_eq!(code(run("ax", &[])), "emulator_no_active");
    let _ = fs::remove_dir_all(&root);
}
