//! The files of a workspace as a tree, with what git says of them.

mod compact;
mod delete;
mod elsewhere;
mod follow;
mod history;
pub(super) mod operations;
mod selection;
mod transfer;
mod undo;
mod view;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Scope, changed_files, empty_directories, files_apart, follow_links};

use super::Workbench;
use crate::i18n::tr;
use crate::terminal_view::DraggedFile;

/// How many rows are drawn; more are not looked through by eye.
const ROWS: usize = 2000;

/// The tree that is shown.
#[derive(Default)]
pub(super) struct Explorer {
    root: PathBuf,
    /// Only a part of the workspace is checked out.
    sparse: bool,
    paths: Vec<String>,
    /// The letter of git by path.
    status: HashMap<String, char>,
    /// The directories that are unfolded.
    open: BTreeSet<String>,
    /// The rows that are chosen.
    chosen: selection::Selection,
    history: history::History<undo::Op>,
    drag: transfer::Drag,
    scroll: ScrollHandle,
    naming: Option<operations::Naming>,
    menu: Option<operations::Menu>,
    /// What went wrong last.
    problem: Option<SharedString>,
    /// Reading the tree again while it is shown.
    _following: Option<Task<()>>,
    /// The files that git ignores.
    ignored: HashSet<String>,
    /// Those and the directories that hold nothing else: they are shown faded.
    faded: HashSet<String>,
    view: view::View,
    /// The directories that hold one directory and nothing else, which may share its row.
    lone: HashSet<String>,
    /// The field that narrows the files by name, while it is shown.
    filter: Option<view::Filter>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) depth: usize,
    pub(super) name: String,
    pub(super) path: String,
    pub(super) directory: bool,
    /// The folders that share the row, from the top; the last is `path`. Empty for a row of one.
    pub(super) chain: Vec<String>,
}

impl Row {
    /// The paths that can be chosen in the row, from the left.
    fn paths(&self) -> &[String] {
        if self.chain.is_empty() {
            std::slice::from_ref(&self.path)
        } else {
            &self.chain
        }
    }

    fn holds(&self, path: &str) -> bool {
        self.paths().iter().any(|held| held == path)
    }
}

/// The folder that takes what is dropped on the row of `path`.
fn row_directory(path: &str, directory: bool) -> String {
    if directory {
        path.to_owned()
    } else {
        operations::parent(path).to_owned()
    }
}

#[derive(Default)]
struct Level<'a> {
    directories: BTreeMap<&'a str, Self>,
    files: BTreeSet<&'a str>,
}

/// What is visible: in each directory its directories first, then its files.
pub(super) fn rows<P: AsRef<str>>(paths: &[P], open: &BTreeSet<String>) -> Vec<Row> {
    compacted(paths, open, None)
}

/// [`rows`], with the folders that `compact` lets share a row sharing one.
fn compacted<P: AsRef<str>>(
    paths: &[P],
    open: &BTreeSet<String>,
    compact: Option<&compact::Compact>,
) -> Vec<Row> {
    let mut top = Level::default();
    for path in paths {
        let mut level = &mut top;
        let mut parts = path.as_ref().split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                level = level.directories.entry(part).or_default();
            } else if !part.is_empty() {
                // A path that ends with `/` is a directory with nothing in it.
                level.files.insert(part);
            }
        }
    }
    let mut rows = Vec::new();
    add(&top, "", 0, (open, compact), &mut rows);
    rows
}

fn add(
    level: &Level,
    above: &str,
    depth: usize,
    (open, compact): (&BTreeSet<String>, Option<&compact::Compact>),
    rows: &mut Vec<Row>,
) {
    let path = |name: &str| format!("{above}{name}");
    for (name, inner) in &level.directories {
        if rows.len() >= ROWS {
            return;
        }
        let (mut name, mut inner, mut path) = (*name, inner, path(name));
        let mut chain = Vec::new();
        let mut length = name.chars().count();
        // As in Orca, a folder that is unfolded takes its only folder onto its row.
        while let Some(compact) = compact
            && open.contains(&path)
            && inner.files.is_empty()
            && inner.directories.len() == 1
            && let Some((&child, deeper)) = inner.directories.iter().next()
            && compact.joins(&path, child, (chain.len().max(1), length))
        {
            if chain.is_empty() {
                chain.push(path.clone());
            }
            length += child.chars().count();
            path = format!("{path}/{child}");
            chain.push(path.clone());
            (name, inner) = (child, deeper);
        }
        rows.push(Row {
            depth,
            name: name.to_owned(),
            path: path.clone(),
            directory: true,
            chain,
        });
        if open.contains(&path) {
            add(inner, &format!("{path}/"), depth + 1, (open, compact), rows);
        }
    }
    let files = level.files.iter().take(ROWS.saturating_sub(rows.len()));
    rows.extend(files.map(|name| Row {
        depth,
        name: (*name).to_owned(),
        path: path(name),
        directory: false,
        chain: Vec::new(),
    }));
}

