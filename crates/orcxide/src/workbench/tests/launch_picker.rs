//! What the dialog of a new agent chooses holds for that start only.

use std::fs;

use gpui_kit::{AppContext as _, TestAppContext};

use super::{wait_for, workbench};

#[gpui_kit::test]
fn a_model_and_a_prompt_are_given_to_one_start(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-picker-{}", std::process::id()));
    fs::create_dir_all(&root).expect("directory");
    let program = root.join("claude");
    crate::stand_in::write(
        &program,
        "#!/bin/sh\necho \"got $1 $2 $3 $4\"\nfor last; do :; done\necho \"asked:$last\"\nsleep 30\n",
    );
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(root.clone().into_os_string());
            this.session_roots = Some(orcxide_core::Roots::under(&root));
            this.open_launch_picker(window, cx);
        });
    });
    cx.run_until_parked();
    for chosen in ["pick-model-1", "pick-permission-2"] {
        let at = cx.debug_bounds(chosen).expect("chip").center();
        cx.simulate_click(at, gpui_kit::Modifiers::default());
        cx.run_until_parked();
    }
    cx.simulate_input("hello");
    let at = cx.debug_bounds("pick-start").expect("button").center();
    cx.simulate_click(at, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    let model = orcxide_core::models("claude")[0].id;
    let said = format!("got --permission-mode acceptEdits --model {model}");
    wait_for(&view, &said, cx);
    wait_for(&view, "asked:hello", cx);
    let kept = cx.read_entity(&view, |this, _| {
        let own = this.agents.settings.get("claude");
        own.is_some_and(|own| own.model.is_some() || own.permissions.is_some())
    });
    assert!(!kept, "the settings are as they were");
    let _ = fs::remove_dir_all(&root);
}
