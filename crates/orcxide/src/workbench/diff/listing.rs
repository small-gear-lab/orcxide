// The list of the changed files, its selection, its filter, its view as a tree and the menu of a row follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/source-control/listing/use-selection.ts
//   src/renderer/src/components/right-sidebar/source-control/listing/file-filter.ts
//   src/renderer/src/components/right-sidebar/source-control/listing/entry-context-menu.tsx
//   src/renderer/src/components/right-sidebar/source-control/listing/tree-directory-rows.tsx
//   src/renderer/src/components/right-sidebar/source-control/commit/bulk-action-bar.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The changed files: as a list or a tree, narrowed by name, several of them chosen at once.

use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{ChangedFile, Scope};

use super::Act;
use crate::config::GroupOrder;
use crate::i18n::{tr, trf};
use crate::workbench::{Overlay, Workbench, explorer};

/// What an entry of the menu does.
type Chosen = Box<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

/// How the files are listed.
#[derive(Default)]
pub(in crate::workbench) struct Listing {
    tree: bool,
    /// The paths that are chosen.
    selected: BTreeSet<String>,
    /// Where a choice with Shift starts.
    anchor: Option<String>,
    /// The folded directories of the tree.
    folded: BTreeSet<String>,
}

/// A row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    depth: usize,
    /// The place of the file among the changes; none for a directory.
    file: Option<usize>,
    path: String,
    /// The title of a group of the list, which is neither a file nor a directory.
    heading: Option<&'static str>,
}

/// The files whose path holds what is typed, whatever the case.
fn narrowed(files: &[ChangedFile], filter: &str) -> Vec<usize> {
    let filter = filter.trim().to_lowercase();
    let holds = |file: &ChangedFile| file.path.to_lowercase().contains(&filter);
    (0..files.len()).filter(|&at| holds(&files[at])).collect()
}

fn rows(files: &[ChangedFile], shown: &[usize], tree: bool, folded: &BTreeSet<String>) -> Vec<Row> {
    if !tree {
        let row = |&at: &usize| Row {
            depth: 0,
            file: Some(at),
            path: files[at].path.clone(),
            heading: None,
        };
        return shown.iter().map(row).collect();
    }
    let paths: Vec<String> = shown.iter().map(|&at| files[at].path.clone()).collect();
    let mut open = BTreeSet::new();
    for path in &paths {
        open.extend(path.match_indices('/').map(|(at, _)| path[..at].to_owned()));
    }
    open.retain(|directory| !folded.contains(directory));
    let found = explorer::rows(&paths, &open).into_iter();
    found
        .map(|row| Row {
            depth: row.depth,
            file: (!row.directory)
                .then(|| files.iter().position(|file| file.path == row.path))
                .flatten(),
            path: row.path,
            heading: None,
        })
        .collect()
}

/// The rows with what is staged apart from the rest, when anything is staged.
fn grouped(
    files: &[ChangedFile],
    shown: &[usize],
    (tree, folded): (bool, &BTreeSet<String>),
    staged: &[String],
    order: GroupOrder,
) -> Vec<Row> {
    let (there, not): (Vec<usize>, Vec<usize>) = shown
        .iter()
        .partition(|&&at| staged.contains(&files[at].path));
    if there.is_empty() {
        return rows(files, shown, tree, folded);
    }
    let mut groups = [("Changes", not), ("Staged Changes", there)];
    if order == GroupOrder::StagedFirst {
        groups.reverse();
    }
    let listed = groups.into_iter().filter(|(_, group)| !group.is_empty());
    listed
        .flat_map(|(title, group)| {
            let heading = Row {
                depth: 0,
                file: None,
                path: String::new(),
                heading: Some(title),
            };
            std::iter::once(heading).chain(rows(files, &group, tree, folded))
        })
        .collect()
}

/// The paths from `anchor` to `to` in the order of the list.
fn range(listed: &[String], anchor: Option<&str>, to: &str) -> BTreeSet<String> {
    let at = |path: &str| listed.iter().position(|listed| listed == path);
    match (anchor.and_then(at), at(to)) {
        (Some(from), Some(to)) => listed[from.min(to)..=from.max(to)]
            .iter()
            .cloned()
            .collect(),
        _ => BTreeSet::from([to.to_owned()]),
    }
}

impl Workbench {
    fn files_filter(&self, cx: &App) -> String {
        let fields = self.diff.fields.as_ref();
        fields.map_or_default(|fields| fields.files.read(cx).value().to_string())
    }

