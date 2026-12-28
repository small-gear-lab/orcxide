// The list of the changed files, its selection, its filter, its view as a tree and the menu of a row follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/source-control/listing/use-selection.ts
//   src/renderer/src/components/right-sidebar/source-control/listing/file-filter.ts
//   src/renderer/src/components/right-sidebar/source-control/listing/entry-context-menu.tsx
//   src/renderer/src/components/right-sidebar/source-control/listing/tree-directory-rows.tsx
//   src/renderer/src/components/right-sidebar/source-control/commit/bulk-action-bar.tsx
// The groups, their order and what their headings do follow it at commit 2d3012bf3b93:
//   src/shared/source-control/listing/source-control-section-order.ts
//   src/shared/source-control/listing/source-control-discard-all-sequence.ts
//   src/renderer/src/components/right-sidebar/source-control/listing/uncommitted-sections.tsx
//   src/renderer/src/components/right-sidebar/source-control/listing/section-header.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The changed files: as a list or a tree, narrowed by name, several of them chosen at once.

use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{ChangedFile, Scope, Source, SubmoduleChanges};

use super::Act;
use crate::config::{ChangesView, GroupOrder};
use crate::i18n::{tr, trf};
use crate::workbench::{Overlay, Workbench, explorer};

/// What an entry of the menu does.
type Chosen = Box<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

/// How the files are listed.
#[derive(Default)]
pub(in crate::workbench) struct Listing {
    /// The paths that are chosen.
    selected: BTreeSet<String>,
    /// Where a choice with Shift starts.
    anchor: Option<String>,
    /// The folded directories of the tree.
    folded: BTreeSet<String>,
    /// The folded groups.
    closed: BTreeSet<Group>,
    /// The unfolded submodules, by path and by whether it is the row of what is staged.
    unfolded: BTreeSet<(String, bool)>,
}

/// A group of the changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::workbench) enum Group {
    Conflicts,
    Changes,
    Staged,
    Committed,
}

impl Group {
    const fn title(self) -> &'static str {
        match self {
            Self::Conflicts => "Conflicts",
            Self::Changes => "Changes",
            Self::Staged => "Staged",
            Self::Committed => "Committed on Branch",
        }
    }

    /// Whether the file belongs to the group. One that is staged in part is in two.
    fn holds(self, file: &ChangedFile, (source, committed): (&Source, &[String])) -> bool {
        let listed = |paths: &[String]| paths.contains(&file.path);
        if listed(committed) {
            return self == Self::Committed;
        }
        let conflict = source.conflicts.iter().any(|c| c.path == file.path);
        let untracked = file.status == '?';
        let staged = listed(&source.staged);
        match self {
            Self::Conflicts => conflict,
            // As in Orca, what git does not track yet is among the changes.
            Self::Changes => !conflict && (untracked || !staged || listed(&source.unstaged)),
            Self::Staged => !conflict && !untracked && staged,
            Self::Committed => false,
        }
    }
}

/// A row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    depth: usize,
    /// The place of the file among the changes; none for a directory.
    file: Option<usize>,
    path: String,
    /// The group that the row is in.
    group: Option<Group>,
    /// How many files the group has, on the title of one, which is neither a file nor a directory.
    heading: Option<usize>,
    /// What the row is when it is under an unfolded submodule.
    within: Option<Within>,
}

/// A row under a submodule.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Within {
    File { file: ChangedFile, staged: bool },
    Directory { staged: bool },
    Loading,
    Empty,
    Failed(String),
}

