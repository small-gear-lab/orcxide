//! The chat, with a program in the place of Claude Code and a conversation written for it.

use std::path::PathBuf;

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::{click_selector, wait_for, workbench};
use crate::workbench::Workbench;

pub(super) struct Place {
    pub root: PathBuf,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The chat of a stand-in that runs `script` after saying which conversation it holds, `said`.
pub(super) fn chat<'a>(
    name: &str,
    said: &str,
    script: &str,
    cx: &'a mut TestAppContext,
) -> (Place, Entity<Workbench>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(project.join("s-9.jsonl"), said).expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let script = format!(
        "#!/bin/sh\nprintf s-9 > \"${{ORCXIDE_STATUS%.*}}.session\"\necho started\n{script}\n"
    );
    crate::stand_in::write(root.join("bin/claude"), &script);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    cx.simulate_keystrokes("ctrl-shift-m");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    (Place { root }, view, cx)
}

const TOOLS: &str = concat!(
    r#"{"type":"user","message":{"content":"mend it"}}"#,
    "\n",
    r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"a.rs","old_string":"old","new_string":"new"}},{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"make"}}]}}"#,
    "\n",
    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"built","is_error":false}]}}"#,
    "\n",
);

#[gpui_kit::test]
fn a_tool_opens_to_its_changes_or_output(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-tools", TOOLS, "exec cat", cx);
    let calls = cx.read_entity(&view, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("chat");
        chat.messages
            .iter()
            .filter_map(|m| m.call.as_deref().cloned())
            .collect::<Vec<_>>()
    });
    assert_eq!(calls[0].files[0].counts(), (1, 1));
    assert_eq!(calls[1].output.as_deref(), Some("built"));
    assert!(cx.debug_bounds("tool-detail").is_none());
    for row in ["tool-1", "tool-2"] {
        click_selector(row, cx);
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        assert!(cx.debug_bounds("tool-detail").is_some(), "{row}");
        click_selector(row, cx);
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        assert!(cx.debug_bounds("tool-detail").is_none(), "{row}");
    }
}
