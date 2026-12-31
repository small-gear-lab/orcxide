//! The MCP servers in the settings, as they are used in the window.

use super::with_project;
use gpui_kit::{AppContext as _, TestAppContext};

use super::{asked, press, workbench};
use crate::workbench::SettingsFiles;

#[gpui_kit::test]
fn a_server_is_renamed_and_edited_but_its_saved_values_stay_where_they_were_given(
    cx: &mut TestAppContext,
) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-mcplaunch-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            let server = crate::mcp::McpServer {
                name: "mine".to_owned(),
                command: Some("npx".to_owned()),
                args: vec!["a server".to_owned()],
                ..crate::mcp::McpServer::default()
            };
            workbench.put_server("mine", Some(&server), cx);
            workbench.open_mcp_details("mine", window, cx);
            workbench.type_launch("theirs", "npx", "-y 'a server'", window, cx);
            workbench.save_launch(window, cx);
        });
    });
    cx.run_until_parked();
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(written.contains("name = \"theirs\""), "{written}");
    assert!(
        written.contains("args = [\"-y\", \"a server\"]"),
        "{written}"
    );
    // Saved values are never handed to another command.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let server = workbench.agents.mcp_servers[0].clone();
            let values = [("TOKEN".to_owned(), "secret".to_owned())].into();
            workbench.keep_moved(&server, values, cx);
            workbench.type_launch("theirs", "other", "", window, cx);
            workbench.save_launch(window, cx);
            assert_eq!(
                workbench.settings.mcp.said.as_deref(),
                Some(
                    "The credential destination changed. Re-enter saved values or remove their rows."
                )
            );
            // A new name takes them along.
            workbench.type_launch("third", "npx", "", window, cx);
            workbench.save_launch(window, cx);
            assert_eq!(workbench.mcp_values("third")["TOKEN"], "secret");
            assert!(workbench.mcp_values("theirs").is_empty());
        });
    });
    // A new address ends a sign-in, which is asked about first.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let server = crate::mcp::McpServer {
                name: "web".to_owned(),
                url: Some("https://one.invalid/mcp".to_owned()),
                ..crate::mcp::McpServer::default()
            };
            workbench.put_server("web", Some(&server), cx);
            let home = workbench.mcp_home().expect("home");
            crate::bot_tools::add_all(
                &home,
                vec![(server, true, crate::bot_tools::Values::new())],
                &[],
            )
            .expect("kept");
            let status = Some(crate::bot_tool_oauth::Status::SignedOut);
            crate::bot_tools::set_sign_in(&home, "web", status).expect("signed");
            workbench.open_mcp_details("web", window, cx);
            workbench.type_launch("web", "https://two.invalid/mcp", "", window, cx);
            workbench.save_launch(window, cx);
        });
    });
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asks first");
    assert!(
        said.contains("one.invalid") && said.contains("sign-in"),
        "{said}"
    );
    assert!(
        std::fs::read_to_string(&user)
            .expect("read")
            .contains("one.invalid")
    );
    press("confirm-launch", cx);
    assert!(
        std::fs::read_to_string(&user)
            .expect("read")
            .contains("two.invalid")
    );
    cx.read_entity(&view, |workbench, _| {
        assert!(!workbench.mcp_signed_in("web"));
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_paste_of_several_servers_adds_them_with_the_values_it_gave(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-mcppaste-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    let paste = r#"{"mcpServers":{
        "web":{"url":"https://host.invalid/mcp","headers":{"Authorization":"Bearer hidden"}},
        "tool":{"command":"run","env":{"TOKEN":"hidden"}}}}"#;
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.open_mcp_form(window, cx);
            let form = workbench.settings.mcp.form.as_ref().expect("the dialog");
            let pasted = form.pasted.clone();
            pasted.update(cx, |input, cx| input.set_value(paste, window, cx));
            workbench.save_mcp_form(window, cx);
            assert!(workbench.settings.mcp.form.is_none());
            assert_eq!(
                workbench.mcp_values("web")["Authorization"],
                "Bearer hidden"
            );
            assert_eq!(workbench.mcp_values("tool")["TOKEN"], "hidden");
        });
    });
    // The values are kept beside the settings, not in them.
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(
        written.contains("web") && written.contains("tool"),
        "{written}"
    );
    assert!(!written.contains("hidden"), "{written}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn opening_the_page_checks_the_servers_and_a_row_offers_what_is_missing(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-mcpopen-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            // A stand-in for `curl`, which is refused.
            let script = "cat >/dev/null; printf '\\n401'";
            workbench.settings.mcp.curl = Some(["sh", "-c", script].map(str::to_owned).into());
            let server = crate::mcp::McpServer {
                name: "web".to_owned(),
                url: Some("https://host.invalid/mcp".to_owned()),
                ..crate::mcp::McpServer::default()
            };
            workbench.put_server("web", Some(&server), cx);
            workbench.open_mcp_page(window, cx);
        });
    });
    let started = std::time::Instant::now();
    loop {
        cx.run_until_parked();
        let found = cx.update(|_, cx| view.update(cx, |this, _| this.mcp_needs_sign_in("web")));
        if found {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "no answer"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_server_is_switched_off_for_one_repository_in_its_settings(cx: &mut TestAppContext) {
    let (view, cx, root, repository) = with_project("mcprepo", cx);
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            let server = crate::mcp::McpServer {
                name: "web".to_owned(),
                url: Some("https://host.invalid/mcp".to_owned()),
                ..crate::mcp::McpServer::default()
            };
            workbench.put_server("web", Some(&server), cx);
            let next = server.with_place(&repository, false);
            workbench.put_server("web", Some(&next), cx);
        });
    });
    cx.read_entity(&view, |workbench, _| {
        let server = &workbench.agents.mcp_servers[0];
        assert!(!server.takes(&repository) && server.takes_later());
        assert_eq!(server.except_directories, std::slice::from_ref(&repository));
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_server_of_a_plugin_is_listed_apart_and_only_who_gets_it_changes(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-mcpfrom-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("plugins/acme")).expect("directory");
    let text = "[[mcp_servers]]\nname = \"local\"\ncommand = \"serve\"\n";
    std::fs::write(root.join("plugins/acme/plugin.toml"), text).expect("write");
    crate::plugins::agree(&root.join("plugins"), "acme", Some(text)).expect("agree");
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.agents.plugin_servers = true;
            workbench.open_mcp_page(window, cx);
            let server = workbench.agents.mcp_servers[0].clone();
            assert!(server.plugin.is_some() && server.name == "local");
            let off = crate::mcp::McpServer {
                off: true,
                ..server
            };
            assert!(workbench.put_server("local", Some(&off), cx));
            assert!(workbench.agents.mcp_servers[0].off);
        });
    });
    cx.run_until_parked();
    // Nothing of it goes into the file of the settings.
    let written = std::fs::read_to_string(&user).unwrap_or_default();
    assert!(!written.contains("local"), "{written}");
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn a_server_added_from_a_projects_settings_is_on_there_alone(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-mcpthere-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let place = root.join("repo");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.open_mcp_form_for(place.clone(), window, cx);
            let form = workbench.settings.mcp.form.as_ref().expect("the dialog");
            let pasted = form.pasted.clone();
            pasted.update(cx, |input, cx| input.set_value("run a tool", window, cx));
            workbench.save_mcp_form(window, cx);
            let added = &workbench.agents.mcp_servers[0];
            assert!(added.takes(&place), "{added:?}");
            assert!(!added.takes(&root.join("other")), "{added:?}");
        });
    });
    let _ = std::fs::remove_dir_all(&root);
}
