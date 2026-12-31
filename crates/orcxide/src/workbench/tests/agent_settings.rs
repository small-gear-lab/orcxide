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

#[gpui_kit::test]
fn an_agent_of_the_user_is_added_edited_and_removed_after_a_question(cx: &mut TestAppContext) {
    let (root, view, cx) = agents_page(cx, "agents-custom");
    click(cx, "custom-add");
    click(cx, "custom-kind-cli");
    click(cx, "custom-name");
    cx.simulate_input("Helper");
    click(cx, "custom-save");
    // Without a command there is nothing to start.
    assert!(cx.debug_bounds("custom-error").is_some());
    click(cx, "custom-command");
    cx.simulate_input("claude");
    click(cx, "custom-arguments");
    cx.simulate_input("--profile 'work one'");
    click(cx, "custom-save");
    let kept = config(&root).agents.custom;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].id, "helper");
    assert_eq!(kept[0].command, ["claude", "--profile", "work one"]);
    let offered = cx.read_entity(&view, |this, _| {
        let launches = this.launches();
        launches.iter().any(|l| l.name == "Helper")
    });
    assert!(offered);

    click(cx, "custom-edit-0");
    click(cx, "custom-arguments");
    cx.simulate_input(" -v");
    click(cx, "custom-advanced");
    click(cx, "custom-icon");
    cx.simulate_input("http://example.com/a.png");
    click(cx, "custom-save");
    // Only an address that cannot be read on the way is taken.
    assert!(cx.debug_bounds("custom-error").is_some());
    click(cx, "custom-icon");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("data:image/svg+xml;base64,PHN2Zz4=");
    click(cx, "custom-save");
    let icon = config(&root).agents.custom[0].icon.clone();
    assert_eq!(icon.as_deref(), Some("data:image/svg+xml;base64,PHN2Zz4="));
    let kept = config(&root).agents.custom;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].command.last().map(String::as_str), Some("-v"));

    click(cx, "custom-remove-0");
    let asked = cx.read_entity(&view, |this, _| {
        let asked = this.confirmation.as_ref().expect("a question");
        format!("{} {:?}", asked.title, asked.lines)
    });
    assert!(asked.contains("Helper"), "{asked}");
    assert!(asked.contains("claude --profile"), "{asked}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(config(&root).agents.custom.len(), 1);
    click(cx, "custom-remove-0");
    click(cx, "custom-remove-confirm");
    assert_eq!(config(&root).agents.custom, []);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_a_program_says_of_itself_is_taken_where_no_hooks_tell_it(cx: &mut TestAppContext) {
    use orcxide_terminal::ProgramState;
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-program-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let file = root.join("status");
    let told = |agent: &str, state: ProgramState, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let pane = this.tab().expect("tab").active;
                this.tab_mut().expect("tab").agent = Some(agent.to_owned());
                this.panes.get_mut(&pane).expect("pane").status_file = Some(file.clone());
                this.program_said(pane, state, None, window, cx);
            });
        });
        std::fs::read_to_string(&file).unwrap_or_default()
    };
    // What its hooks have just said stands against the sequences.
    crate::status::heard_hook(&file).expect("heard");
    assert_eq!(told("claude", ProgramState::Working, cx), "");
    std::fs::remove_file(file.with_extension("hooked")).expect("removed");
    // An agent of the list whose hooks say nothing is heard by its sequences.
    assert_eq!(told("claude", ProgramState::Working, cx), "working");
    assert_eq!(told("claude", ProgramState::Clear, cx), "running");
    std::fs::remove_file(&file).expect("removed");
    assert_eq!(told("hands", ProgramState::Idle, cx), "");
    assert_eq!(told("hands", ProgramState::Working, cx), "working");
    assert_eq!(told("hands", ProgramState::Blocked, cx), "waiting");
    assert_eq!(told("hands", ProgramState::Idle, cx), "done");
    assert_eq!(told("hands", ProgramState::Clear, cx), "done");
    assert_eq!(told("hands", ProgramState::Working, cx), "working");
    assert_eq!(told("hands", ProgramState::Clear, cx), "running");
    let report = |json: &str, ended: bool, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let pane = this.tab().expect("tab").active;
                if ended {
                    this.program_ended(pane, window, cx);
                } else {
                    this.agent_reported(pane, json, window, cx);
                }
            });
        });
        std::fs::read_to_string(&file).unwrap_or_default()
    };
    let asks = r#"{"state":"blocked","toolName":"Bash","toolInput":"ls"}"#;
    assert_eq!(report(asks, false, cx), "waiting");
    assert_eq!(report("", true, cx), "running");
    assert_eq!(report("not a report", false, cx), "running");
    let working = r#"{"state":"working","prompt":"Tidy up"}"#;
    assert_eq!(report(working, false, cx), "working");
    assert_eq!(crate::said::last_request(&file).as_deref(), Some("Tidy up"));
    let done = r#"{"state":"done","interrupted":true}"#;
    assert_eq!(report(done, false, cx), "done");
    // A finished turn outlives its program.
    assert_eq!(report("", true, cx), "done");
    let part = |id: &str, state: ProgramState, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                let pane = this.tab().expect("tab").active;
                this.program_part(pane, id, state, "lookup", cx);
            });
        });
        let running = crate::subagents::running(&file);
        running.into_iter().map(|one| one.id).collect::<Vec<_>>()
    };
    assert_eq!(part("a", ProgramState::Working, cx), ["a"]);
    assert_eq!(part("a/b", ProgramState::Blocked, cx), ["a", "a/b"]);
    assert_eq!(part("c", ProgramState::Working, cx), ["a", "a/b", "c"]);
    assert_eq!(part("a", ProgramState::Done, cx), ["c"]);
    assert_eq!(report("", true, cx), "done");
    assert_eq!(part("c", ProgramState::Idle, cx), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_agent_of_the_protocol_is_added_and_opens_as_a_chat(cx: &mut TestAppContext) {
    let (root, view, cx) = agents_page(cx, "agents-acp");
    click(cx, "custom-add");
    click(cx, "custom-name");
    cx.simulate_input("Vibe");
    click(cx, "custom-command");
    cx.simulate_input("claude");
    click(cx, "custom-arguments");
    cx.simulate_input("acp");
    click(cx, "custom-advanced");
    click(cx, "custom-full-access");
    cx.simulate_input("--yes");
    // A program that does not speak the protocol fails the check, which nothing is saved by.
    cx.executor().allow_parking();
    click(cx, "custom-test");
    assert!(cx.debug_bounds("custom-test-failed").is_some());
    assert_eq!(config(&root).agents.acp, []);
    click(cx, "custom-save");
    let kept = config(&root).agents.acp;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].command, ["claude", "acp"]);
    assert_eq!(kept[0].full_access_args, ["--yes"]);
    let (arguments, chat, bots) = cx.read_entity(&view, |this, _| {
        let mut launch = (this.launches().into_iter())
            .find(|l| l.key.as_deref() == Some("vibe"))
            .expect("offered");
        let mut agents = this.agents.clone();
        agents.permissions = orcxide_core::Permissions::FullAccess;
        launch.prompt = Some("hello".to_owned());
        crate::acp::into_chat(&mut launch, &agents, "orcxide");
        let bots = this.bot_launches();
        let bots = bots.iter().any(|l| l.id == Some("vibe"));
        (launch.arguments.clone(), crate::acp::is_chat(&launch), bots)
    });
    assert!(chat);
    assert!(!bots, "a bot needs what only the catalog has");
    assert_eq!(
        arguments[..5],
        ["acp", "vibe", "--full-access", "--prompt", "hello"]
    );
    assert_eq!(arguments[arguments.len() - 2..], ["acp", "--yes"]);

    click(cx, "acp-remove-0");
    let asked = cx.read_entity(&view, |this, _| {
        let asked = this.confirmation.as_ref().expect("a question");
        format!("{} {:?}", asked.title, asked.lines)
    });
    assert!(asked.contains("Vibe"), "{asked}");
    assert!(asked.contains("cannot be continued"), "{asked}");
    click(cx, "custom-remove-confirm");
    assert_eq!(config(&root).agents.acp, []);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_agent_of_the_registry_is_installed_and_its_files_go_with_it(cx: &mut TestAppContext) {
    let (root, view, cx) = agents_page(cx, "agents-registry");
    let listed = root.join("registry.json");
    let entry = r#"{"agents":[{"id":"thing","name":"Thing","version":"2.0.0",
        "distribution":{"npx":{"package":"thing@2.0.0","args":["acp"]}}}]}"#;
    std::fs::write(&listed, entry).expect("registry");
    let curl = root.join("curl");
    let served = format!("#!/bin/sh\ncat >/dev/null\ncat {}\n", listed.display());
    crate::stand_in::write(&curl, &served);
    let npm = root.join("npm");
    crate::stand_in::write(
        &npm,
        "#!/bin/sh\nfor last; do :; done\nmkdir -p $last/lib/node_modules/thing $last/bin\n\
         echo '{\"name\":\"thing\",\"version\":\"2.0.0\",\"bin\":\"a.js\"}' \
         >$last/lib/node_modules/thing/package.json\nprintf '#!/bin/sh\\n' >$last/bin/thing\n\
         chmod +x $last/bin/thing\n",
    );
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            let registry = this.registry_mut();
            registry.tools.curl = curl;
            registry.tools.npm = npm;
            registry.data = Some(root.join("data"));
        });
    });
    click(cx, "custom-registry");
    click(cx, "registry-add-thing");
    click(cx, "registry-install");
    let kept = config(&root).agents.acp;
    assert_eq!(kept.len(), 1, "{kept:?}");
    let installed = root.join("data/acp-agents/thing");
    let program = installed.join("2.0.0/npm/bin/thing");
    assert_eq!(
        kept[0].command,
        [program.display().to_string(), "acp".to_owned()]
    );
    let origin = kept[0].registry.as_ref().expect("origin");
    assert_eq!(
        (origin.version.as_str(), origin.distribution.as_str()),
        ("2.0.0", "npx")
    );

    click(cx, "acp-remove-0");
    let asked = cx.read_entity(&view, |this, _| {
        let asked = this.confirmation.as_ref().expect("a question");
        format!("{:?}", asked.lines)
    });
    assert!(asked.contains(&installed.display().to_string()), "{asked}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(program.is_file());
    click(cx, "acp-remove-0");
    click(cx, "custom-remove-confirm");
    assert_eq!(config(&root).agents.acp, []);
    assert!(!installed.exists());
    let _ = std::fs::remove_dir_all(&root);
}
