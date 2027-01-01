// The dialog follows Orca (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/crash-report/CrashReportDialogSurface.tsx
//   src/renderer/src/components/crash-report/crash-report-dialog-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Report a crash": what is known of it and what the user says, made into an issue of GitHub that the user submits.

use std::fmt::Write as _;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use crate::crash_report::Crash;
use crate::i18n::tr;

const NEW_ISSUE: &str = "https://github.com/small-gear-lab/orcxide/issues/new";
/// A browser takes no longer an address.
const LONGEST_NOTES: usize = 2000;

#[derive(Default)]
pub(super) struct Crashes {
    file: Option<PathBuf>,
    /// The dialog, and the field for what the user says.
    open: Option<(Option<Crash>, Entity<TextareaState>)>,
}

/// What is sent: shown before it is.
fn details(crash: Option<&Crash>, notes: &str) -> String {
    let mut text = format!(
        "orcxide {} on {}\n",
        crate::updates::CURRENT,
        std::env::consts::OS
    );
    if let Some(crash) = crash {
        let _ = write!(
            text,
            "Crashed version: {}\nTime: {} (seconds since 1970)\nPlace: {}\nMessage: {}\n",
            crash.version, crash.at, crash.place, crash.message
        );
    }
    let notes: String = notes.trim().chars().take(LONGEST_NOTES).collect();
    if !notes.is_empty() {
        let _ = write!(text, "\nNotes:\n{notes}\n");
    }
    text
}

fn issue(crash: Option<&Crash>, notes: &str) -> String {
    // The issues of the repository are in English, whatever the window speaks.
    let title = crash.map_or("[crash] report", |_| "[crash] closed unexpectedly");
    let body = format!("```\n{}```\n", details(crash, notes));
    format!(
        "{NEW_ISSUE}?title={}&body={}",
        crate::bot_tool_oauth::encoded(title),
        crate::bot_tool_oauth::encoded(&body)
    )
}

impl Workbench {
    /// Where a crash is kept. One that was not answered yet is asked about.
    pub fn set_crash_file(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let unanswered = Crash::read(&file).is_some_and(|crash| !crash.seen);
        self.updates.crashes.file = Some(file);
        if unanswered {
            self.report_crash(window, cx);
        }
    }

    pub(super) fn report_crash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let crash = self.updates.crashes.file.as_deref().and_then(Crash::read);
        let placeholder = if crash.is_some() {
            tr("What were you doing? (optional)")
        } else {
            tr("Optional: what happened?")
        };
        let notes = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder(placeholder)
        });
        notes.update(cx, |input, cx| input.focus(window, cx));
        self.updates.crashes.open = Some((crash, notes));
        cx.notify();
    }

    /// Close the dialog; the crash is not asked about again, and stays for Help.
    fn close_crash_report(&mut self, cx: &mut Context<Self>) {
        if let (Some((Some(crash), _)), Some(file)) =
            (self.updates.crashes.open.take(), &self.updates.crashes.file)
        {
            let seen = Crash {
                seen: true,
                ..crash
            };
            // At worst it is asked about once more.
            let _ = seen.write(file);
        }
        cx.notify();
    }

    fn crash_text(&self, cx: &App) -> Option<(Option<&Crash>, String)> {
        let (crash, notes) = self.updates.crashes.open.as_ref()?;
        Some((crash.as_ref(), notes.read(cx).value().to_string()))
    }

    pub(super) fn crash_dialog(&self, cx: &Context<Self>) -> Option<(&'static str, AnyElement)> {
        let (crash, notes) = self.updates.crashes.open.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let (title, description) = if crash.is_some() {
            (
                tr("Orcxide closed unexpectedly"),
                tr(
                    "Report it so that we can fix it. It opens as a GitHub issue that is only sent when you submit it there.",
                ),
            )
        } else {
            (
                tr("Report a crash"),
                tr("No automatic crash report was captured. You can still describe what happened."),
            )
        };
        let shown = details(crash.as_ref(), "");
        let content =
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_color(muted).child(description))
                .child(Textarea::new(notes))
                .child(div().font_weight(FontWeight::MEDIUM).child(tr("Details")))
                .child(
                    div()
                        .debug_selector(|| "crash-details".to_owned())
                        .p_2()
                        .rounded_md()
                        .bg(cx.theme().secondary)
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .when(crash.is_none(), |box_| box_.text_color(muted))
                        .child(shown),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(div().debug_selector(|| "crash-copy".to_owned()).child(
                            button("crash-copy", tr("Copy details"), false, cx).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some((crash, notes)) = this.crash_text(cx) {
                                        let text = details(crash, &notes);
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    }
                                }),
                            ),
                        ))
                        .child(div().debug_selector(|| "crash-close".to_owned()).child(
                            button("crash-close", tr("Don’t send"), false, cx).on_click(
                                cx.listener(|this, _, _, cx| this.close_crash_report(cx)),
                            ),
                        ))
                        .child(div().debug_selector(|| "crash-send".to_owned()).child(
                            button("crash-send", tr("Open GitHub issue"), true, cx).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some((crash, notes)) = this.crash_text(cx) {
                                        cx.open_url(&issue(crash, &notes));
                                    }
                                    this.close_crash_report(cx);
                                }),
                            ),
                        )),
                );
        Some((title, content.into_any_element()))
    }
}

#[cfg(test)]
mod tests {
    use super::{Crash, NEW_ISSUE, issue};

    #[test]
    fn the_issue_holds_what_is_shown_and_what_is_said() {
        let crash = Crash {
            version: "0.1.0".to_owned(),
            at: 5,
            message: "boom & bust".to_owned(),
            place: "a.rs:1".to_owned(),
            seen: false,
        };
        let address = issue(Some(&crash), "  I clicked  ");
        assert!(address.starts_with(NEW_ISSUE));
        assert!(address.contains("boom%20%26%20bust"));
        assert!(address.contains("I%20clicked"));
        assert!(!address.contains(' '));
    }
}
