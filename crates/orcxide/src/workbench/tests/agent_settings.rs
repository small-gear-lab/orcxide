//! The "Agents" page of the settings.

use super::*;
use gpui_kit::Modifiers;

/// The settings that are open at the agents, with `claude` and `codex` on the search path.
fn agents_page<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
) -> (PathBuf, Entity<Workbench>, &'a mut VisualTestContext) {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    crate::stand_in::write(bin.join("claude"), "#!/bin/sh\n");
    crate::stand_in::write(bin.join("codex"), "#!/bin/sh\n");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(bin.clone().into_os_string());
            this.set_settings_files(Some(super::super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            let section = super::super::settings::Section::Agents;
            this.open_settings_at(section, window, cx);
        });
    });
    cx.simulate_resize(size(px(1200.), px(2400.)));
    cx.run_until_parked();
    (root, view, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let found = cx.debug_bounds(selector);
    let at = found.unwrap_or_else(|| panic!("no {selector}")).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn config(root: &std::path::Path) -> crate::config::Config {
    let text = std::fs::read_to_string(root.join("config.toml")).unwrap_or_default();
    crate::config::Config::parse(&text).expect("settings")
}

#[gpui_kit::test]
fn an_agent_is_turned_off_and_on_again(cx: &mut TestAppContext) {
    let (root, view, cx) = agents_page(cx, "agents-off");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.put_setting("agents.default", Some("codex".into()), window, cx);
        });
    });
    cx.run_until_parked();
    click(cx, "agent-switch-codex");
    let kept = config(&root).agents;
    assert_eq!(kept.disabled, ["codex"]);
    // What is turned off is no longer the default, and is not offered.
    assert_eq!(kept.default, "");
    let offered = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let launches = this.launches();
            launches.iter().filter_map(|l| l.id).collect::<Vec<_>>()
        })
    };
    assert_eq!(offered(cx), ["claude"]);
    click(cx, "agent-switch-codex");
    assert_eq!(config(&root).agents.disabled, Vec::<String>::new());
    assert_eq!(offered(cx), ["claude", "codex"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_command_arguments_and_model_of_an_agent_are_written(cx: &mut TestAppContext) {
    let (root, view, cx) = agents_page(cx, "agents-fields");
    click(cx, "agent-claude");
    assert!(cx.debug_bounds("agent-field-command").is_some());
    assert!(cx.debug_bounds("agent-model").is_some());
    // An effort is offered once there is a model to have it.
    assert!(cx.debug_bounds("agent-effort").is_none());
    click(cx, "agent-field-args");
    cx.simulate_input("--add-dir '/a b'");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let args = |root| config(root).agents.settings["claude"].args.clone();
    assert_eq!(args(&root), ["--add-dir", "/a b"]);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let field = super::super::settings::AgentField::Environment;
            this.keep_agent_field("claude", field, "A=1", window, cx);
            this.put_setting(
                "agents.settings.claude.model",
                Some("opus".into()),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("agent-effort").is_some());
    assert_eq!(config(&root).agents.settings["claude"].env["A"], "1");
    // An emptied field gives the usual value back.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let field = super::super::settings::AgentField::Arguments;
            this.keep_agent_field("claude", field, "", window, cx);
        });
    });
    assert_eq!(args(&root), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_agents_are_looked_for_again_on_the_path_of_the_shell(cx: &mut TestAppContext) {
    let (root, view, cx) = agents_page(cx, "agents-again");
    let more = root.join("more");
    std::fs::create_dir_all(&more).expect("directory");
    crate::stand_in::write(more.join("gemini"), "#!/bin/sh\n");
    let shell = root.join("shell");
    let script = format!(
        "#!/bin/sh\nPATH={}:/usr/bin:/bin\neval \"$2\"\n",
        more.display()
    );
    crate::stand_in::write(&shell, &script);
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.look_for_agents_with(shell.clone().into());
        });
    });
    click(cx, "agents-refresh");
    until(cx, "found", |cx| {
        cx.run_until_parked();
        cx.read_entity(&view, |this, _| {
            this.launches().iter().any(|l| l.id == Some("gemini"))
        })
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_tab_is_named_after_the_first_prompt_when_that_is_on(cx: &mut TestAppContext) {
    let (root, view, cx) = agents_page(cx, "agents-titles");
    let file = root.join("tab-status");
    std::fs::write(file.with_extension("prompt"), "please fix the login bug").expect("prompt");
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            let tab = &mut this.workspaces[0].tabs[0];
            tab.agent = Some("claude".to_owned());
            tab.status_file = Some(file.clone());
        });
    });
    let title = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.read_statuses(window, cx);
                this.tab_title(&this.workspaces[0].tabs[0], 0, cx)
            })
        })
    };
    assert_eq!(title(cx), "Terminal 1", "off by default");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.put_setting("agents.name_tabs", Some(true.into()), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(title(cx), "Fix the login bug");
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.workspaces[0].tabs[0].custom_title = Some("mine".to_owned());
        });
    });
    assert_eq!(title(cx), "mine");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn those_that_keep_their_own_surface_are_named_right_under_the_default(cx: &mut TestAppContext) {
    let (root, view, cx) = agents_page(cx, "agents-kept");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let own = Some("terminal".into());
            this.put_setting("agents.settings.claude.surface", own, window, cx);
            let surface = Some("chat".into());
            this.put_setting("agents.default_surface", surface, window, cx);
        });
    });
    cx.run_until_parked();
    let at = |cx: &mut VisualTestContext, selector: &'static str| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("no {selector}"))
    };
    let follow = at(cx, "agents-follow-surface");
    assert!(follow.top() > at(cx, "setting-agents.default_surface").bottom());
    // Above the list of the agents, however long it is.
    assert!(follow.bottom() < at(cx, "agent-switch-claude").top());
    let next = at(cx, "setting-agents.default_surface").bottom();
    assert!(follow.top() - next < px(100.), "{follow:?} {next:?}");
    let _ = std::fs::remove_dir_all(&root);
}
