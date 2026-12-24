//! What a first start says: what is found on the machine, and the first keys.

use crate::i18n::tr;
use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;

use gpui_kit::*;
use orcxide_core::find_command;

use super::{Overlay, Workbench};

/// The programs that are used, with what they are for.
const PROGRAMS: [(&str, &str); 4] = [
    ("git", "needed for repositories and worktrees"),
    ("claude", "Claude Code, an agent"),
    ("codex", "Codex, an agent"),
    ("gh", "pull requests and issues of GitHub"),
];

const KEYS: [&str; 5] = [
    "Ctrl+T        a new terminal",
    "Ctrl+Shift+A  start or install an agent",
    "Ctrl+B        the repositories and worktrees",
    "Ctrl+K        jump to a workspace or tab",
    "Ctrl+,        settings",
];

/// One line for each program: whether it is found on `search`.
fn found(search: &OsStr) -> Vec<String> {
    PROGRAMS
        .iter()
        .map(|(program, said)| {
            let state = if find_command(program, search).is_some() {
                tr("found")
            } else {
                tr("not found")
            };
            format!("{program}: {state} — {}", tr(said))
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Guide {
    /// Written when the guide was read, so that it is not shown again.
    seen: Option<PathBuf>,
    lines: Vec<String>,
}

impl Workbench {
    /// Show the guide, unless `seen` says that it was read.
    pub fn welcome(&mut self, seen: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if seen.exists() {
            return;
        }
        let search = std::env::var_os("PATH").unwrap_or_default();
        self.guide = Guide {
            seen: Some(seen),
            lines: found(&search),
        };
        self.overlay = Some(Overlay::Guide);
        self.focus_active(window, cx);
    }

    fn close_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(seen) = self.guide.seen.take() {
            // Without the mark it is only shown once more.
            let _ = seen
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::write(&seen, ""));
        }
        self.overlay = None;
        self.focus_active(window, cx);
    }

    pub(super) fn guide_view(&self, cx: &Context<Self>) -> AnyElement {
        let line = |text: &str| div().child(text.to_owned());
        div()
            .id("guide")
            .track_focus(&self.overlay_focus)
            .flex()
            .flex_col()
            .gap_1()
            .children(self.guide.lines.iter().map(|text| line(text)))
            .child(div().h_2())
            .children(KEYS.iter().map(|&text| line(tr(text))))
            .child(
                div().flex().justify_end().child(
                    super::dialog::button("guide-done", tr("Start"), true, cx)
                        .debug_selector(|| "guide-done".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| this.close_guide(window, cx))),
                ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    #[test]
    fn what_is_missing_is_said() {
        let lines = super::found(OsStr::new("/nonexistent"));
        assert_eq!(lines.len(), 4);
        assert!(lines.iter().all(|line| line.contains(": not found")));
    }
}
