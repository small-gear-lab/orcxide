//! The files of a workspace as a tree, with what git says of them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use gpui_kit::*;
use orcxide_core::{Scope, changed_files, files};

use super::{Overlay, Workbench};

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    depth: usize,
    name: String,
    path: String,
    directory: bool,
}

#[derive(Default)]
struct Level<'a> {
    directories: BTreeMap<&'a str, Self>,
    files: BTreeSet<&'a str>,
}

/// What is visible: in each directory its directories first, then its files.
fn rows(paths: &[String], open: &BTreeSet<String>) -> Vec<Row> {
    let mut top = Level::default();
    for path in paths {
        let mut level = &mut top;
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                level = level.directories.entry(part).or_default();
            } else {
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
        rows(&self.paths, &self.open)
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
    pub(super) fn toggle_explorer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Explorer);
        self.cleanup = None;
        if self.overlay == Some(Overlay::Explorer) {
            let root = self
                .workspace()
                .path
                .clone()
                .or_else(|| self.active_view()?.read(cx).working_directory());
            let Some(root) = root else {
                self.overlay = None;
                return;
            };
            if self.explorer.root != root {
                self.explorer = Explorer {
                    root,
                    ..Explorer::default()
                };
            }
            self.read_tree(window, cx);
        }
        self.focus_active(window, cx);
    }

    fn read_tree(&self, window: &Window, cx: &Context<Self>) {
        let root = self.explorer.root.clone();
        let reading = cx.background_spawn({
            let root = root.clone();
            async move {
                // Outside of git there is no status to tell.
                let changed = changed_files(&root, Scope::Uncommitted).unwrap_or_default();
                let mut paths = files(&root);
                // What was removed is still listed, to be seen as removed.
                paths.extend(
                    changed
                        .iter()
                        .filter(|f| f.status == 'D')
                        .map(|f| f.path.clone()),
                );
                let status = changed.into_iter().map(|f| (f.path, f.status)).collect();
                (paths, status)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (paths, status) = reading.await;
            let _ = this.update(cx, |this, cx| {
                if this.explorer.root == root {
                    this.explorer.paths = paths;
                    this.explorer.status = status;
                    cx.notify();
                }
            });
        })
        .detach();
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
                self.open_file(&path, None, window, cx);
            }
        }
    }

    pub(super) fn explorer_view(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rows = self
            .explorer
            .rows()
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let fold = match (row.directory, self.explorer.open.contains(&row.path)) {
                    (true, true) => "▾",
                    (true, false) => "▸",
                    (false, _) => " ",
                };
                let mark = self.explorer.mark(&row);
                let outside = (!self.external_editor.is_empty()).then(|| {
                    let path = self.explorer.root.join(&row.path);
                    div()
                        .id(("outside", index))
                        .opacity(0.5)
                        .child("↗")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_externally(Some(path.clone()), cx);
                        }))
                });
                div()
                    .id(("entry", index))
                    .flex()
                    .gap_2()
                    .whitespace_nowrap()
                    .pl(px(16.) * row.depth)
                    .child(div().w(px(12.)).child(fold))
                    .child(row.name)
                    .children(mark.map(|m| div().text_color(rgb(0x00d8_b26a)).child(m.to_string())))
                    .children(outside)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_row(index, window, cx);
                    }))
            });
        div()
            .id("explorer")
            .track_focus(&self.overlay_focus)
            .size_full()
            .p_2()
            .text_sm()
            .overflow_scroll()
            .children(rows)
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
    }
}
