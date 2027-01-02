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
    crate::stand_in::write(&adb, ADB);
    let world = World {
        sdk: Sdk {
            adb,
            emulator: None,
        },
        state: root.join("state"),
        settings: MobileEmulatorConfig::default(),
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

#[test]
fn a_device_that_was_not_named_is_picked_as_the_settings_say_and_nothing_runs_while_off() {
    let devices = [
        json!({"id": "Pixel", "name": "Pixel", "state": "shutdown", "detail": "avd"}),
        json!({"id": "emulator-5554", "name": "Tablet", "state": "booted", "detail": "emulator"}),
    ];
    let picked = |current, configured| default_device(current, configured, &devices);
    assert_eq!(picked(None, None).as_deref(), Some("emulator-5554"));
    assert_eq!(picked(None, Some("Pixel")).as_deref(), Some("Pixel"));
    assert_eq!(
        picked(Some("emulator-5554"), Some("Pixel")).as_deref(),
        Some("emulator-5554")
    );
    assert_eq!(
        picked(Some("gone"), Some("Pixel")).as_deref(),
        Some("Pixel")
    );
    assert_eq!(default_device(None, None, &[]), None);
    let off = MobileEmulatorConfig {
        enabled: false,
        ..MobileEmulatorConfig::default()
    };
    assert_eq!(
        enabled(&off).expect_err("refused").code,
        "emulator_disabled"
    );
}