    fn change_list(&self, cx: &App) -> Vec<Row> {
        let shown = narrowed(&self.diff.files, &self.files_filter(cx));
        let view = (self.diff.listing.tree, &self.diff.listing.folded);
        // Only what is not committed has something staged.
        let staged: &[String] = if self.diff.scope == Scope::Uncommitted {
            &self.diff.source.staged
        } else {
            &[]
        };
        let order = self.prefs.source_control.group_order;
        grouped(&self.diff.files, &shown, view, staged, order)
    }

    /// The paths of the files that are listed, in order.
    fn listed_files(&self, cx: &App) -> Vec<String> {
        let rows = self.change_list(cx).into_iter();
        rows.filter(|row| row.file.is_some())
            .map(|row| row.path)
            .collect()
    }

    /// The chosen files that are seen: nothing is done to one that is not. Conflicts are solved one by one.
    pub(in crate::workbench) fn chosen_files(&self, cx: &App) -> Vec<String> {
        let mut listed = self.listed_files(cx);
        listed.retain(|path| {
            self.diff.listing.selected.contains(path) && self.conflict_of(path).is_none()
        });
        listed
    }

    /// A row of a file was pressed: with Ctrl or Shift it is chosen, else its diff is shown.
    pub(in crate::workbench) fn press_change(
        &mut self,
        path: &str,
        held: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if held.shift {
            let listed = self.listed_files(cx);
            let anchor = self.diff.listing.anchor.as_deref();
            self.diff.listing.selected = range(&listed, anchor, path);
        } else if held.control || held.platform {
            if !self.diff.listing.selected.remove(path) {
                self.diff.listing.selected.insert(path.to_owned());
            }
            self.diff.listing.anchor = Some(path.to_owned());
        } else {
            self.diff.listing.selected.clear();
            self.diff.listing.anchor = Some(path.to_owned());
            if self.conflict_of(path).is_some() {
                self.open_conflict(path.to_owned(), window, cx);
            } else {
                self.show_file(path.to_owned(), window, cx);
            }
        }
        cx.notify();
    }

    /// Open the changed file itself, not its diff.
    pub(in crate::workbench) fn open_change(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self.diff.top.join(path);
        if file.is_file() {
            self.view_file(&file, window, cx);
        }
    }

