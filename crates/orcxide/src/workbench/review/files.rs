//! The files of a pull request: their changes one after the other, beside a tree of them.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917bc5a):
//! src/renderer/src/components/pull-request-page/files/toolbar.tsx, combined-diff-viewer.tsx, viewed-toggle.tsx,
//! github-file-link.ts and inline-comments.ts, and
//! src/renderer/src/components/editor/combined-diff/browse-files/.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffFile, DiffLinePosition, DiffLineRange, DiffMode, DiffParseOptions,
    DiffSide, DiffState,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::texts_patch;
use sha2::{Digest as _, Sha256};

use super::super::Workbench;
use super::super::diff::view_mode;
use super::super::item_edit::{OnLine, reaction_row};
use super::{Open, Tab, day, hidden_fold};
use crate::github::contents::{self, Sides};
use crate::github::item::{Detail, Entry, EntryKind};
use crate::i18n::{tr, trf};
use crate::look::code_colored;
use crate::workbench::web_picture::{Signed, document};

/// The key of the files of a pull request that have no ending.
const NO_EXTENSION: &str = "";

/// What of the changes of a pull request is shown, and how.
pub(in crate::workbench) struct Changes {
    pub(in crate::workbench) view: Entity<DiffState>,
    /// The patches that are in the view.
    pub(in crate::workbench) shown: Vec<String>,
    /// The commit that the sides were read of.
    head: String,
    sides: Vec<Option<Sides>>,
    pub(in crate::workbench) loading: bool,
    tree_hidden: bool,
    /// The folders of the tree that are closed.
    closed: BTreeSet<String>,
    /// The endings of the files that the tree leaves out.
    excluded: BTreeSet<String>,
    /// The tree leaves out the files that are viewed.
    without_viewed: bool,
    filter: Entity<InputState>,
    _filtering: Subscription,
}

impl Changes {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter files…")));
        let filtering = cx.subscribe(&filter, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            view: cx.new(|cx| DiffState::new([], cx)),
            shown: Vec::new(),
            head: String::new(),
            sides: Vec::new(),
            loading: false,
            tree_hidden: false,
            closed: BTreeSet::new(),
            excluded: BTreeSet::new(),
            without_viewed: false,
            filter,
            _filtering: filtering,
        }
    }
}

fn extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => extension,
        _ => NO_EXTENSION,
    }
}

/// Where GitHub shows the file on its page of the files of the pull request.
fn on_github(url: &str, path: &str) -> String {
    let mut digest = String::new();
    for byte in Sha256::digest(path.as_bytes()) {
        let _ = write!(digest, "{byte:02x}");
    }
    format!("{}/files#diff-{digest}", url.trim_end_matches('/'))
}

fn viewed(detail: &Detail, path: &str) -> bool {
    detail.marks.get(path).is_some_and(|mark| mark.viewed)
}

/// Whether a comment can be put on the line: GitHub takes one only on a line that its patch has.
fn commentable(detail: &Detail, position: &DiffLinePosition) -> Option<OnLine> {
    let path = position.path().as_str();
    let (_, lines) = detail.files.iter().find(|(name, _)| name == path)?;
    let number = u64::try_from(position.line()).ok()?;
    let line = lines.iter().find(|line| match position.side() {
        DiffSide::Modified => line.new.map(u64::from) == Some(number),
        DiffSide::Original => line.old.map(u64::from) == Some(number),
    })?;
    // A line that is there after the change is commented on by its number there.
    let (line, old) = match (line.new, line.old) {
        (Some(new), _) => (u64::from(new), false),
        (None, old) => (u64::from(old?), true),
    };
    Some(OnLine {
        path: path.to_owned(),
        line: line.try_into().ok()?,
        old,
        start: None,
    })
}

