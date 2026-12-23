//! The changes of a workspace: its files on the left, the diff of the chosen one on the right.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{ChangedFile, DiffLine, LineKind, Scope, changed_files, file_diff};

use super::{Overlay, Workbench};

/// What is shown of the changes.
#[derive(Default)]
pub(super) struct Review {
    pub(super) directory: PathBuf,
    pub(super) scope: Scope,
    pub(super) files: Vec<ChangedFile>,
    /// The path of the file whose diff is shown.
    pub(super) chosen: Option<String>,
    pub(super) lines: Vec<DiffLine>,
    pub(super) problem: Option<SharedString>,
}

const fn colour(kind: LineKind) -> u32 {
    match kind {
        LineKind::Added => 0x007e_c699,
        LineKind::Removed => 0x00e0_7a7a,
        LineKind::Part => 0x0079_a8d8,
        LineKind::Same => 0x00a8_a8a8,
    }
}

/// The line numbers of both sides, the sign and the text.
fn shown(line: &DiffLine) -> String {
    let number = |n: Option<u32>| n.map_or_else(String::new, |n| n.to_string());
    let sign = match line.kind {
        LineKind::Added => '+',
        LineKind::Removed => '-',
        LineKind::Same => ' ',
        LineKind::Part => return line.text.clone(),
    };
    format!(
        "{:>5} {:>5} {sign} {}",
        number(line.old),
        number(line.new),
        line.text
    )
}

impl Workbench {
    pub(super) fn toggle_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Diff);
        self.cleanup = None;
        if self.overlay == Some(Overlay::Diff) {
            let directory = self
                .workspace()
                .path
                .clone()
                .or_else(|| self.active_view()?.read(cx).working_directory());
            let Some(directory) = directory else {
                self.overlay = None;
                return;
            };
            self.diff = Review {
                directory,
                scope: self.diff.scope,
                ..Review::default()
            };
            self.read_changes(window, cx);
        }
        self.focus_active(window, cx);
    }

    /// Ask git again for the files and for the diff of the chosen one.
    pub(super) fn read_changes(&self, window: &Window, cx: &Context<Self>) {
        let (directory, scope) = (self.diff.directory.clone(), self.diff.scope);
        let chosen = self.diff.chosen.clone();
        let reading = cx.background_spawn(async move {
            let files = changed_files(&directory, scope)?;
            let file = chosen
                .and_then(|path| files.iter().find(|f| f.path == path))
                .or_else(|| files.first());
            let lines = file.map_or_else(|| Ok(Vec::new()), |f| file_diff(&directory, scope, f))?;
            let chosen = file.map(|f| f.path.clone());
            Ok::<_, orcxide_core::Error>((files, chosen, lines))
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                // The scope may have been changed while git was asked.
                if this.diff.scope != scope {
                    return;
                }
                match found {
                    Ok((files, chosen, lines)) => {
                        this.diff.files = files;
                        this.diff.chosen = chosen;
                        this.diff.lines = lines;
                        this.diff.problem = None;
                    }
                    Err(error) => this.diff.problem = Some(error.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn choose_file(&mut self, path: String, window: &Window, cx: &Context<Self>) {
        self.diff.chosen = Some(path);
        self.read_changes(window, cx);
    }

    fn scope_button(&self, scope: Scope, name: &'static str, cx: &Context<Self>) -> AnyElement {
        div()
            .id(name)
            .px_2()
            .opacity(if self.diff.scope == scope { 1.0 } else { 0.5 })
            .child(name)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.diff.scope = scope;
                this.read_changes(window, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn diff_view(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let files = self.diff.files.iter().enumerate().map(|(index, file)| {
            let path = file.path.clone();
            let counts = file.lines.map_or_else(
                || "binary".to_owned(),
                |(added, removed)| format!("+{added} -{removed}"),
            );
            div()
                .id(("changed", index))
                .flex()
                .gap_2()
                .opacity(if self.diff.chosen.as_ref() == Some(&file.path) {
                    1.0
                } else {
                    0.6
                })
                .child(file.status.to_string())
                .child(file.path.clone())
                .child(div().opacity(0.7).child(counts))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_file(path.clone(), window, cx);
                }))
        });
        let lines = self.diff.lines.iter().map(|line| {
            div()
                .whitespace_nowrap()
                .text_color(rgb(colour(line.kind)))
                .child(shown(line))
        });
        div()
            .id("diff")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .flex()
                    .child(self.scope_button(Scope::Uncommitted, "Uncommitted", cx))
                    .child(self.scope_button(Scope::Branch, "Branch", cx)),
            )
            .children(self.diff.problem.clone())
            .children(
                (self.diff.files.is_empty() && self.diff.problem.is_none()).then_some("No changes"),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .id("changed-files")
                            .w(px(280.))
                            .flex_shrink_0()
                            .overflow_scroll()
                            .children(files),
                    )
                    .child(
                        div()
                            .id("changed-lines")
                            .flex_1()
                            .min_w_0()
                            .overflow_scroll()
                            .font_family(self.font.family.clone().map_or_else(
                                || cx.theme().mono_font_family.clone(),
                                SharedString::from,
                            ))
                            .children(lines),
                    ),
            )
    }
}
