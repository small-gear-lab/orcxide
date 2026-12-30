//! The MCP servers in the settings, as they are used in the window.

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