/// The lines from `first` to `last`, in whichever order they were chosen, as a comment takes them.
fn commentable_range(
    detail: &Detail,
    first: &DiffLinePosition,
    last: &DiffLinePosition,
) -> Option<OnLine> {
    let (one, other) = (commentable(detail, first)?, commentable(detail, last)?);
    // The order of the lines in the patch is what GitHub counts by.
    let (_, lines) = detail.files.iter().find(|(name, _)| *name == one.path)?;
    let at = |on: &OnLine| {
        lines.iter().position(|line| {
            let number = if on.old { line.old } else { line.new };
            number == Some(on.line) && (!on.old || line.new.is_none())
        })
    };
    let (from, to) = (at(&one)?, at(&other)?);
    if from == to {
        return Some(one);
    }
    let (start, end) = if from < to {
        (one, other)
    } else {
        (other, one)
    };
    Some(OnLine {
        start: Some((start.line, start.old)),
        ..end
    })
}

impl Workbench {
    /// Show a tab of the item. The two sides of its files are read when they are first looked at.
    pub(in crate::workbench) fn show_item_tab(
        &mut self,
        tab: Tab,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = &mut self.review.open {
            open.tab = tab;
            cx.notify();
        }
        self.read_sides(window, cx);
    }

    /// Ask for all of the files that the change is of, to show what is around its lines.
    pub(super) fn read_sides(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(open) = &mut self.review.open else {
            return;
        };
        let (Some(detail), Tab::Files) = (&open.detail, open.tab) else {
            return;
        };
        if open.changes.loading
            || open.changes.head == detail.head_commit
            || detail.patches.is_empty()
        {
            return;
        }
        open.changes.loading = true;
        let (target, directory) = (open.target.clone(), open.directory.clone());
        let (parts, base, head) = (
            detail.patches.clone(),
            detail.base_commit.clone(),
            detail.head_commit.clone(),
        );
        let gh = self.gh_at(directory);
        let asked = target.clone();
        let reading = cx.background_spawn({
            let head = head.clone();
            async move { contents::read(&gh, &asked, &parts, &base, &head) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let sides = reading.await;
            let _ = this.update(cx, |this, cx| {
                // Another item may be shown by now.
                let Some(open) = (this.review.open.as_mut()).filter(|o| o.target == target) else {
                    return;
                };
                open.changes.loading = false;
                open.changes.head = head;
                open.changes.sides = sides;
                this.refresh_changes(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Put the patches of the files in the view, when they are not the ones that are there.
    pub(in crate::workbench) fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        let whitespace = self.editing.config.diff_whitespace;
        let Some(open) = &mut self.review.open else {
            return;
        };
        let Some(detail) = &open.detail else {
            return;
        };
        let changes = &mut open.changes;
        // Sides that were read of another commit say nothing of this one.
        if changes.head != detail.head_commit {
            changes.sides.clear();
        }
        let patches: Vec<String> = (detail.patches.iter().enumerate())
            .map(|(at, part)| match changes.sides.get(at) {
                Some(Some(sides)) => texts_patch(
                    &sides.old_path,
                    &sides.path,
                    sides.old.as_deref(),
                    sides.new.as_deref(),
                    whitespace,
                ),
                _ => crate::github::item::clean(part),
            })
            .collect();
        if patches == changes.shown {
            return;
        }
        // What is viewed is folded when the files are first shown.
        let first = changes.shown.is_empty();
        let options = DiffParseOptions::new().truncated_hunks(true);
        let files: Vec<DiffFile> = (patches.iter())
            .filter_map(|patch| DiffFile::parse_with(patch, options).ok())
            .flatten()
            .collect();
        let folded: Vec<SharedString> = (files.iter())
            .filter(|file| first && viewed(detail, file.path()))
            .map(|file| file.path().clone())
            .collect();
        changes.shown = patches;
        changes.view.update(cx, |view, cx| {
            view.set_context_lines(Some(3), cx);
            view.set_files(files, cx);
            view.set_files_collapsed(folded, true, cx);
        });
    }

    /// Start a comment on the line of the changes that was pressed.
    pub(in crate::workbench) fn item_line_clicked(
        &mut self,
        position: &DiffLinePosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on = (self.review.open.as_ref())
            .and_then(|open| commentable(open.detail.as_ref()?, position));
        if let Some(on) = on {
            self.comment_on(on, window, cx);
        }
    }

    /// The "+" of the gutter: a comment on the selected lines, or on the one it stands by.
    pub(in crate::workbench) fn item_range_chosen(
        &mut self,
        range: &DiffLineRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = range.path().to_string();
        let first = DiffLinePosition::new(path.clone(), range.side(), range.start());
        let last = DiffLinePosition::new(path, range.end_side(), range.end());
        let on = (self.review.open.as_ref())
            .and_then(|open| commentable_range(open.detail.as_ref()?, &first, &last));
        if let Some(on) = on {
            self.comment_on(on, window, cx);
        }
    }

    /// Fold a file of which the mark was taken by GitHub, and unfold one whose mark was taken off.
    pub(super) fn fold_viewed(&self, path: &str, viewed: bool, cx: &mut Context<Self>) {
        if let Some(open) = &self.review.open {
            (open.changes.view).update(cx, |view, cx| view.set_file_collapsed(path, viewed, cx));
        }
    }

    pub(super) fn changed_files(
        &self,
        open: &Open,
        detail: &Detail,
        cx: &Context<Self>,
    ) -> AnyElement {
        if let Some(problem) = &detail.files_problem {
            return div().child(problem.clone()).into_any_element();
        }
        if detail.files.is_empty() {
            return super::nothing(tr("No changes"), cx).into_any_element();
        }
        let changes = &open.changes;
        let body = if changes.loading {
            div().flex_1().min_h_0().child(tr("Loading…"))
        } else {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(code_colored(self.pull_diff(open, detail, cx), cx))
        };
        let not_read = detail.patches.len().saturating_sub(contents::MOST_FILES);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.files_toolbar(open, detail, cx))
            .children((not_read > 0).then(|| {
                div().text_color(cx.theme().muted_foreground).child(trf(
                    "Unchanged lines and hiding whitespace are not there for {} of the files",
                    &[&not_read.to_string()],
                ))
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_2()
                    .children((!changes.tree_hidden).then(|| Self::files_tree(open, detail, cx)))
                    .child(body),
            )
            .into_any_element()
    }

    fn pull_diff(&self, open: &Open, detail: &Detail, cx: &Context<Self>) -> Diff {
        let this = cx.weak_entity();
        // Comments on lines, under the line that each is on.
        let said: Vec<(&Entry, &str, u64)> = (detail.entries.iter())
            .filter_map(|entry| match &entry.kind {
                EntryKind::Line { path, line, .. } => Some((entry, path.as_str(), *line)),
                _ => None,
            })
            .collect();
        let annotations: Vec<DiffAnnotation> = (said.iter().enumerate())
            .map(|(index, (_, path, line))| {
                let line = usize::try_from(*line).unwrap_or(usize::MAX);
                let at = DiffLinePosition::new((*path).to_owned(), DiffSide::Modified, line);
                DiffAnnotation::line(("pull-comment", index), at)
            })
            .collect();
        let entries: Rc<HashMap<ElementId, (usize, Entry)>> = Rc::new(
            (said.iter().enumerate())
                .map(|(index, (entry, ..))| {
                    let id = ElementId::from(("pull-comment", index));
                    (id, (index, (*entry).clone()))
                })
                .collect(),
        );
        let marks: Rc<HashMap<String, (bool, bool)>> = Rc::new(
            (detail.marks.iter())
                .map(|(path, mark)| {
                    let pending =
                        (self.review.marking).contains(&(open.target.clone(), mark.path.clone()));
                    (path.clone(), (mark.viewed, pending))
                })
                .collect(),
        );
        let revealed = self.review.revealed.clone();
        let url = detail.url.clone();
        let (replying, commenting, marking) = (this.clone(), this.clone(), this.clone());
        let (ranging, reacting) = (this.clone(), this);
        let target = open.target.clone();
        let reactions = Rc::new(detail.reactions.clone());
        self.styled_diff(Diff::new(&open.changes.view))
            .size_full()
            .soft_wrap(self.kept.view.diff_wrap)
            .annotations(annotations)
            .render_annotation(move |annotation, _, cx| {
                entries.get(annotation.id()).map_or_else(
                    || div().into_any_element(),
                    |(index, entry)| {
                        let given = reactions.get(&entry.subject);
                        let given = given.map_or(&[][..], Vec::as_slice);
                        // Apart from those of the conversation.
                        let row = reaction_row(
                            10_000 + *index,
                            &entry.subject,
                            target.clone(),
                            given,
                            crate::workbench::item_edit::Send::ToItem,
                            reacting.clone(),
                            cx,
                        );
                        let Some(reason) = &entry.hidden else {
                            return comment(*index, entry, &replying, row, cx);
                        };
                        let open = revealed.contains(&entry.subject);
                        let whole = || comment(*index, entry, &replying, row, cx);
                        let (subject, author) = (&entry.subject, &entry.author);
                        hidden_fold(subject, reason, author, open, whole, replying.clone(), cx)
                            .m_1()
                            .into_any_element()
                    },
                )
            })
            .render_header_suffix(move |file, _, _| {
                header_end(file.path(), marks.get(file.path().as_str()), &url, &marking)
            })
            .on_line_click(move |position, _, window, cx| {
                let _ = commenting.update(cx, |this, cx| {
                    this.item_line_clicked(position, window, cx);
                });
            })
            .on_add_annotation(move |range, window, cx| {
                let _ = ranging.update(cx, |this, cx| {
                    this.item_range_chosen(range, window, cx);
                });
            })
    }

    /// What stands over the changes: how much is viewed and how they are shown.
    fn files_toolbar(&self, open: &Open, detail: &Detail, cx: &Context<Self>) -> Div {
        let changes = &open.changes;
        let all = detail.files.len();
        let seen = (detail.files.iter())
            .filter(|(path, _)| viewed(detail, path))
            .count();
        let done = f32::from(u16::try_from(seen * 1000 / all.max(1)).unwrap_or(1000)) / 1000.0;
        let split = changes.view.read(cx).mode() == DiffMode::Split;
        let hidden = !self.editing.config.diff_whitespace;
        let wrap = self.kept.view.diff_wrap;
        let folded = detail
            .files
            .iter()
            .all(|(path, _)| changes.view.read(cx).is_file_collapsed(path));
        let small = |id: &'static str, icon: IconName| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .ghost()
                .xsmall()
                .icon(icon)
        };
        let layout = |id: &'static str, label: &'static str, on: bool, cx: &Context<Self>| {
            super::button(id, label, split == on, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| this.split_changes(on, cx)))
        };
        let workbench = cx.weak_entity();
        let menu = small("pull-diff-options", IconName::Ellipsis)
            .tooltip(tr("Diff options"))
            .dropdown_menu(move |menu, _, _| {
                let entry =
                    |label: &'static str,
                     checked: bool,
                     act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                        let workbench = workbench.clone();
                        PopupMenuItem::new(tr(label)).checked(checked).on_click(
                            move |_, window, cx| {
                                let _ = workbench.update(cx, |this, cx| act(this, window, cx));
                            },
                        )
                    };
                menu.item(entry("Hide whitespace", hidden, |this, window, cx| {
                    this.toggle_pull_whitespace(window, cx);
                }))
                .item(entry("Wrap lines", wrap, |this, _, cx| {
                    this.arrange_window(|view| view.diff_wrap = !view.diff_wrap, cx);
                }))
                .item(if folded {
                    entry("Expand all", false, |this, _, cx| this.fold_all(false, cx))
                } else {
                    entry("Collapse all", false, |this, _, cx| this.fold_all(true, cx))
                })
                .separator()
                .item(entry("Unified", !split, |this, _, cx| {
                    this.split_changes(false, cx);
                }))
                .item(entry("Split", split, |this, _, cx| {
                    this.split_changes(true, cx);
                }))
            });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .children(changes.tree_hidden.then(|| {
                small("pull-tree-show", IconName::PanelLeft)
                    .tooltip(tr("Show file tree"))
                    .on_click(cx.listener(|this, _, _, cx| this.hide_tree(false, cx)))
            }))
            .child(
                div()
                    .w_16()
                    .h_1()
                    .rounded_full()
                    .overflow_hidden()
                    .bg(cx.theme().muted)
                    .child(div().h_full().w(relative(done)).bg(cx.theme().success)),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(trf("{}/{} viewed", &[&seen.to_string(), &all.to_string()])),
            )
            .child(div().flex_1())
            .child(layout("pull-unified", tr("Unified"), false, cx))
            .child(layout("pull-split", tr("Split"), true, cx))
            .child(
                div()
                    .id("pull-whitespace-tip")
                    .tooltip(|window, cx| Tooltip::new(tr("Hide whitespace")).build(window, cx))
                    .child(
                        small("pull-whitespace", IconName::Pilcrow)
                            .when(hidden, |button| button.bg(cx.theme().secondary))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_pull_whitespace(window, cx);
                            })),
                    ),
            )
            .child(menu)
    }

    fn split_changes(&mut self, split: bool, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.review.open {
            (open.changes.view).update(cx, |view, cx| view.set_mode(view_mode(split), cx));
            cx.notify();
        }
    }

    fn toggle_pull_whitespace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Hidden until the setting says to show it: what turns this on turns the setting off.
        let show = !self.editing.config.diff_whitespace;
        self.put_setting("editor.diff_whitespace", Some(show.into()), window, cx);
    }