impl Explorer {
    fn rows(&self) -> Vec<Row> {
        let seen: Vec<&String> = self
            .paths
            .iter()
            .filter(|path| self.view.shows(path, &self.ignored))
            .collect();
        match &self.filter {
            Some(filter) if !filter.query.trim().is_empty() => view::matches(&seen, &filter.query),
            _ => {
                let compact = self.view.compact_folders.then(|| compact::Compact {
                    lone: &self.lone,
                    editing: self.naming.as_ref().map(|naming| naming.at.as_str()),
                });
                compacted(&seen, &self.open, compact.as_ref())
            }
        }
    }

    /// The letter of a file, or a dot for a directory with a change somewhere in it.
    fn mark(&self, row: &Row) -> Option<char> {
        if !row.directory {
            return self.status.get(&row.path).copied();
        }
        let inside = format!("{}/", row.path);
        self.status
            .keys()
            .any(|path| path.starts_with(&inside))
            .then_some('•')
    }
}

impl Workbench {
    /// The paths of the rows, for tests.
    #[cfg(test)]
    pub(super) fn listed_rows(&self) -> Vec<String> {
        self.explorer
            .rows()
            .into_iter()
            .map(|row| row.path)
            .collect()
    }

    /// The chosen path and what went wrong last, for tests.
    #[cfg(test)]
    pub(super) fn explorer_state(&self) -> (Option<String>, Option<String>) {
        let problem = self.explorer.problem.as_ref().map(ToString::to_string);
        (self.explorer.chosen.active.clone(), problem)
    }

    /// Read the files of the workspace; nothing when it is of no directory.
    pub(super) fn open_files(&mut self, window: &Window, cx: &Context<Self>) -> bool {
        let path = self.workspace().path.as_deref();
        let root = path
            .map(|path| self.start_directory(path))
            .or_else(|| self.active_view()?.read(cx).working_directory());
        let Some(root) = root else {
            return false;
        };
        if self.explorer.root != root {
            self.explorer = Explorer {
                root,
                // What is chosen to be seen holds for every workspace.
                view: self.explorer.view,
                _following: Some(Self::keep_listing(window, cx)),
                ..Explorer::default()
            };
        }
        self.follow_explorer_view();
        self.read_tree(window, cx).detach();
        true
    }

