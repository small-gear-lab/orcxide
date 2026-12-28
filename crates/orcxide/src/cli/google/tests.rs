use std::fs;
use std::path::Path;

use orcxide_core::{BotSettings, Bots};
use serde_json::json;

use super::*;
use crate::cli::orca::test_call;
use crate::google::tests::{host, root, signed_in};

/// The commands of a computer with a stand-in of Google and one bot, Scout.
pub fn world(
    name: &str,
    answer: impl Fn(&str, &str, &crate::mcp_bridge::tests::Asked) -> crate::google::tests::Answer
    + Send
    + 'static,
) -> (
    World,
    std::sync::Arc<std::sync::Mutex<Vec<crate::mcp_bridge::tests::Asked>>>,
) {
    let (host, asked) = host(name, answer);
    let bots = Bots::new(root(&format!("{name}-bots")));
    let settings = BotSettings {
        agent: "claude".to_owned(),
        model: None,
        directory: None,
        permissions: None,
        project: None,
        secret_grants: Vec::new(),
        paused: false,
        muted: false,
        notifications: orcxide_core::BotNotifications::default(),
        items_stale: None,
    };
    bots.create("Scout", settings).expect("a bot");
    let world = World {
        host,
        bots,
        caller: Caller::Owner,
    };
    (world, asked)
}

impl World {
    /// The same computer as the chat of Scout sees it.
    pub fn as_scout(&mut self) {
        let bot = self.bots.find("Scout").expect("Scout");
        self.caller = Caller::Bot(Box::new(bot));
    }
}

fn run(
    world: &World,
    command: &str,
    words: &[&str],
    act: fn(&Call, &World) -> Result<Reply, Failure>,
) -> Result<Reply, Failure> {
    act(&test_call(command, Path::new("/"), words), world)
}

#[test]
fn a_bot_uses_google_only_as_far_as_its_owner_lets_it_and_changes_nothing() {
    let (mut world, _) = world("cli-bot", |_, _, _| ("200 OK", json!({})));
    signed_in(&world.host, "work@example.org", 1);
    signed_in(&world.host, "home@example.org", 2);
    world.as_scout();
    assert!(
        world
            .account(None)
            .is_err_and(|f| f.message.starts_with("Google is off for Scout."))
    );
    for (command, words, act) in [
        (
            "google bot",
            &["Scout", "--on"][..],
            bot as fn(&Call, &World) -> _,
        ),
        (
            "google disconnect",
            &["--account", "work@example.org", "--force"],
            disconnect,
        ),
        ("google connect", &[], connect),
        ("google client export", &["--out", "x"], export),
        ("google client import", &["x"], import),
    ] {
        let refused = run(&world, command, words, act).err().expect("refused");
        assert!(
            refused.message.starts_with("Only your owner"),
            "{command}: {}",
            refused.message
        );
    }

    world.caller = Caller::Owner;
    assert!(run(&world, "google bot", &["Scout"], bot).is_err());
    assert!(run(&world, "google bot", &["Scout", "--on", "--off"], bot).is_err());
    assert!(run(&world, "google bot", &["Scout", "--accounts="], bot).is_err());
    let watch = |action, value| crate::cli::bot::github::set(&world.bots, "scout", action, value);
    watch("on", None).expect("watching");
    watch("allow", Some("kim")).expect("allowed");
    let on = run(
        &world,
        "google bot",
        &["Scout", "--accounts", "HOME@example.org"],
        bot,
    )
    .expect("on");
    assert!(
        on.text
            .contains("kim will be able to have Scout read and send"),
        "{}",
        on.text
    );

    world.as_scout();
    assert_eq!(
        world.account(None).expect("its own"),
        Some("home@example.org".to_owned())
    );
    let other = world
        .account(Some("work@example.org"))
        .expect_err("not its own");
    assert!(
        other.message.contains("Scout can't use work@example.org"),
        "{}",
        other.message
    );
    let listed: Vec<String> = world
        .accounts()
        .expect("read")
        .iter()
        .map(|a| a.email.clone())
        .collect();
    assert_eq!(listed, ["home@example.org"]);
    let said = status(&world, false).expect("status");
    assert!(!said.text.contains("work@example.org"), "{}", said.text);
    assert!(
        run(
            &world,
            "google default",
            &["work@example.org"],
            default_account
        )
        .is_err()
    );
}

#[test]
fn a_sign_in_is_lost_and_a_file_written_over_only_with_force() {
    let (world, _) = world("cli-force", |_, _, _| ("200 OK", json!({})));
    signed_in(&world.host, "work@example.org", 1);
    let refused = run(&world, "google disconnect", &[], disconnect)
        .err()
        .expect("refused");
    assert_eq!(refused.code, "confirmation_required");
    assert!(
        world
            .host
            .store
            .account("work@example.org")
            .expect("read")
            .is_some()
    );
    let done = run(&world, "google disconnect", &["--force"], disconnect).expect("gone");
    assert!(
        done.text.starts_with("Removed work@example.org"),
        "{}",
        done.text
    );

    let folder = root("cli-files");
    let file = folder.join("client.json");
    let client = |id: &str| {
        format!(
            r#"{{"installed":{{"client_id":"{id}.apps.googleusercontent.com","client_secret":"s"}}}}"#
        )
    };
    let path = file.to_str().expect("a path");
    fs::write(&file, client("one")).expect("written");
    run(&world, "google client import", &[path], import).expect("imported");
    fs::write(&file, client("two")).expect("written");
    assert!(run(&world, "google client import", &[path], import).is_err());
    run(&world, "google client import", &[path, "--force"], import).expect("replaced");
    fs::write(&file, "mine").expect("written");
    assert!(run(&world, "google client export", &["--out", path], export).is_err());
    assert_eq!(fs::read_to_string(&file).expect("kept"), "mine");
    run(
        &world,
        "google client export",
        &["--out", path, "--force"],
        export,
    )
    .expect("written");
    assert!(
        fs::read_to_string(&file)
            .expect("read")
            .contains("two.apps")
    );
}