/// What is listed under the unfolded submodule at `root`, with the depth of its own row.
fn under_submodule(
    found: Option<&Result<SubmoduleChanges, String>>,
    (root, staged): (&str, bool),
    (depth, tree, folded): (usize, bool, &BTreeSet<String>),
    group: Option<Group>,
) -> Vec<Row> {
    let row = |depth, path: String, within| Row {
        depth,
        file: None,
        path,
        group,
        heading: None,
        within: Some(within),
    };
    let note = |within| vec![row(depth + 1, root.to_owned(), within)];
    let changes = match found {
        None => return note(Within::Loading),
        Some(Err(error)) => return note(Within::Failed(error.clone())),
        Some(Ok(changes)) => changes,
    };
    let mut under = Vec::new();
    if let Some(problem) = &changes.problem {
        under.extend(note(Within::Failed(problem.clone())));
    }
    if changes.files.is_empty() {
        if under.is_empty() {
            return note(Within::Empty);
        }
        return under;
    }
    let inner: Vec<ChangedFile> = changes
        .files
        .iter()
        .map(|file| ChangedFile {
            path: file.path[root.len() + 1..].to_owned(),
            ..file.clone()
        })
        .collect();
    let all: Vec<usize> = (0..inner.len()).collect();
    under.extend(
        // Its folders are folded under the name they have in the workspace.
        rows(&inner, &all, tree, &folded_within(folded, root))
            .into_iter()
            .map(|listed| {
                let within = listed
                    .file
                    .map_or(Within::Directory { staged }, |at| Within::File {
                        file: changes.files[at].clone(),
                        staged,
                    });
                row(
                    depth + 1 + listed.depth,
                    format!("{root}/{}", listed.path),
                    within,
                )
            }),
    );
    under
}

fn folded_within(folded: &BTreeSet<String>, root: &str) -> BTreeSet<String> {
    let prefix = format!("{root}/");
    (folded.iter())
        .filter_map(|path| path.strip_prefix(&prefix))
        .map(str::to_owned)
        .collect()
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
            group: None,
            heading: None,
            within: None,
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
            group: None,
            heading: None,
            within: None,
        })
        .collect()
}