    pub(in crate::workbench) fn read_tree(&self, window: &Window, cx: &Context<Self>) -> Task<()> {
        let root = self.explorer.root.clone();
        let follow = self.prefs.follow_symlinks;
        let reading = cx.background_spawn({
            let root = root.clone();
            async move {
                // Outside of git there is no status to tell.
                let changed = changed_files(&root, Scope::Uncommitted).unwrap_or_default();
                let (mut paths, ignored) = files_apart(&root);
                let ignored: HashSet<String> = ignored.into_iter().collect();
                let faded = view::faded(&paths, &ignored);
                paths.extend(ignored.iter().cloned());
                if follow {
                    follow_links(&root, &mut paths);
                }
                paths.sort_unstable();
                // What was removed is still listed, to be seen as removed.
                paths.extend(
                    changed
                        .iter()
                        .filter(|f| f.status == 'D')
                        .map(|f| f.path.clone()),
                );
                paths.extend(
                    empty_directories(&root)
                        .into_iter()
                        .map(|directory| directory + "/"),
                );
                let status = changed.into_iter().map(|f| (f.path, f.status)).collect();
                let lone = compact::lone(&root, &paths);
                let sparse = orcxide_core::checked_out_folders(&root).is_some();
                (paths, status, ignored, faded, lone, sparse)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (paths, status, ignored, faded, lone, sparse) = reading.await;
            let _ = this.update(cx, |this, cx| {
                let explorer = &this.explorer;
                if explorer.root == root
                    && (explorer.paths != paths
                        || explorer.status != status
                        || explorer.ignored != ignored
                        || explorer.lone != lone
                        || explorer.sparse != sparse)
                {
                    this.explorer.lone = lone;
                    this.explorer.sparse = sparse;
                    this.explorer.ignored = ignored;
                    this.explorer.faded = faded;
                    this.explorer.paths = paths;
                    this.explorer.status = status;
                    cx.notify();
                }
            });
        })
    }

    /// A file that is pressed once is looked at, one that is pressed twice stays open.
    fn press_row(
        &mut self,
        index: usize,
        times: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self.explorer.rows().into_iter().nth(index);
        match file.filter(|row| !row.directory) {
            Some(row) => {
                let path = self.explorer.root.join(row.path);
                if times > 1 {
                    self.keep_file(&path, cx);
                } else if path.is_file() {
                    self.preview_file(&path, window, cx);
                }
            }
            None => self.choose_row(index, window, cx),
        }
    }

    /// Fold or unfold a directory, or open a file.
    pub(super) fn choose_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.explorer.rows().into_iter().nth(index) else {
            return;
        };
        if row.directory {
            self.toggle_folder(row.path, cx);
        } else {
            let path = self.explorer.root.join(row.path);
            if path.is_file() {
                self.view_file(&path, window, cx);
            }
        }
    }

    fn toggle_folder(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.explorer.open.remove(&path) {
            self.explorer.open.insert(path);
        }
        cx.notify();
    }

