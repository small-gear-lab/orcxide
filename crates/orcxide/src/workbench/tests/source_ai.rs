//! A commit that a hook stops is shown as a card, and an agent is started on it; a draft is written by the agent
//! of its recipe.

use std::fs;

use gpui_kit::{Modifiers, TestAppContext, px, size};
use orcxide_core::source_ai::{ActionId, CUSTOM, Recipe};

use super::super::diff::Act;
use super::super::diff::tests::{git, repository, scratch, window};
use super::super::draft::Draft;
use super::super::settings::Section;
use super::super::side::Side;
use super::wait_for;
use crate::config::SourceAiConfig;

#[gpui_kit::test]
fn a_commit_stopped_by_a_hook_is_handed_to_an_agent(cx: &mut TestAppContext) {
    let root = scratch("hooked");
    repository(&root);
    let aside = scratch("hooked-aside");
    // Both of the outputs of a hook are read.
    crate::stand_in::write(
        aside.join("pre-commit"),
        "#!/bin/sh\necho 'husky - pre-commit says no'\nexit 1\n",
    );
    git(
        &root,
        &["config", "core.hooksPath", aside.to_str().expect("path")],
    );
    crate::stand_in::write(
        aside.join("claude"),
        "#!/bin/sh\nfor last; do :; done\nprintf '%s' \"$last\" > \"$(dirname \"$0\")/asked\"\necho started\nsleep 30\n",
    );
    fs::write(root.join("a"), "two\n").expect("write");
    git(&root, &["add", "-A"]);
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(aside.clone().into_os_string());
            this.session_roots = Some(orcxide_core::Roots::under(&aside));
            this.set_message("say-two", window, cx);
            this.act(Act::Commit { amend: false }, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("commit-failure").is_some(), "the card");
    assert!(cx.read(|cx| view.read(cx).diff.problem.is_none()));

    // The dialog shows what the agent is told, and can be left.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.customize_fix(orcxide_core::source_ai::Failed::Commit, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pick-start").is_some(), "the dialog");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("pick-start").is_none());

    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.fix_failure(orcxide_core::source_ai::Failed::Commit, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    let asked = fs::read_to_string(aside.join("asked")).expect("asked");
    assert!(asked.starts_with("Fix the failed git commit"), "{asked}");
    assert!(asked.contains("husky - pre-commit says no"), "{asked}");
    assert!(asked.contains("- \"a\" (modified, staged)"), "{asked}");
    assert!(asked.contains("\"say-two\""), "{asked}");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&aside);
}

#[gpui_kit::test]
fn a_draft_is_written_by_the_agent_of_its_recipe(cx: &mut TestAppContext) {
    let root = scratch("recipe-draft");
    repository(&root);
    std::fs::write(root.join("added"), "b\n").expect("write");
    git(&root, &["add", "added"]);
    let aside = scratch("recipe-draft-aside");
    let program = aside.join("writer");
    crate::stand_in::write(
        program.clone(),
        "#!/bin/sh\ncat > \"$(dirname \"$0\")/asked\"\necho '- Add b.'\n",
    );
    let (view, cx) = window(&root, cx);
    let line = program.display().to_string();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let mut config = SourceAiConfig {
                custom_command: line,
                ..SourceAiConfig::default()
            };
            config.actions.insert(
                ActionId::CommitMessage.key().to_owned(),
                Recipe {
                    agent: Some(CUSTOM.to_owned()),
                    template: Some("Staged now:\n{stagedFiles}\n{basePrompt}".to_owned()),
                    ..Recipe::default()
                },
            );
            workbench.set_source_ai(config);
            workbench.toggle_side(Side::Changes, window, cx);
            workbench.draft(Draft::Commit, window, cx);
        });
    });
    cx.run_until_parked();
    let message = cx.update(|_, cx| view.read(cx).message(cx));
    assert_eq!(message, "Add b");
    let asked = std::fs::read_to_string(aside.join("asked")).expect("asked");
    assert!(asked.starts_with("Staged now:\nA\tadded\n"), "{asked}");
    assert!(asked.contains("single git commit message"), "{asked}");
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&aside);
}

#[gpui_kit::test]
fn a_recipe_is_saved_from_the_settings(cx: &mut TestAppContext) {
    let root = scratch("recipe-settings");
    repository(&root);
    let aside = scratch("recipe-settings-aside");
    let file = aside.join("config.toml");
    let (view, cx) = window(&root, cx);
    let files = crate::workbench::SettingsFiles {
        user: file.clone(),
        managed: aside.join("none"),
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(aside.clone().into_os_string());
            workbench.settings.files = Some(files);
            workbench.open_settings_at(Section::SourceControl, window, cx);
        });
    });
    // Tall enough for the recipes, which stand under the other settings of the section.
    cx.simulate_resize(size(px(1200.), px(4000.)));
    cx.run_until_parked();
    // With no agent installed, the text actions have the default agent and the custom command.
    let at = cx.debug_bounds("recipe-agent-0-1").expect("Custom command");
    cx.simulate_click(at.center(), Modifiers::default());
    cx.run_until_parked();
    let save = cx.debug_bounds("recipe-save-0").expect("Save");
    cx.simulate_click(save.center(), Modifiers::default());
    cx.run_until_parked();
    let written = std::fs::read_to_string(&file).expect("settings");
    assert!(
        written.contains("[source_control_ai.actions.commit_message]"),
        "{written}"
    );
    assert!(written.contains("agent = \"custom\""), "{written}");
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&aside);
}