    fn fold_all(&self, fold: bool, cx: &mut Context<Self>) {
        if let Some(open) = &self.review.open {
            (open.changes.view).update(cx, |view, cx| view.set_all_files_collapsed(fold, cx));
            cx.notify();
        }
    }

    fn hide_tree(&mut self, hide: bool, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.review.open {
            open.changes.tree_hidden = hide;
            cx.notify();
        }
    }

    fn change_tree(&mut self, act: impl FnOnce(&mut Changes), cx: &mut Context<Self>) {
        if let Some(open) = &mut self.review.open {
            act(&mut open.changes);
            cx.notify();
        }
    }

    /// The menu that says which files the tree leaves out.
    fn tree_filters(changes: &Changes, detail: &Detail, cx: &Context<Self>) -> impl IntoElement {
        let extensions: BTreeSet<String> = (detail.files.iter())
            .map(|(path, _)| extension(path).to_owned())
            .collect();
        let (excluded, without_viewed) = (changes.excluded.clone(), changes.without_viewed);
        let workbench = cx.weak_entity();
        Button::new("pull-tree-filters")
            .debug_selector(|| "pull-tree-filters".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::ListFilter)
            .tooltip(tr("Filter diff files"))
            .dropdown_menu(move |menu, _, _| {
                let entry = |label: String, checked: bool, act: Rc<dyn Fn(&mut Changes)>| {
                    let workbench = workbench.clone();
                    PopupMenuItem::new(label)
                        .checked(checked)
                        .on_click(move |_, _, cx| {
                            let act = act.clone();
                            let _ = workbench.update(cx, |this, cx| {
                                this.change_tree(|changes| act(changes), cx);
                            });
                        })
                };
                let menu = menu
                    .scrollable(true)
                    .max_h(px(320.))
                    .label(tr("File extensions"));
                let menu = extensions.iter().fold(menu, |menu, ending| {
                    let label = if ending == NO_EXTENSION {
                        tr("(no extension)").to_owned()
                    } else {
                        ending.clone()
                    };
                    let (ending, shown) = (ending.clone(), !excluded.contains(ending));
                    menu.item(entry(
                        label,
                        shown,
                        Rc::new(move |changes| {
                            if !changes.excluded.remove(&ending) {
                                changes.excluded.insert(ending.clone());
                            }
                        }),
                    ))
                });
                let menu = menu.separator().item(entry(
                    tr("Viewed files").to_owned(),
                    !without_viewed,
                    Rc::new(|changes| changes.without_viewed = !changes.without_viewed),
                ));
                if excluded.is_empty() && !without_viewed {
                    return menu;
                }
                menu.item(entry(
                    tr("Reset filters").to_owned(),
                    false,
                    Rc::new(|changes| {
                        changes.excluded.clear();
                        changes.without_viewed = false;
                    }),
                ))
            })
    }

