//! The files of a workspace as a tree, with what git says of them.

mod delete;
mod follow;
mod history;
pub(super) mod operations;
mod selection;
mod transfer;
mod undo;
mod view;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Scope, changed_files, empty_directories, files_apart, follow_links};

use super::Workbench;
use crate::terminal_view::DraggedFile;

/// How many rows are drawn; more are not looked through by eye.
const ROWS: usize = 2000;

/// The tree that is shown.
#[derive(Default)]
pub(super) struct Explorer {
    root: PathBuf,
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
    /// The field that narrows the files by name, while it is shown.
    filter: Option<view::Filter>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) depth: usize,
    pub(super) name: String,
    pub(super) path: String,
    pub(super) directory: bool,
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
    add(&top, "", 0, open, &mut rows);
    rows
}

fn add(level: &Level, above: &str, depth: usize, open: &BTreeSet<String>, rows: &mut Vec<Row>) {
    let path = |name: &str| format!("{above}{name}");
    for (name, inner) in &level.directories {
        if rows.len() >= ROWS {
            return;
        }
        let path = path(name);
        rows.push(Row {
            depth,
            name: (*name).to_owned(),
            path: path.clone(),
            directory: true,
        });
        if open.contains(&path) {
            add(inner, &format!("{path}/"), depth + 1, open, rows);
        }
    }
    let files = level.files.iter().take(ROWS.saturating_sub(rows.len()));
    rows.extend(files.map(|name| Row {
        depth,
        name: (*name).to_owned(),
        path: path(name),
        directory: false,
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
            _ => rows(&seen, &self.open),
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
        let root = self
            .workspace()
            .path
            .clone()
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
        self.read_tree(window, cx).detach();
        true
    }

    fn read_tree(&self, window: &Window, cx: &Context<Self>) -> Task<()> {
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
                (paths, status, ignored, faded)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (paths, status, ignored, faded) = reading.await;
            let _ = this.update(cx, |this, cx| {
                let explorer = &this.explorer;
                if explorer.root == root
                    && (explorer.paths != paths
                        || explorer.status != status
                        || explorer.ignored != ignored)
                {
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
            if !self.explorer.open.remove(&row.path) {
                self.explorer.open.insert(row.path);
            }
            cx.notify();
        } else {
            let path = self.explorer.root.join(row.path);
            if path.is_file() {
                self.view_file(&path, window, cx);
            }
        }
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

    fn explorer_row(&self, index: usize, row: Row, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let open = self.explorer.open.contains(&row.path);
        let chosen = self.explorer.chosen.paths.contains(&row.path);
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
        let dragged = DraggedFile(self.explorer.root.join(&row.path));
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
                    .child(row.name),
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
            .on_click(cx.listener({
                let path = path.clone();
                move |this, event: &ClickEvent, window, cx| {
                    let modifiers = event.modifiers();
                    let mode = selection::Mode::of(modifiers.control, modifiers.shift);
                    if mode == selection::Mode::Replace {
                        this.select(path.clone(), cx);
                        this.press_row(index, event.click_count(), window, cx);
                    } else {
                        this.choose_more(path.clone(), mode, cx);
                    }
                    // The keys act on what was pressed.
                    this.focus_explorer(window, cx);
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
        let rows = rows.map(|(index, row)| self.explorer_row(index, row, cx));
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