/// The rows under the titles of their groups, with what is only committed last.
fn grouped(
    files: &[ChangedFile],
    shown: &[usize],
    (tree, folded, closed): (bool, &BTreeSet<String>, &BTreeSet<Group>),
    (source, committed): (&Source, &[String]),
    order: GroupOrder,
) -> Vec<Row> {
    let mut groups = [Group::Changes, Group::Staged];
    if order == GroupOrder::StagedFirst {
        groups.rotate_right(1);
    }
    let listed = std::iter::once(Group::Conflicts)
        .chain(groups)
        .chain([Group::Committed]);
    listed
        .flat_map(|group| {
            let there: Vec<usize> = shown
                .iter()
                .copied()
                .filter(|&at| group.holds(&files[at], (source, committed)))
                .collect();
            if there.is_empty() {
                return Vec::new();
            }
            let heading = Row {
                depth: 0,
                file: None,
                path: String::new(),
                group: Some(group),
                heading: Some(there.len()),
                within: None,
            };
            let mut under = vec![heading];
            if !closed.contains(&group) {
                under.extend(
                    rows(files, &there, tree, folded)
                        .into_iter()
                        .map(|mut row| {
                            row.group = Some(group);
                            row
                        }),
                );
            }
            under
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
        let listing = &self.diff.listing;
        let apart = (&self.diff.source, self.diff.committed.as_slice());
        // One commit has no groups; a comparison has them when something in it is not committed yet or is apart.
        let plain = match self.diff.scope {
            Scope::Uncommitted => false,
            Scope::Commit(_) => true,
            _ => apart.1.is_empty() && apart.0.staged.is_empty(),
        };
        let listed = if plain {
            rows(
                &self.diff.files,
                &shown,
                self.changes_as_tree(),
                &listing.folded,
            )
        } else {
            let view = (self.changes_as_tree(), &listing.folded, &listing.closed);
            let order = self.prefs.source_control.group_order;
            grouped(&self.diff.files, &shown, view, apart, order)
        };
        self.with_submodules(listed)
    }

    /// The submodule whose row this is, when it can be unfolded: its path and whether the row is of what is staged.
    fn unfoldable(&self, row: &Row) -> Option<(String, bool)> {
        if self.diff.scope != Scope::Uncommitted || row.within.is_some() {
            return None;
        }
        let staged = match row.group? {
            Group::Changes => false,
            Group::Staged => true,
            Group::Conflicts | Group::Committed => return None,
        };
        let path = &self.diff.files.get(row.file?)?.path;
        (self.diff.source.submodules.iter())
            .any(|sub| &sub.path == path && sub.expandable(staged))
            .then(|| (path.clone(), staged))
    }

    /// The rows, with what is inside the unfolded submodules under theirs.
    fn with_submodules(&self, listed: Vec<Row>) -> Vec<Row> {
        let listing = &self.diff.listing;
        if listing.unfolded.is_empty() {
            return listed;
        }
        let tree = self.changes_as_tree();
        let mut all = Vec::new();
        for row in listed {
            let key = self
                .unfoldable(&row)
                .filter(|key| listing.unfolded.contains(key));
            let at = (row.depth, tree, &listing.folded);
            let group = row.group;
            all.push(row);
            if let Some((root, staged)) = key {
                let found = self.diff.within.get(&(root.clone(), staged));
                all.extend(under_submodule(found, (&root, staged), at, group));
            }
        }
        all
    }

    /// The unfolded submodules that are still ones that can be, whose insides are read with the changes.
    pub(super) fn unfolded_submodules(&self) -> Vec<(String, bool)> {
        (self.diff.listing.unfolded.iter())
            .filter(|(path, staged)| {
                (self.diff.source.submodules.iter())
                    .any(|sub| &sub.path == path && sub.expandable(*staged))
            })
            .cloned()
            .collect()
    }

    fn flip_submodule(&mut self, key: (String, bool), window: &Window, cx: &mut Context<Self>) {
        if !self.diff.listing.unfolded.remove(&key) {
            self.diff.within.remove(&key);
            self.diff.listing.unfolded.insert(key);
            self.read_changes(window, cx);
        }
        cx.notify();
    }

    /// Whether the workspace can stage nothing of the file: it is a submodule of which only the inside changed.
    fn worktree_only(&self, path: &str) -> bool {
        (self.diff.source.submodules.iter()).any(|sub| sub.path == path && sub.worktree_only())
    }

    /// The paths of the files that are listed, in order.
    fn listed_files(&self, cx: &App) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let rows = self.change_list(cx).into_iter();
        // A file that is staged in part has two rows.
        rows.filter(|row| row.file.is_some() && seen.insert(row.path.clone()))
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
        (path, keeps_staged): (&str, bool),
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
        let file = this.diff.top.join(path);
        let reveal = item(
            "Open in File Explorer",
            Box::new(move |this, window, cx| this.show_in_explorer(&file, window, cx)),
        );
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
            return menu.separator().item(reveal);
        }
        let staged = |path: &String| this.diff.source.staged.contains(path);
        let to_unstage: Vec<String> = paths.iter().filter(|p| staged(p)).cloned().collect();
        let mut stage = paths.clone();
        stage.retain(|path| !this.worktree_only(path));
        let (discard, none_stageable) = (paths, stage.is_empty());
        let none_staged = to_unstage.is_empty();
        menu.separator()
            .item(
                item(
                    "Stage",
                    Box::new(move |this, window, cx| {
                        this.act(Act::StageMany(stage.clone()), window, cx);
                    }),
                )
                .disabled(none_stageable),
            )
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
                    if keeps_staged && !several {
                        this.ask_discard_unstaged(discard.clone(), window, cx);
                    } else {
                        this.ask_discard(Some(discard.clone()), window, cx);
                    }
                }),
            ))
            .separator()
            .item(reveal)
    }

    /// The files of `group` under the directory `path`.
    fn under(&self, group: Group, path: &str) -> Vec<&ChangedFile> {
        let inside = format!("{path}/");
        (self.diff.files.iter())
            .filter(|file| file.path.starts_with(&inside))
            .filter(|file| group.holds(file, (&self.diff.source, &self.diff.committed)))
            .collect()
    }

    /// What is done with all the files of a directory, as in Orca: under "Changes" they are discarded or staged, under
    /// "Staged" unstaged. Nothing while the list is narrowed, which shows only some of them.
    fn directory_actions(&self, row: &Row, at: usize, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        if row.within.is_some()
            || self.diff.scope != Scope::Uncommitted
            || !self.files_filter(cx).trim().is_empty()
        {
            return Vec::new();
        }
        let Some(group @ (Group::Changes | Group::Staged)) = row.group else {
            return Vec::new();
        };
        let files = self.under(group, &row.path);
        let untracked = files.iter().all(|file| file.status == '?');
        let paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
        if paths.is_empty() {
            return Vec::new();
        }
        let button = |id: &'static str, name: &'static str, icon: IconName| {
            div()
                .id((id, at))
                .debug_selector(move || format!("{id}-{at}"))
                .flex_none()
                .size_5()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .hover(|button| button.bg(cx.theme().sidebar_accent))
                .child(Icon::new(icon).size_3p5())
                .tooltip(move |window, cx| Tooltip::new(tr(name)).build(window, cx))
        };
        let stageable: Vec<String> = (paths.iter())
            .filter(|path| !self.worktree_only(path))
            .cloned()
            .collect();
        let act = |act: Act| {
            cx.listener(move |this, _: &ClickEvent, window: &mut Window, cx| {
                cx.stop_propagation();
                this.act(act.clone(), window, cx);
            })
        };
        if group == Group::Staged {
            return vec![
                button("unstage-folder", "Unstage folder", IconName::Minus)
                    .on_click(act(Act::UnstageMany(paths))),
            ];
        }
        let (name, icon) = if untracked {
            ("Delete untracked in folder", IconName::Trash)
        } else {
            ("Discard folder", IconName::Undo2)
        };
        let lost = paths;
        let discard = button("discard-folder", name, icon).on_click(cx.listener(
            move |this, _, window, cx| {
                cx.stop_propagation();
                // As for a row under "Changes", what is staged stays.
                this.ask_discard_unstaged(lost.clone(), window, cx);
            },
        ));
        let stage = (!stageable.is_empty()).then(|| {
            button("stage-folder", "Stage folder", IconName::Plus)
                .on_click(act(Act::StageMany(stageable)))
        });
        std::iter::once(discard).chain(stage).collect()
    }

    /// The title of a group, which folds it, and what is done with all its files.
    fn change_group_row(
        &self,
        group: Group,
        (count, at): (usize, usize),
        cx: &Context<Self>,
    ) -> AnyElement {
        let title = group.title();
        let chevron = if self.diff.listing.closed.contains(&group) {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        // As in Orca, nothing is done to all while the list is narrowed; a comparison only looks.
        let whole =
            self.diff.scope == Scope::Uncommitted && self.files_filter(cx).trim().is_empty();
        let all = whole.then(|| {
            let files = self.diff.files.iter();
            let paths: Vec<String> = files
                .filter(|file| group.holds(file, (&self.diff.source, &[])))
                .map(|file| file.path.clone())
                .collect();
            match group {
                Group::Changes => Some((
                    "stage-group",
                    "Stage all",
                    IconName::Plus,
                    Act::StageMany(paths),
                )),
                Group::Staged => {
                    let act = Act::UnstageMany(paths);
                    Some(("unstage-group", "Unstage all", IconName::Minus, act))
                }
                Group::Conflicts | Group::Committed => None,
            }
        });
        let button = all.flatten().map(|(id, name, icon, act)| {
            div()
                .id((id, at))
                .debug_selector(move || format!("{id}-{title}"))
                .flex_none()
                .size_5()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .hover(|button| button.bg(cx.theme().sidebar_accent))
                .child(Icon::new(icon).size_3p5())
                .tooltip(move |window, cx| Tooltip::new(tr(name)).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.act(act.clone(), window, cx);
                }))
        });
        div()
            .id(("change-group", at))
            .debug_selector(move || format!("change-group-{at}-{title}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .pt_1()
            .cursor_pointer()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(title)))
            .child(count.to_string())
            .child(Icon::new(chevron).size_3())
            .child(div().flex_1())
            .children(button)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.diff.listing.closed.remove(&group) {
                    this.diff.listing.closed.insert(group);
                }
                cx.notify();
            }))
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
            .child(div().flex_1().min_w_0().truncate().child(name))
            .children(self.directory_actions(row, at, cx))
            .children(row.group.filter(|_| row.within.is_none()).map(|group| {
                div()
                    .flex_none()
                    .pr_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.under(group, &row.path).len().to_string())
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.diff.listing.folded.remove(&path) {
                    this.diff.listing.folded.insert(path.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn file_row(&self, row: &Row, (index, at): (usize, usize), cx: &Context<Self>) -> AnyElement {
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
        let unfoldable = self.unfoldable(row);
        let chevron = unfoldable
            .as_ref()
            .map(|key| self.submodule_chevron(key, index));
        // As in Orca, the parent stages the commit of a submodule, not what is changed inside; that is said.
        let inside_only = row.group == Some(Group::Changes) && self.worktree_only(&file.path);
        let shown = self.overlay == Some(Overlay::Diff)
            && self.diff.inside.is_none()
            && !self.diff.all
            && self.diff.chosen.as_ref() == Some(&file.path);
        let selected = self.diff.listing.selected.contains(&file.path);
        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        // The tree says where it is.
        let folder = if self.changes_as_tree() { "" } else { folder };
        let conflict = self.conflict_of(&file.path);
        let stage = (!matches!(self.diff.scope, Scope::Commit(_))
            && conflict.is_none()
            && row.group != Some(Group::Committed)
            && !(row.group == Some(Group::Changes) && self.worktree_only(&file.path)))
        .then(|| {
            let staged = row.group.map_or_else(
                || self.diff.source.staged.contains(&file.path),
                |group| group == Group::Staged,
            );
            if staged {
                Self::act_icon(
                    ("unstage", at),
                    IconName::Minus,
                    Act::Unstage(path.clone()),
                    cx,
                )
            } else {
                Self::act_icon(("stage", at), IconName::Plus, Act::Stage(path.clone()), cx)
            }
        });
        let workbench = cx.weak_entity();
        let of_menu = path.clone();
        // As in Orca, discarding from a row under "Changes" leaves what is staged.
        let keeps_staged = row.group == Some(Group::Changes);
        div()
            .id(("changed", at))
            .debug_selector(move || format!("changed-{index}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .min_h(px(26.))
            .pl(px(4.) + px(12.) * row.depth)
            .pr_1()
            .rounded_md()
            .cursor_pointer()
            .when(shown || selected, |row| row.bg(cx.theme().sidebar_accent))
            .when(selected, |row| row.border_1().border_color(cx.theme().ring))
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .children(chevron)
            .children(stage)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap_x_2()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(name.to_owned())
                    .child(div().text_xs().text_color(muted).child(folder.to_owned()))
                    .children(conflict.map(|c| Self::conflict_label(c, cx)))
                    .children(inside_only.then(|| Self::inside_only_note(at, cx))),
            )
            .children(conflict.map_or_default(|c| Self::resolution_buttons(index, c, cx)))
            .child(Self::open_icon(index, path.clone(), cx))
            .children(self.discard_icon(index, &file.path, keeps_staged, cx))
            .child(div().text_xs().text_color(muted).child(counts))
            .child(
                div()
                    .text_xs()
                    .text_color(color)
                    .child(file.status.to_string()),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                match &unfoldable {
                    // The second click of a double one would fold it again.
                    Some(_) if event.click_count() > 1 => {}
                    Some(key) => this.flip_submodule(key.clone(), window, cx),
                    None => this.press_change(&path, event.modifiers(), window, cx),
                }
            }))
            .context_menu(move |menu, _, cx| {
                Self::change_menu(&workbench, (&of_menu, keeps_staged), menu, cx)
            })
            .into_any_element()
    }

    fn submodule_chevron(&self, key: &(String, bool), index: usize) -> Div {
        let icon = if self.diff.listing.unfolded.contains(key) {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        div()
            .debug_selector(move || format!("submodule-{index}"))
            .flex_none()
            .child(Icon::new(icon).size_3())
    }

    fn inside_only_note(at: usize, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id(("inside-only", at))
            .debug_selector(move || format!("inside-only-{at}"))
            .w_full()
            .truncate()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(tr("Stage inside submodule"))
            .tooltip(|window, cx| {
                let why = "The parent repo (including Stage All) cannot stage file changes inside a submodule";
                Tooltip::new(tr(why)).build(window, cx)
            })
    }

    /// A row under a submodule: nothing there is staged or discarded from the workspace.
    fn within_row(&self, row: &Row, at: usize, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let base = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(26.))
            .pl(px(4.) + px(12.) * row.depth)
            .pr_1()
            .rounded_md()
            .text_xs();
        let note = |id: &'static str, text: SharedString, color: Hsla| {
            base.debug_selector(move || id.to_owned())
                .text_color(color)
                .child(div().min_w_0().truncate().child(text))
                .into_any_element()
        };
        let Some(within) = &row.within else {
            return div().into_any_element();
        };
        match within {
            Within::Loading => note(
                "submodule-loading",
                tr("Loading submodule changes…").into(),
                muted,
            ),
            Within::Empty => note(
                "submodule-empty",
                tr("No changes in submodule").into(),
                muted,
            ),
            Within::Failed(error) => {
                let said = if error.is_empty() {
                    tr("Failed to load submodule changes").into()
                } else {
                    error.clone().into()
                };
                note("submodule-failed", said, cx.theme().danger)
            }
            Within::Directory { .. } => self.directory_row(row, at, cx),
            Within::File { file, staged } => self.inside_file_row(row, (file, *staged), at, cx),
        }
    }

    fn inside_file_row(
        &self,
        row: &Row,
        (file, staged): (&ChangedFile, bool),
        at: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let path = file.path.clone();
        let shown = self.overlay == Some(Overlay::Diff)
            && !self.diff.all
            && self.diff.inside == Some(staged)
            && self.diff.chosen.as_ref() == Some(&file.path);
        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        let folder = if self.changes_as_tree() { "" } else { folder };
        let counts = file.lines.map_or_else(
            || "binary".to_owned(),
            |(added, removed)| format!("+{added} -{removed}"),
        );
        let workbench = cx.weak_entity();
        let of_menu = path.clone();
        let muted = cx.theme().muted_foreground;
        div()
            .id(("changed-inside", at))
            .debug_selector(move || format!("changed-inside-{at}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(26.))
            .pl(px(4.) + px(12.) * row.depth)
            .pr_1()
            .rounded_md()
            .cursor_pointer()
            .when(shown, |row| row.bg(cx.theme().sidebar_accent))
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap_2()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(name.to_owned())
                    .child(div().text_xs().text_color(muted).child(folder.to_owned())),
            )
            .child(Self::open_icon(at, path.clone(), cx))
            .child(div().text_xs().text_color(muted).child(counts))
            .child(
                div()
                    .text_xs()
                    .text_color(crate::look::git_color(file.status, cx))
                    .child(file.status.to_string()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_inside(path.clone(), staged, window, cx);
            }))
            .context_menu(move |menu, _, cx| Self::inside_menu(&workbench, &of_menu, menu, cx))
            .into_any_element()
    }

    fn inside_menu(
        workbench: &WeakEntity<Self>,
        path: &str,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let file = this.read(cx).diff.top.join(path);
        let item = |label: &'static str, act: Chosen| {
            let workbench = workbench.clone();
            PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                let _ = workbench.update(cx, |this, cx| act(this, window, cx));
            })
        };
        let copy = |text: String| -> Chosen {
            Box::new(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
        };
        let (open, gone) = (path.to_owned(), !file.is_file());
        menu.item(
            item(
                "Open File",
                Box::new(move |this, window, cx| this.open_change(&open, window, cx)),
            )
            .disabled(gone),
        )
        .item(item("Copy Path", copy(file.display().to_string())))
        .item(item("Copy Relative Path", copy(path.to_owned())))
        .separator()
        .item(item(
            "Open in File Explorer",
            Box::new(move |this, window, cx| this.show_in_explorer(&file, window, cx)),
        ))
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

    fn changes_as_tree(&self) -> bool {
        self.prefs.source_control.view_mode == ChangesView::Tree
    }

    /// Show the changes as a tree or as a list, and keep that.
    fn flip_changes_listing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (view, written) = if self.changes_as_tree() {
            (ChangesView::List, "list")
        } else {
            (ChangesView::Tree, "tree")
        };
        self.prefs.source_control.view_mode = view;
        self.keep_setting("source_control.view_mode", written.into(), window, cx);
        cx.notify();
    }

    /// The filter, the switch between list and tree, what is done with the chosen ones, and the files.
    pub(super) fn listing_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(fields) = &self.diff.fields else {
            return Vec::new();
        };
        if self.diff.files.is_empty() {
            return Vec::new();
        }
        let tree = self.changes_as_tree();
        let switch = div()
            .id("view-as-tree")
            .debug_selector(|| "view-as-tree".to_owned())
            .flex_none()
            .px_1()
            .cursor_pointer()
            .text_xs()
            .child(tr(if tree { "View as list" } else { "View as tree" }))
            .on_click(cx.listener(|this, _, window, cx| {
                this.flip_changes_listing(window, cx);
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
            if let Some((group, count)) = row.group.zip(row.heading) {
                return self.change_group_row(group, (count, at), cx);
            }
            if row.within.is_some() {
                return self.within_row(row, at, cx);
            }
            row.file.map_or_else(
                || self.directory_row(row, at, cx),
                |index| self.file_row(row, (index, at), cx),
            )
        }));
        all
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, ChangedFile, Group, GroupOrder, Source, grouped, narrowed, range, rows};

    fn file(path: &str) -> ChangedFile {
        ChangedFile {
            path: path.to_owned(),
            status: 'M',
            lines: None,
        }
    }

    #[test]
    fn what_is_not_committed_is_listed_in_groups_in_the_chosen_order() {
        let mut files = ["a", "b", "c", "new"].map(file);
        files[3].status = '?';
        let (folded, mut closed) = (BTreeSet::new(), BTreeSet::new());
        // `b` is staged whole, `c` in part.
        let source = Source {
            staged: vec!["b".to_owned(), "c".to_owned()],
            unstaged: vec!["a".to_owned(), "c".to_owned()],
            ..Source::default()
        };
        let listed = |order, closed: &BTreeSet<Group>| {
            let view = (false, &folded, closed);
            grouped(&files, &[0, 1, 2, 3], view, (&source, &[]), order)
                .into_iter()
                .map(|row| match row.heading {
                    Some(count) => format!("{} {count}", row.group.map_or("", Group::title)),
                    None => row.path,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            listed(GroupOrder::ChangesFirst, &closed),
            ["Changes 3", "a", "c", "new", "Staged 2", "b", "c"]
        );
        closed.insert(Group::Changes);
        assert_eq!(
            listed(GroupOrder::StagedFirst, &closed),
            ["Staged 2", "b", "c", "Changes 3"]
        );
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