    /// The files under their folders; a press goes to one.
    fn tree_rows(changes: &Changes, detail: &Detail, cx: &Context<Self>) -> Vec<AnyElement> {
        let wanted = changes.filter.read(cx).value().trim().to_lowercase();
        let mut paths: Vec<&str> = (detail.files.iter())
            .map(|(path, _)| path.as_str())
            .filter(|path| {
                path.to_lowercase().contains(&wanted)
                    && !changes.excluded.contains(extension(path))
                    && !(changes.without_viewed && viewed(detail, path))
            })
            .collect();
        paths.sort_unstable();
        let indent = |depth: usize| px(f32::from(u8::try_from(depth).unwrap_or(u8::MAX)) * 10.0);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut within: Vec<&str> = Vec::new();
        for (index, path) in paths.iter().copied().enumerate() {
            let mut folders: Vec<&str> = path.split('/').collect();
            let name = folders.pop().unwrap_or(path);
            let common = (within.iter().zip(&folders))
                .take_while(|(a, b)| a == b)
                .count();
            let mut closed = false;
            for (depth, folder) in folders.iter().enumerate() {
                let key = folders[..=depth].join("/");
                let folds = changes.closed.contains(&key);
                if depth >= common && !closed {
                    rows.push(
                        div()
                            .id(SharedString::from(format!("pull-folder-{key}")))
                            .pl(indent(depth))
                            .truncate()
                            .cursor_pointer()
                            .opacity(0.6)
                            .child(format!("{} {folder}/", if folds { "▸" } else { "▾" }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_tree(
                                    |changes| {
                                        if !changes.closed.remove(&key) {
                                            changes.closed.insert(key.clone());
                                        }
                                    },
                                    cx,
                                );
                            }))
                            .into_any_element(),
                    );
                }
                closed |= folds;
            }
            within = folders;
            if closed {
                continue;
            }
            let (view, to) = (changes.view.clone(), path.to_owned());
            rows.push(
                div()
                    .id(("pull-file", index))
                    .debug_selector(move || format!("pull-file-{index}"))
                    .flex()
                    .gap_1()
                    .pl(indent(within.len()))
                    .cursor_pointer()
                    .hover(|row| row.bg(cx.theme().accent))
                    .when(viewed(detail, path), |row| row.opacity(0.6))
                    .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
                    .children(viewed(detail, path).then(|| div().flex_none().child("✓")))
                    .on_click(move |_, _, cx| {
                        view.update(cx, |view, cx| {
                            view.set_file_collapsed(&to, false, cx);
                            view.scroll_to_file(&to, cx);
                        });
                    })
                    .into_any_element(),
            );
        }
        rows
    }

    fn files_tree(open: &Open, detail: &Detail, cx: &Context<Self>) -> Div {
        let changes = &open.changes;
        let rows = Self::tree_rows(changes, detail, cx);
        let empty = rows.is_empty().then(|| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr("No files match the current filters."))
        });
        div()
            .w(px(240.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(div().flex_1().child(tr("Files")))
                    .child(
                        Button::new("pull-tree-hide")
                            .debug_selector(|| "pull-tree-hide".to_owned())
                            .ghost()
                            .xsmall()
                            .icon(IconName::PanelLeftClose)
                            .tooltip(tr("Collapse file tree"))
                            .on_click(cx.listener(|this, _, _, cx| this.hide_tree(true, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&changes.filter).small()))
                    .child(Self::tree_filters(changes, detail, cx)),
            )
            .child(
                div()
                    .id("pull-tree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .children(empty),
            )
    }
}

/// A comment on a line, under it.
fn comment(
    index: usize,
    entry: &Entry,
    workbench: &WeakEntity<Workbench>,
    reactions: Option<Div>,
    cx: &App,
) -> AnyElement {
    let EntryKind::Line { path, line, thread } = &entry.kind else {
        return div().into_any_element();
    };
    let to = (*thread, format!("{} · {path}:{line}", entry.author));
    let workbench = workbench.clone();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .m_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .font_family(cx.theme().font_family.clone())
        .child(
            div()
                .flex()
                .justify_between()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{} · {}", entry.author, day(&entry.when)))
                .child(
                    div()
                        .id(("pull-reply", index))
                        .debug_selector(move || format!("pull-reply-{index}"))
                        .cursor_pointer()
                        .child(tr("Reply"))
                        .on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.reply_to(Some(&to), window, cx);
                            });
                        }),
                ),
        )
        .child(document(
            ("pull-comment-body", index),
            &entry.body,
            &Signed::default(),
        ))
        .children(reactions)
        .into_any_element()
}