    /// The button of a row that opens it in the editor outside.
    fn outside_button(index: usize, path: PathBuf, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id(("outside", index))
            .flex_none()
            .child(
                Icon::new(IconName::ExternalLink)
                    .size_3()
                    .text_color(cx.theme().muted_foreground),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_externally(Some(path.clone()), cx);
            }))
    }

    /// What is dragged when the row of `path` is taken hold of.
    fn dragged(&self, path: &str, together: Option<&Rc<[PathBuf]>>) -> DraggedFile {
        let chosen = together.filter(|_| self.explorer.chosen.paths.contains(path));
        DraggedFile {
            path: self.explorer.root.join(path),
            chosen: chosen.cloned(),
        }
    }

    /// The chosen rows, when there are several: they are dragged together.
    fn chosen_together(&self) -> Option<Rc<[PathBuf]>> {
        let chosen = &self.explorer.chosen.paths;
        let paths = chosen.iter().map(|path| self.explorer.root.join(path));
        (chosen.len() > 1).then(|| paths.collect())
    }

    fn explorer_row(
        &self,
        index: usize,
        row: Row,
        chosen_together: Option<&Rc<[PathBuf]>>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let open = self.explorer.open.contains(&row.path);
        // In a shared row the chosen folder is marked, not the row.
        let chosen = row.chain.is_empty() && self.explorer.chosen.paths.contains(&row.path);
        let target = self.drop_target(&row.path, cx);
        let path = row.path.clone();
        let fold = row.directory.then(|| {
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size_3()
        });
        let mark = self.explorer.mark(&row);
        let color = mark.map(|mark| crate::look::git_color(mark, cx));
        let outside = (!self.prefs.editor.is_empty())
            .then(|| Self::outside_button(index, self.explorer.root.join(&row.path), cx));
        let dragged = self.dragged(&row.path, chosen_together);
        let directory = row.directory;
        let path_of_row = row.path.clone();
        let closed = (directory && !open).then(|| row.path.clone());
        let faded = self.explorer.faded.contains(&row.path);
        div()
            .id(("entry", index))
            .debug_selector(move || format!("entry-{index}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h(px(26.))
            .pl(px(8.) + px(16.) * row.depth)
            .pr_3()
            .cursor_pointer()
            .when(faded, |row| row.opacity(0.5))
            .when(chosen, |row| row.bg(cx.theme().sidebar_accent))
            .when(target, |row| row.bg(cx.theme().drop_target))
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(div().w_3().flex_none().text_color(muted).children(fold))
            .child(self.picture(&row.path, directory, open, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when_some(color, Styled::text_color)
                    .map(|name| {
                        if row.chain.is_empty() {
                            name.child(row.name)
                        } else {
                            name.flex().children(self.chain_names(
                                index,
                                &row.chain,
                                chosen_together,
                                cx,
                            ))
                        }
                    }),
            )
            .children(outside)
            .children(mark.map(|mark| {
                div()
                    .flex_none()
                    .text_xs()
                    .when_some(color, Styled::text_color)
                    .child(mark.to_string())
            }))
            // Onto a terminal, the chat, or a folder of the tree.
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .external_drag_payload(|dragged: &DraggedFile, _, _| dragged.outside())
            .on_click(cx.listener({
                let path = path.clone();
                move |this, event: &ClickEvent, window, cx| {
                    let times = event.click_count();
                    this.click_entry(&path, event.modifiers(), (index, times), window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_menu(Some(path.clone()), event.position, window, cx);
                }),
            )
            .map(|element| {
                let directory = row_directory(&path_of_row, directory);
                Self::takes_drops(element, directory, closed, cx)
            })
            .into_any_element()
    }

    /// A row, or one of the folders that share it, was clicked.
    fn click_entry(
        &mut self,
        path: &str,
        held: Modifiers,
        (index, times): (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = selection::Mode::of(held.control, held.shift);
        if mode == selection::Mode::Replace {
            self.select(path.to_owned(), cx);
            match self.row_of(path) {
                // A folder of a shared row folds by itself.
                Some((_, row)) if row.directory => self.toggle_folder(row.path, cx),
                _ => self.press_row(index, times, window, cx),
            }
        } else {
            self.choose_more(path.to_owned(), mode, cx);
        }
        // The keys act on what was pressed.
        self.focus_explorer(window, cx);
    }

    /// The names of the folders that share a row, each pressed, dragged and dropped on by itself.
    fn chain_names(
        &self,
        index: usize,
        chain: &[String],
        together: Option<&Rc<[PathBuf]>>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let names = chain.iter().enumerate().map(|(at, path)| {
            let name = path.rsplit('/').next().unwrap_or_default().to_owned();
            let chosen = self.explorer.chosen.paths.contains(path);
            let target = self.drop_target(path, cx);
            let dragged = self.dragged(path, together);
            let (clicked, menu) = (path.clone(), path.clone());
            let selector = format!("entry-{index}-{at}");
            let part = div()
                .id(("chain", index * 8 + at))
                .debug_selector(move || selector)
                .flex_none()
                .px_0p5()
                .rounded_sm()
                .when(chosen, |part| part.bg(cx.theme().sidebar_accent))
                .when(target, |part| part.bg(cx.theme().drop_target))
                .child(name)
                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    let times = event.click_count();
                    this.click_entry(&clicked, event.modifiers(), (index, times), window, cx);
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_menu(Some(menu.clone()), event.position, window, cx);
                    }),
                );
            let part = Self::takes_drops(part, path.clone(), None, cx);
            div()
                .flex()
                .flex_none()
                .children((at > 0).then(|| {
                    div()
                        .px_0p5()
                        .text_color(cx.theme().muted_foreground)
                        .child("/")
                }))
                .child(part)
                .into_any_element()
        });
        names.collect()
    }

    /// The picture of a row: that of the chosen icon theme where it has one.
    fn picture(&self, path: &str, directory: bool, open: bool, cx: &App) -> AnyElement {
        let name = path.trim_end_matches('/').rsplit('/').next();
        let themed = self.prefs.icons.as_ref().zip(name);
        let themed = themed.and_then(|(theme, name)| {
            if directory {
                theme.folder(name, open)
            } else {
                theme.file(name)
            }
        });
        if let Some(picture) = themed {
            return img(picture.clone())
                .size_3p5()
                .flex_none()
                .into_any_element();
        }
        let kind = if directory {
            IconName::Folder
        } else {
            IconName::FileText
        };
        let muted = cx.theme().muted_foreground;
        let icon = Icon::new(kind).size_3p5().flex_none().text_color(muted);
        icon.into_any_element()
    }

    /// The rows of the tree, with the field for a name where it is being typed.
    fn explorer_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let rows = self.explorer.rows().into_iter().enumerate();
        let together = self.chosen_together();
        let rows = rows.map(|(index, row)| self.explorer_row(index, row, together.as_ref(), cx));
        let mut rows: Vec<AnyElement> = rows.collect();
        let naming = self.explorer.naming.as_ref();
        if let Some(naming) = naming {
            let shown = self.explorer.rows();
            let found = shown.iter().position(|row| row.path == naming.at);
            let depth = found.map_or(0, |at| shown[at].depth);
            match found {
                Some(at) if naming.kind == operations::Kind::Rename => {
                    rows[at] = Self::name_row(naming, depth, cx);
                }
                Some(at) => rows.insert(at + 1, Self::name_row(naming, depth + 1, cx)),
                None => rows.insert(0, Self::name_row(naming, 0, cx)),
            }
        }
        rows
    }

    /// The list that scrolls, which has the keys and the menu of the space under the rows.
    fn explorer_list(&self, cx: &Context<Self>) -> Stateful<Div> {
        let list = div()
            .id("explorer")
            .track_focus(&self.explorer_focus)
            // The field for a name has the keys to itself.
            .when(self.explorer.naming.is_none(), |list| {
                list.key_context(operations::CONTEXT)
            })
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.explorer.scroll)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.open_menu(None, event.position, window, cx);
                }),
            )
            .children(self.explorer_rows(cx))
            // Under the rows is the top folder.
            .child(Self::takes_drops(
                div().id("explorer-space").flex_1().min_h(px(26.)),
                String::new(),
                None,
                cx,
            ));
        Self::explorer_actions(self.list_takes_drops(list, cx), cx)
    }

    pub(super) fn explorer_view(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.explorer_heading(cx))
            .children(self.explorer.sparse.then(|| Self::sparse_notice(cx)))
            .children(self.filter_field(cx))
            .children(self.explorer.problem.clone().map(|problem| {
                div()
                    .flex_none()
                    .px_3()
                    .text_color(cx.theme().danger)
                    .child(problem)
            }))
            .child(self.explorer_list(cx))
            .children(self.explorer_menu(cx))
    }

    /// As in Orca, what says that not all files are on disk, and what that means.
    fn sparse_notice(cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let about = Popover::new("sparse-about")
            .trigger(
                Button::new("sparse-about-button")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Info)
                    .tooltip(tr("About sparse checkout scope")),
            )
            .content(move |_, _, _| {
                div()
                    .w_72()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Sparse checkout")),
                    )
                    .child(
                        div()
                            .text_color(muted)
                            .child(tr("Search covers files present on disk.")),
                    )
            });
        div()
            .debug_selector(|| "sparse-notice".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(muted)
            .child(tr("Sparse checkout"))
            .child(about)
    }

    /// The name of the directory whose files are listed, and what is done with the list of them.
    fn explorer_heading(&self, cx: &Context<Self>) -> Div {
        let name = self.explorer.root.file_name().unwrap_or_default();
        div()
            .flex()
            .flex_none()
            .items_center()
            .h_8()
            .px_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(name.to_string_lossy().into_owned()),
            )
            .gap_2()
            .child(Self::filter_button(cx))
            .child(Self::collapse_button(cx))
            .child(
                div()
                    .id("refresh-files")
                    .cursor_pointer()
                    .text_color(cx.theme().muted_foreground)
                    .child(Icon::new(IconName::RefreshCw).size_3p5())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.read_tree(window, cx).detach();
                    })),
            )
            .child(Self::more_button(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, rows};

    #[test]
    fn only_unfolded_directories_show_what_is_in_them() {
        let paths = ["b", "a/c/d", "a/e"].map(str::to_owned);
        let shown = |open: &[&str]| {
            let open: BTreeSet<String> = open.iter().map(|&o| o.to_owned()).collect();
            rows(&paths, &open)
                .into_iter()
                .map(|r| r.path)
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&[]), ["a", "b"]);
        assert_eq!(shown(&["a"]), ["a", "a/c", "a/e", "b"]);
        assert_eq!(shown(&["a", "a/c"]), ["a", "a/c", "a/c/d", "a/e", "b"]);
        let empty = ["a/e/".to_owned()];
        let found = rows(&empty, &["a".to_owned()].into());
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|row| row.directory));
    }
}
