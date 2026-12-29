//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/right-sidebar/file-explorer/panel/file-explorer-row-context-menu.tsx`,
//! `src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileDeletion.ts` and
//! `src/renderer/src/components/right-sidebar/file-explorer/mutations/file-explorer-delete-classification.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

//! What is done with the files of a workspace on a host: new ones, another name, a copy, and deleting.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::{Error, Git, operations};

use super::Workbench;
use super::edit::Key;
use super::viewer::HostView;
use crate::i18n::{tr, trf};
use crate::remotes::{Over, quoted};
use crate::workbench::Overlay;
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::explorer::operations::{
    CopyPath, CopyRelativePath, DeleteChosen, Down, Fold, Open, RenameChosen, Unfold, Up,
};
use crate::workbench::explorer::{self, Row};

/// How many files of a directory that is deleted are counted.
const COUNTED: usize = 10_000;

/// Refuse what a link leads out of the workspace `$1`: `$2` is looked at from the nearest directory above it that is
/// there.
const INSIDE: &str = r#"cd -P -- "$1" || exit 1
root=$(pwd -P)
d=$(dirname -- "$2"); while [ ! -e "$d" ]; do d=$(dirname -- "$d"); done
d=$(cd -P -- "$d" && pwd -P) || exit 1
case "$d/" in "$root"/*) ;; *) echo 'a link leads out of the workspace' >&2; exit 1;; esac
"#;

/// What the scripts print where the name is taken.
const TAKEN: &str = "=";

/// What the field for a name is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workbench) enum Kind {
    File,
    Folder,
    Rename,
}

pub(in crate::workbench) struct Naming {
    kind: Kind,
    /// The directory of a new one, or what is renamed; relative to the workspace.
    at: String,
    input: Entity<InputState>,
    _events: Subscription,
}

/// Where the field stands in the tree.
#[derive(Clone)]
pub(super) struct Field {
    pub(super) index: usize,
    /// It stands in place of the row that is renamed, not between two.
    pub(super) replaces: bool,
    depth: usize,
    input: Entity<InputState>,
}

impl Naming {
    pub(super) fn field(&self, rows: &[(Row, Option<char>)]) -> Field {
        let found = rows.iter().position(|(row, _)| row.path == self.at);
        let renames = self.kind == Kind::Rename;
        let (index, depth) = match found {
            Some(at) if renames => (at, rows[at].0.depth),
            Some(at) => (at + 1, rows[at].0.depth + 1),
            None => (0, 0),
        };
        Field {
            index,
            replaces: renames && found.is_some(),
            depth,
            input: self.input.clone(),
        }
    }
}

impl Field {
    /// The field as a row of the tree.
    pub(super) fn row(&self, this: &WeakEntity<Workbench>) -> AnyElement {
        let this = this.clone();
        let depth = f32::from(u16::try_from(self.depth).unwrap_or(u16::MAX));
        div()
            .id("host-name")
            .debug_selector(|| "host-name".to_owned())
            .pl(px(12.0_f32.mul_add(depth, 8.)))
            .pr_2()
            .capture_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    let _ = this.update(cx, |this, cx| this.drop_host_name(window, cx));
                }
            })
            .child(Input::new(&self.input))
            .into_any_element()
    }
}

fn directory_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(above, _)| above)
}

fn in_directory(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}

/// The directories that git knows nothing in, each with `/` at its end.
pub(super) fn empty_directories(
    git: &Over,
    path: &Path,
    files: &[String],
) -> Result<Vec<String>, Error> {
    let arguments = [
        "ls-files",
        "-z",
        "--others",
        "--exclude-standard",
        "--directory",
    ];
    let found = git.run_lossy(path, &arguments)?;
    let directories = found.split('\0').filter(|name| name.ends_with('/'));
    Ok(directories
        .filter(|directory| !files.iter().any(|file| file.starts_with(directory)))
        .map(str::to_owned)
        .collect())
}

/// Run `script` on the host after [`INSIDE`] has passed each of `paths`, which are its arguments from `$2` on.
fn on_host(host: &Over, root: &str, script: &str, paths: &[&str]) -> Result<String, String> {
    let mut all = String::from(INSIDE);
    if paths.len() > 1 {
        all.push_str(&INSIDE.replace("\"$2\"", "\"$3\""));
    }
    all.push_str(script);
    let mut command = format!("sh -c {} sh {}", quoted(&all), quoted(root));
    for path in paths {
        command.push(' ');
        command.push_str(&quoted(path));
    }
    let said = host.reach.run(&host.ssh, &command)?;
    Ok(String::from_utf8_lossy(&said).into_owned())
}

fn create(host: &Over, root: &str, path: &str, folder: bool) -> Result<(), String> {
    let make = if folder {
        r#"mkdir -- "$2""#
    } else {
        r#"set -C; : > "$2""#
    };
    let script = format!(
        r#"[ ! -e "$2" ] && [ ! -L "$2" ] || {{ echo =; exit 0; }}
mkdir -p -- "$(dirname -- "$2")" && {make}"#
    );
    not_taken(&on_host(host, root, &script, &[path])?, path)
}

fn rename(host: &Over, root: &str, from: &str, to: &str) -> Result<(), String> {
    let script = r#"[ ! -e "$3" ] && [ ! -L "$3" ] || { echo =; exit 0; }
mv -n -- "$2" "$3""#;
    not_taken(&on_host(host, root, script, &[from, to])?, to)
}

/// Copy the file `from` beside itself, as `name copy.ext`, and then `name copy 2.ext`.
fn duplicate(host: &Over, root: &str, from: &str) -> Result<(), String> {
    let path = Path::new(from);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    for copy in 1..100 {
        let to = path.with_file_name(operations::copy_name(&name, copy));
        let Some(to) = to.to_str() else {
            break;
        };
        let script = r#"[ ! -e "$3" ] && [ ! -L "$3" ] || { echo =; exit 0; }
cp -P -p -- "$2" "$3""#;
        if on_host(host, root, script, &[from, to])?.trim() != TAKEN {
            return Ok(());
        }
    }
    Err(trf("{} already exists", &[&name]))
}

fn delete(host: &Over, root: &str, path: &str) -> Result<(), String> {
    on_host(host, root, r#"rm -rf -- "$2""#, &[path]).map(drop)
}

/// The files that are in the directory `path`, also those that git ignores.
fn inside(host: &Over, root: &str, path: &str) -> Vec<String> {
    let script = r#"cd -- "$2" && find . -mindepth 1 ! -type d -print0"#;
    let found = on_host(host, root, script, &[path]).unwrap_or_default();
    let names = found.split('\0').filter(|name| !name.is_empty());
    names
        .take(COUNTED)
        .map(|name| name.trim_start_matches("./").to_owned())
        .collect()
}

fn not_taken(said: &str, path: &str) -> Result<(), String> {
    if said.trim() == TAKEN {
        let name = path.rsplit('/').next().unwrap_or(path);
        return Err(trf("{} already exists", &[name]));
    }
    Ok(())
}

/// The menu of a row of the files.
pub(super) fn menu(
    menu: PopupMenu,
    this: &WeakEntity<Workbench>,
    path: &str,
    directory: bool,
) -> PopupMenu {
    let item =
        |label: &'static str,
         icon: IconName,
         run: fn(&mut Workbench, &str, &mut Window, &mut Context<Workbench>)| {
            let (this, path) = (this.clone(), path.to_owned());
            PopupMenuItem::new(tr(label))
                .icon(icon)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| run(this, &path, window, cx));
                })
        };
    let above = if directory { path } else { directory_of(path) }.to_owned();
    let new = |label, icon, kind| {
        let (this, above) = (this.clone(), above.clone());
        PopupMenuItem::new(tr(label))
            .icon(icon)
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.name_on_host(kind, above.clone(), window, cx);
                });
            })
    };
    let mut menu = menu
        .item(new("New File", IconName::FilePlus, Kind::File))
        .item(new("New Folder", IconName::FolderPlus, Kind::Folder))
        .separator()
        .item(item("Copy Path", IconName::Copy, |this, path, _, cx| {
            this.copy_host_path(path, false, cx);
        }))
        .item(item(
            "Copy Relative Path",
            IconName::Copy,
            |this, path, _, cx| {
                this.copy_host_path(path, true, cx);
            },
        ));
    if !directory {
        menu = menu
            .item(item(
                "Duplicate",
                IconName::Files,
                |this, path, window, cx| {
                    this.duplicate_on_host(path, window, cx);
                },
            ))
            .item(item(
                "Download",
                IconName::Download,
                |this, path, window, cx| {
                    this.download_host_file(path, window, cx);
                },
            ));
    }
    menu.separator()
        .item(item(
            "Rename",
            IconName::Pencil,
            |this, path, window, cx| {
                this.name_on_host(Kind::Rename, path.to_owned(), window, cx);
            },
        ))
        .item(item("Delete", IconName::Trash, |this, path, window, cx| {
            this.ask_delete_on_host(path, window, cx);
        }))
}

/// What a key of the explorer asks of the row of the tree of a host that it is on.
#[derive(Clone, Copy)]
enum Press {
    Up,
    Down,
    Fold,
    Unfold,
    Open,
    Rename,
    Delete,
    CopyPath { relative: bool },
}

/// The workspace of the view, and how its host is reached.
struct Shown {
    host: Over,
    name: String,
    path: PathBuf,
    root: String,
}

impl Workbench {
    fn workspace_on_host(&self) -> Option<Shown> {
        let view = self.hosts.view.as_ref()?;
        let (name, path) = (view.remote.host.clone(), view.path.clone());
        let root = path.to_str()?.to_owned();
        let host = self.git_of(&name)?;
        Some(Shown {
            host,
            name,
            path,
            root,
        })
    }

    /// What holds the tree of a host, so that the keys of the explorer work in it, as in Orca.
    pub(super) fn host_keys(view: &HostView, cx: &Context<Self>) -> Div {
        let area = div().size_full().track_focus(&view.keys);
        // The list of changes has no file to rename or delete, and while a name is typed the keys are the field's.
        if !view.lists_files() || view.naming.is_some() {
            return area;
        }
        let take = |press: Press| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.press_on_host(press, window, cx);
            }
        };
        let (up, down, fold, unfold) = (
            take(Press::Up),
            take(Press::Down),
            take(Press::Fold),
            take(Press::Unfold),
        );
        let (open, rename, delete) = (take(Press::Open), take(Press::Rename), take(Press::Delete));
        let (full, relative) = (
            take(Press::CopyPath { relative: false }),
            take(Press::CopyPath { relative: true }),
        );
        area.key_context(explorer::operations::CONTEXT)
            .on_action(cx.listener(move |this, _: &Up, window, cx| up(this, window, cx)))
            .on_action(cx.listener(move |this, _: &Down, window, cx| down(this, window, cx)))
            .on_action(cx.listener(move |this, _: &Fold, window, cx| fold(this, window, cx)))
            .on_action(cx.listener(move |this, _: &Unfold, window, cx| unfold(this, window, cx)))
            .on_action(cx.listener(move |this, _: &Open, window, cx| open(this, window, cx)))
            .on_action(cx.listener(move |this, _: &RenameChosen, window, cx| {
                rename(this, window, cx);
            }))
            .on_action(cx.listener(move |this, _: &DeleteChosen, window, cx| {
                delete(this, window, cx);
            }))
            .on_action(cx.listener(move |this, _: &CopyPath, window, cx| full(this, window, cx)))
            .on_action(cx.listener(move |this, _: &CopyRelativePath, window, cx| {
                relative(this, window, cx);
            }))
    }

    fn press_on_host(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        let listed = explorer::rows(&view.files, &view.open);
        let at = view
            .cursor
            .as_ref()
            .and_then(|path| listed.iter().position(|row| &row.path == path));
        let Some(at) = at else {
            // Without a row yet, the arrows start at the top.
            if matches!(press, Press::Up | Press::Down)
                && let Some(first) = listed.first()
            {
                view.cursor = Some(first.path.clone());
                cx.notify();
            }
            return;
        };
        let row = listed[at].clone();
        let open = view.open.contains(&row.path);
        let mut go = |to: usize| {
            view.cursor = Some(listed[to].path.clone());
            view.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
            cx.notify();
        };
        match press {
            Press::Up => go(at.saturating_sub(1)),
            Press::Down => go((at + 1).min(listed.len() - 1)),
            Press::Fold if row.directory && open => self.press_host_row(row.path, true, window, cx),
            // From inside a folder to the folder.
            Press::Fold => {
                if let Some(above) = listed[..at].iter().rposition(|r| r.depth < row.depth) {
                    go(above);
                }
            }
            Press::Unfold if row.directory && !open => {
                self.press_host_row(row.path, true, window, cx);
            }
            Press::Unfold if row.directory => go((at + 1).min(listed.len() - 1)),
            Press::Unfold => {}
            Press::Open => self.press_host_row(row.path, row.directory, window, cx),
            Press::Rename => self.name_on_host(Kind::Rename, row.path, window, cx),
            Press::Delete => self.ask_delete_on_host(&row.path, window, cx),
            Press::CopyPath { relative } => self.copy_host_path(&row.path, relative, cx),
        }
    }

    fn copy_host_path(&self, path: &str, relative: bool, cx: &Context<Self>) {
        let Some(view) = &self.hosts.view else {
            return;
        };
        let text = if relative {
            path.to_owned()
        } else {
            view.path.join(path).display().to_string()
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Show the field for a new file or directory in the directory `at`, or for the new name of `at`.
    fn name_on_host(
        &mut self,
        kind: Kind,
        at: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = match kind {
            Kind::Rename => at.rsplit('/').next().unwrap_or_default().to_owned(),
            Kind::File | Kind::Folder => String::new(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name.clone()));
        // As in Orca, a press elsewhere keeps what was typed.
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.take_host_name(window, cx);
            }
        });
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        if kind != Kind::Rename && !at.is_empty() {
            view.open.insert(at.clone());
        }
        view.said = None;
        view.naming = Some(Naming {
            kind,
            at,
            input: input.clone(),
            _events: events,
        });
        // After the menu has given the keys back to what had them.
        window.defer(cx, move |window, cx| {
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                let stem = name.rfind('.').filter(|&at| at > 0).unwrap_or(name.len());
                input.set_selected_range(0..stem, cx);
            });
        });
        cx.notify();
    }

    fn focus_host_tree(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = &self.hosts.view {
            view.keys.focus(window, cx);
        }
    }

    fn drop_host_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = &mut self.hosts.view {
            view.naming = None;
        }
        self.focus_host_tree(window, cx);
        cx.notify();
    }

    /// Do what the field was shown for.
    fn take_host_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        let Some(Naming {
            kind, at, input, ..
        }) = view.naming.take()
        else {
            return;
        };
        cx.notify();
        let name = input.read(cx).value().trim().to_owned();
        if self.overlay == Some(Overlay::Host) && input.focus_handle(cx).is_focused(window) {
            self.focus_host_tree(window, cx);
        }
        if name.is_empty() {
            return;
        }
        let path = match kind {
            Kind::Rename => in_directory(directory_of(&at), &name),
            Kind::File | Kind::Folder => in_directory(&at, &name),
        };
        if kind == Kind::Rename && path == at {
            return;
        }
        if let Err(why) = operations::named(&path) {
            self.say_on_host(why.to_string(), cx);
            return;
        }
        let Some(shown) = self.workspace_on_host() else {
            return;
        };
        let (from, to) = (at.clone(), path.clone());
        self.change_on_host(
            shown,
            move |host, root| match kind {
                Kind::Rename => rename(host, root, &from, &to),
                Kind::File | Kind::Folder => create(host, root, &to, kind == Kind::Folder),
            },
            move |this, shown, window, cx| {
                if kind == Kind::Rename {
                    this.follow_on_host(shown, &at, &path);
                } else if kind == Kind::File
                    && let Some(view) = &mut this.hosts.view
                {
                    view.chosen = Some(path.clone());
                }
                this.read_host_list(window, cx);
            },
            window,
            cx,
        );
    }

    /// What was at `from` is at `to` now: what was typed in it, and what is chosen and unfolded, go along.
    fn follow_on_host(&mut self, shown: &Shown, from: &str, to: &str) {
        let (old, new) = (shown.path.join(from), shown.path.join(to));
        let moved: Vec<Key> = (self.hosts.drafts.keys())
            .filter(|(host, path)| *host == shown.name && path.starts_with(&old))
            .cloned()
            .collect();
        for key in moved {
            let Some(draft) = self.hosts.drafts.remove(&key) else {
                continue;
            };
            // Joining an empty rest would end the name with `/`.
            let path = match key.1.strip_prefix(&old) {
                Ok(rest) if !rest.as_os_str().is_empty() => new.join(rest),
                _ => new.clone(),
            };
            self.hosts.drafts.insert((key.0, path), draft);
        }
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        let follow = |path: &str| {
            let rest = path.strip_prefix(from)?;
            (rest.is_empty() || rest.starts_with('/')).then(|| format!("{to}{rest}"))
        };
        if let Some(chosen) = view.chosen.as_deref().and_then(follow) {
            view.chosen = Some(chosen);
        }
        view.open = std::mem::take(&mut view.open)
            .into_iter()
            .map(|path| follow(&path).unwrap_or(path))
            .collect();
    }

    fn duplicate_on_host(&mut self, path: &str, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = self.workspace_on_host() else {
            return;
        };
        let from = path.to_owned();
        self.change_on_host(
            shown,
            move |host, root| duplicate(host, root, &from),
            |this, _, window, cx| this.read_host_list(window, cx),
            window,
            cx,
        );
    }

    /// Ask before a file or a directory of the host is deleted for good, naming what goes with it.
    fn ask_delete_on_host(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self.hosts.view.as_ref().is_some_and(|view| {
            let under = format!("{path}/");
            view.files.iter().any(|file| file.starts_with(&under))
        });
        let Some(shown) = self.workspace_on_host() else {
            return;
        };
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let ticket = self.next_id();
        let path = path.to_owned();
        let choice = Choice::new("delete", "Delete", true, {
            let (path, name) = (path.clone(), name.clone());
            let (host, at) = (shown.name.clone(), shown.path.clone());
            move |this, window, cx| {
                // Only in the workspace it was asked of.
                let same = (this.hosts.view.as_ref())
                    .is_some_and(|view| view.remote.host == host && view.path == at);
                if same {
                    this.delete_on_host(path.clone(), name.clone(), window, cx);
                }
            }
        });
        let title = tr("Delete").to_owned();
        let mut confirmation =
            Confirmation::new(title, vec![Line::Text(name)], vec![choice], ticket, cx)
                .back_to(self.overlay_focus.clone());
        confirmation.waiting = true;
        self.ask_confirmation(confirmation, window, cx);
        let looking = cx.background_spawn({
            let path = path.clone();
            async move { (inside(&shown.host, &shown.root, &path), shown) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (found, shown) = looking.await;
            let _ = this.update(cx, |this, cx| {
                let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                let mut lines = vec![Line::Text(name)];
                let directory = directory || !found.is_empty();
                lines.push(Line::Text(
                    tr(if directory {
                        "This permanently deletes the directory and its contents on the remote host. This cannot be undone."
                    } else {
                        "This permanently deletes the file on the remote host. This cannot be undone."
                    })
                    .to_owned(),
                ));
                lines.extend(listed("Files in it that are deleted too: {}", &found));
                let gone = shown.path.join(&path);
                let unsaved = (this.hosts.drafts.iter()).filter(|((host, at), draft)| {
                    *host == shown.name && at.starts_with(&gone) && draft.unsaved(cx)
                });
                lines.extend(unsaved.map(|((_, at), _)| {
                    let name = at.file_name().unwrap_or_default().to_string_lossy();
                    Line::Warning(trf("Unsaved changes of {} will be lost", &[&name]))
                }));
                if let Some(confirmation) =
                    this.confirmation.as_mut().filter(|c| c.ticket == ticket)
                {
                    confirmation.lines = lines;
                    confirmation.waiting = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn delete_on_host(
        &mut self,
        path: String,
        name: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.workspace_on_host() else {
            return;
        };
        let gone = path.clone();
        self.change_on_host(
            shown,
            move |host, root| {
                delete(host, root, &gone)
                    .map_err(|why| format!("{} {why}", trf("Failed to delete '{}'.", &[&name])))
            },
            move |this, shown, window, cx| {
                let gone = shown.path.join(&path);
                this.hosts
                    .drafts
                    .retain(|(host, at), _| *host != shown.name || !at.starts_with(&gone));
                if let Some(view) = &mut this.hosts.view {
                    let under = format!("{path}/");
                    let went = |chosen: &String| *chosen == path || chosen.starts_with(&under);
                    if view.chosen.as_ref().is_some_and(went) {
                        view.chosen = None;
                    }
                }
                this.read_host_list(window, cx);
            },
            window,
            cx,
        );
    }

    fn say_on_host(&mut self, said: String, cx: &mut Context<Self>) {
        if let Some(view) = &mut self.hosts.view {
            view.said = Some(said.into());
            cx.notify();
        }
    }

    /// Have the host do `change`, and say what went wrong or else do `then`.
    fn change_on_host(
        &mut self,
        shown: Shown,
        change: impl FnOnce(&Over, &str) -> Result<(), String> + Send + 'static,
        then: impl FnOnce(&mut Self, &Shown, &mut Window, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // One at a time: what is renamed must not be written by a save that is on its way.
        if self.hosts.view.as_ref().is_none_or(|view| view.working) {
            return;
        }
        if let Some(view) = &mut self.hosts.view {
            view.working = true;
            view.said = None;
        }
        cx.notify();
        let changing = cx.background_spawn(async move {
            let done = change(&shown.host, &shown.root);
            (done, shown)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (done, shown) = changing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Another workspace may be shown by now.
                let same = (this.hosts.view.as_ref())
                    .is_some_and(|v| v.remote.host == shown.name && v.path == shown.path);
                if !same {
                    if let Err(why) = done {
                        this.tell(why, cx);
                    }
                    return;
                }
                if let Some(view) = &mut this.hosts.view {
                    view.working = false;
                }
                match done {
                    Ok(()) => then(this, &shown, window, cx),
                    Err(why) => this.say_on_host(why, cx),
                }
            });
        })
        .detach();
    }
}