/// The end of the header of a file: its page on GitHub, and the tick that marks it as viewed.
fn header_end(
    path: &SharedString,
    mark: Option<&(bool, bool)>,
    url: &str,
    workbench: &WeakEntity<Workbench>,
) -> AnyElement {
    let to = on_github(url, path);
    let selector = format!("pull-github-{path}");
    let tick = mark.map(|&(viewed, pending)| {
        let (workbench, shown) = (workbench.clone(), path.to_string());
        let selector = format!("item-viewed-{path}");
        let tip = if viewed {
            "Unmark viewed"
        } else {
            "Mark viewed"
        };
        div()
            .id(SharedString::from(format!("item-viewed-tip-{path}")))
            .debug_selector(move || selector)
            .flex_none()
            .tooltip(move |window, cx| Tooltip::new(tr(tip)).build(window, cx))
            .child(
                Checkbox::new(SharedString::from(format!("item-viewed-{path}")))
                    .label(tr("Viewed"))
                    .checked(viewed)
                    .disabled(pending)
                    .on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.mark_viewed(&shown, !viewed, window, cx);
                        });
                    }),
            )
    });
    div()
        .flex()
        .items_center()
        .gap_2()
        .children(tick)
        .child(
            Button::new(SharedString::from(format!("pull-github-{path}")))
                .debug_selector(move || selector)
                .ghost()
                .xsmall()
                .icon(IconName::ExternalLink)
                .tooltip(tr("Open file on GitHub"))
                .on_click(move |_, _, cx| cx.open_url(&to)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{NO_EXTENSION, extension, on_github};

    #[test]
    fn a_file_is_linked_by_the_digest_of_its_path_and_grouped_by_its_ending() {
        assert_eq!(
            on_github("https://github.com/o/n/pull/7/", "a"),
            "https://github.com/o/n/pull/7/files#diff-ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb"
        );
        assert_eq!(extension("src/a.rs"), "rs");
        assert_eq!(extension("x/.gitignore"), NO_EXTENSION);
        assert_eq!(extension("Makefile"), NO_EXTENSION);
    }
}