    fn change_menu(
        workbench: &WeakEntity<Self>,
        path: &str,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        // The menu of a chosen row is of all that are chosen.
        let chosen = this.chosen_files(cx);
        let several = chosen.len() > 1 && chosen.iter().any(|chosen| chosen == path);
        let paths = if several {
            chosen
        } else {
            vec![path.to_owned()]
        };
        let absolute = this.diff.top.join(path).display().to_string();
        let gone = !this.diff.top.join(path).is_file();
        let editable = this.diff.scope == Scope::Uncommitted && this.conflict_of(path).is_none();
        let item = |label: &'static str, act: Chosen| {
            let workbench = workbench.clone();
            PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                let _ = workbench.update(cx, |this, cx| act(this, window, cx));
            })
        };
        let open = path.to_owned();
        let relative = path.to_owned();
        let copy = |text: String| -> Chosen {
            Box::new(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
        };
        let menu = menu
            .item(
                item(
                    "Open File",
                    Box::new(move |this, window, cx| this.open_change(&open, window, cx)),
                )
                .disabled(gone),
            )
            .item(item("Copy Path", copy(absolute)))
            .item(item("Copy Relative Path", copy(relative)));
        if !editable {
            return menu;
        }
        let staged = |path: &String| this.diff.source.staged.contains(path);
        let to_unstage: Vec<String> = paths.iter().filter(|p| staged(p)).cloned().collect();
        let (stage, discard) = (paths.clone(), paths);
        let none_staged = to_unstage.is_empty();
        menu.separator()
            .item(item(
                "Stage",
                Box::new(move |this, window, cx| {
                    this.act(Act::StageMany(stage.clone()), window, cx);
                }),
            ))
            .item(
                item(
                    "Unstage",
                    Box::new(move |this, window, cx| {
                        this.act(Act::UnstageMany(to_unstage.clone()), window, cx);
                    }),
                )
                .disabled(none_staged),
            )
            .item(item(
                "Discard Changes",
                Box::new(move |this, window, cx| {
                    this.ask_discard(Some(discard.clone()), window, cx);
                }),
            ))
    }

    fn change_group_row(title: &'static str, at: usize, cx: &Context<Self>) -> AnyElement {
        div()
            .debug_selector(move || format!("change-group-{at}-{title}"))
            .flex_none()
            .pt_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(tr(title))
            .into_any_element()
    }

    fn directory_row(&self, row: &Row, at: usize, cx: &Context<Self>) -> AnyElement {
        let folded = self.diff.listing.folded.contains(&row.path);
        let chevron = if folded {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let name = row.path.rsplit('/').next().unwrap_or_default().to_owned();
        let path = row.path.clone();
        div()
            .id(("changed-directory", at))
            .debug_selector(move || format!("changed-directory-{at}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(26.))
            .pl(px(4.) + px(12.) * row.depth)
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(Icon::new(chevron).size_3())
            .child(name)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.diff.listing.folded.remove(&path) {
                    this.diff.listing.folded.insert(path.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn file_row(&self, row: &Row, index: usize, cx: &Context<Self>) -> AnyElement {
        let Some(file) = self.diff.files.get(index) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let path = file.path.clone();
        let counts = file.lines.map_or_else(
            || "binary".to_owned(),
            |(added, removed)| format!("+{added} -{removed}"),
        );
        let color = crate::look::git_color(file.status, cx);
        let shown = self.overlay == Some(Overlay::Diff)
            && !self.diff.all
            && self.diff.chosen.as_ref() == Some(&file.path);
        let selected = self.diff.listing.selected.contains(&file.path);
        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        // The tree says where it is.
        let folder = if self.diff.listing.tree { "" } else { folder };
        let conflict = self.conflict_of(&file.path);
        let stage =
            (!matches!(self.diff.scope, Scope::Commit(_)) && conflict.is_none()).then(|| {
                if self.diff.source.staged.contains(&file.path) {
                    Self::act_icon(
                        ("unstage", index),
                        IconName::Minus,
                        Act::Unstage(path.clone()),
                        cx,
                    )
                } else {
                    Self::act_icon(
                        ("stage", index),
                        IconName::Plus,
                        Act::Stage(path.clone()),
                        cx,
                    )
                }
            });
        let workbench = cx.weak_entity();
        let of_menu = path.clone();
        div()
            .id(("changed", index))
            .debug_selector(move || format!("changed-{index}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(26.))
            .pl(px(4.) + px(12.) * row.depth)
            .pr_1()
            .rounded_md()
            .cursor_pointer()
            .when(shown || selected, |row| row.bg(cx.theme().sidebar_accent))
            .when(selected, |row| row.border_1().border_color(cx.theme().ring))
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .children(stage)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap_2()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(name.to_owned())
                    .child(div().text_xs().text_color(muted).child(folder.to_owned()))
                    .children(conflict.map(|c| Self::conflict_label(c, cx))),
            )
            .children(conflict.map_or_default(|c| Self::resolution_buttons(index, c, cx)))
            .child(Self::open_icon(index, path.clone(), cx))
            .children(self.discard_icon(index, &file.path, cx))
            .child(div().text_xs().text_color(muted).child(counts))
            .child(
                div()
                    .text_xs()
                    .text_color(color)
                    .child(file.status.to_string()),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.press_change(&path, event.modifiers(), window, cx);
            }))
            .context_menu(move |menu, _, cx| Self::change_menu(&workbench, &of_menu, menu, cx))
            .into_any_element()
    }

    fn open_icon(index: usize, path: String, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id(("open-changed", index))
            .debug_selector(move || format!("open-changed-{index}"))
            .flex_none()
            .size_5()
            .flex()
            .items_center()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::FileText).size_3p5())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_change(&path, window, cx);
            }))
    }

    /// What is done to the chosen files.
    fn bulk_bar(&self, chosen: Vec<String>, cx: &Context<Self>) -> Option<AnyElement> {
        if chosen.is_empty() || self.diff.scope != Scope::Uncommitted {
            return None;
        }
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .cursor_pointer()
                .child(tr(label))
        };
        let count = trf("{} selected", &[&chosen.len().to_string()]);
        let (stage, discard) = (chosen.clone(), chosen.clone());
        let mut unstage = chosen;
        unstage.retain(|path| self.diff.source.staged.contains(path));
        let unstage_button = (!unstage.is_empty()).then(|| {
            button("unstage-selected", "Unstage").on_click(cx.listener(
                move |this, _, window, cx| {
                    this.act(Act::UnstageMany(unstage.clone()), window, cx);
                },
            ))
        });
        Some(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_2()
                .text_xs()
                .child(div().flex_1().child(count))
                .child(button("stage-selected", "Stage").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.act(Act::StageMany(stage.clone()), window, cx);
                    },
                )))
                .children(unstage_button)
                .child(button("discard-selected", "Discard").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_discard(Some(discard.clone()), window, cx);
                    },
                )))
                .child(
                    button("clear-selected", "Clear").on_click(cx.listener(|this, _, _, cx| {
                        this.diff.listing.selected.clear();
                        cx.notify();
                    })),
                )
                .into_any_element(),
        )
    }

    /// The filter, the switch between list and tree, what is done with the chosen ones, and the files.
    pub(super) fn listing_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(fields) = &self.diff.fields else {
            return Vec::new();
        };
        if self.diff.files.is_empty() {
            return Vec::new();
        }
        let tree = self.diff.listing.tree;
        let switch = div()
            .id("view-as-tree")
            .debug_selector(|| "view-as-tree".to_owned())
            .flex_none()
            .px_1()
            .cursor_pointer()
            .text_xs()
            .child(tr(if tree { "View as list" } else { "View as tree" }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.diff.listing.tree = !this.diff.listing.tree;
                cx.notify();
            }));
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(div().flex_1().child(Input::new(&fields.files)))
            .child(switch)
            .into_any_element();
        let mut all = vec![head];
        all.extend(self.bulk_bar(self.chosen_files(cx), cx));
        let rows = self.change_list(cx);
        all.extend(rows.iter().enumerate().map(|(at, row)| {
            if let Some(title) = row.heading {
                return Self::change_group_row(title, at, cx);
            }
            row.file.map_or_else(
                || self.directory_row(row, at, cx),
                |index| self.file_row(row, index, cx),
            )
        }));
        all
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, ChangedFile, GroupOrder, grouped, narrowed, range, rows};

    fn file(path: &str) -> ChangedFile {
        ChangedFile {
            path: path.to_owned(),
            status: 'M',
            lines: None,
        }
    }

    #[test]
    fn what_is_staged_is_listed_apart_in_the_chosen_order() {
        let files = ["a", "b", "c"].map(file);
        let folded = BTreeSet::new();
        let listed = |staged: &[String], order| {
            grouped(&files, &[0, 1, 2], (false, &folded), staged, order)
                .into_iter()
                .map(|row| row.heading.map_or(row.path, str::to_owned))
                .collect::<Vec<_>>()
        };
        let staged = ["b".to_owned()];
        assert_eq!(
            listed(&staged, GroupOrder::ChangesFirst),
            ["Changes", "a", "c", "Staged Changes", "b"]
        );
        assert_eq!(
            listed(&staged, GroupOrder::StagedFirst),
            ["Staged Changes", "b", "Changes", "a", "c"]
        );
        // Without anything staged there is nothing to set apart.
        assert_eq!(listed(&[], GroupOrder::StagedFirst), ["a", "b", "c"]);
    }

    #[test]
    fn the_filter_narrows_and_the_tree_folds() {
        let files = ["A/b/one", "A/two", "three"].map(file);
        assert_eq!(narrowed(&files, " a/ "), [0, 1]);
        let paths = |folded: &[&str]| {
            let folded = folded
                .iter()
                .map(|&f| f.to_owned())
                .collect::<BTreeSet<_>>();
            let found = rows(&files, &[0, 1, 2], true, &folded).into_iter();
            found.map(|row| (row.path, row.file)).collect::<Vec<_>>()
        };
        let at = |path: &str, file| (path.to_owned(), file);
        assert_eq!(
            paths(&[]),
            [
                at("A", None),
                at("A/b", None),
                at("A/b/one", Some(0)),
                at("A/two", Some(1)),
                at("three", Some(2)),
            ]
        );
        assert_eq!(paths(&["A"]), [at("A", None), at("three", Some(2))]);
    }

    #[test]
    fn shift_takes_what_is_between_in_either_direction() {
        let listed = ["a", "b", "c"].map(str::to_owned);
        let chosen = |anchor, to| range(&listed, anchor, to).into_iter().collect::<Vec<_>>();
        assert_eq!(chosen(Some("c"), "b"), ["b", "c"]);
        assert_eq!(chosen(Some("gone"), "b"), ["b"]);
    }
}
