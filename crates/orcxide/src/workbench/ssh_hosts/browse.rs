// Browsing the directories of a host when a project is added follows Orca (https://github.com/stablyai/orca),
// commit 482c3f76:
//   src/main/ssh/filesystem/ssh-remote-directory-browse.ts
//   src/renderer/src/components/sidebar/RemoteFileBrowser.tsx
// and the field that filters or takes a path (commit 219953a35e):
//   src/renderer/src/components/sidebar/host-path-browser/remote-file-browser-entry-actions.ts
//   src/renderer/src/components/sidebar/host-path-browser/use-remote-file-browser-filter-key-commands.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Picking a directory of a host.

use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

use super::{HostForm, Workbench, dim};
use crate::i18n::tr;
use crate::remotes::{clean, quoted};
use crate::workbench::dialog::button;

/// Fails when the directory cannot be listed, and marks directories with `/`.
const LIST: &str = "entries=$(command ls -1A) && printf '%s\\n' \"$entries\" | while IFS= read -r f; do if [ -d \"$f\" ]; then printf '%s/\\n' \"$f\"; else printf '%s\\n' \"$f\"; fi; done";

/// The most entries that are shown.
const ENTRIES: usize = 2000;

/// A directory of a host: where it is, and what is in it, directories first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Directory {
    pub(super) path: String,
    /// The name, and whether it is a directory.
    pub(super) entries: Vec<(String, bool)>,
}

pub(in crate::workbench) struct Browse {
    /// Tells the answer to this question from that to an earlier one.
    ticket: u64,
    /// Nothing while the host is asked.
    pub(super) found: Option<Result<Directory, String>>,
    /// Filters the entries, or takes a path to go to.
    pub(super) filter: Entity<InputState>,
    /// A file was chosen, which is not opened.
    file_chosen: bool,
    events: Subscription,
}

/// Whether what is typed names a path, and is not a filter of the entries.
fn is_path(typed: &str) -> bool {
    typed.contains('/') || matches!(typed, "~" | "." | "..")
}

/// The path that `typed` names while `current` is shown.
fn typed_path(typed: &str, current: &str) -> String {
    if typed.starts_with('/') || typed == "~" || typed.starts_with("~/") {
        typed.to_owned()
    } else {
        format!("{}/{typed}", current.trim_end_matches('/'))
    }
}

/// The entries whose name has `filter` in it, whatever the case.
fn filtered<'a>(entries: &'a [(String, bool)], filter: &str) -> Vec<&'a (String, bool)> {
    let wanted = filter.trim().to_lowercase();
    entries
        .iter()
        .filter(|(name, _)| is_path(filter) || name.to_lowercase().contains(&wanted))
        .collect()
}

/// What Enter does with the entries that are left.
#[derive(Debug, PartialEq, Eq)]
enum Enter<'a> {
    /// Into the only folder.
    Into(&'a str),
    /// Only files are left.
    File,
    Nothing,
}

fn entered<'a>(left: &[&'a (String, bool)]) -> Enter<'a> {
    let mut folders = left.iter().filter(|(_, folder)| *folder);
    match (folders.next(), folders.next()) {
        (Some((name, _)), None) => Enter::Into(name),
        (None, _) if !left.is_empty() => Enter::File,
        _ => Enter::Nothing,
    }
}

/// The command that lists `path` of a host; `~` and nothing are its home.
fn listing(path: &str) -> String {
    let path = match path {
        "" | "~" => "\"$HOME\"".to_owned(),
        _ => path.strip_prefix("~/").map_or_else(
            || quoted(path),
            |rest| format!("\"$HOME\"/{}", quoted(rest)),
        ),
    };
    let script = format!("cd {path} && pwd && {LIST}");
    format!("sh -c {}", quoted(&script))
}

fn read(said: &str) -> Option<Directory> {
    let mut lines = said.lines();
    let path = lines
        .next()
        .filter(|path| path.starts_with('/'))?
        .to_owned();
    let mut entries: Vec<(String, bool)> = lines
        .filter(|line| !line.is_empty())
        .map(|line| {
            let name = line.strip_suffix('/');
            (name.unwrap_or(line).to_owned(), name.is_some())
        })
        .collect();
    entries.sort_by_cached_key(|(name, directory)| (!directory, name.to_lowercase()));
    entries.truncate(ENTRIES);
    Some(Directory { path, entries })
}

impl Workbench {
    /// Ask the host of the project form what is in `path`.
    pub(super) fn browse_host(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let ssh = self.ssh();
        let Some(HostForm::Project { host, browse, .. }) = &mut self.hosts.form else {
            return;
        };
        // The field stays from one directory to the next, emptied.
        let (filter, events) = if let Some(before) = browse.take() {
            (before.filter, before.events)
        } else {
            let filter = cx.new(|cx| {
                InputState::new(window, cx).placeholder(tr("Type to filter or enter a path…"))
            });
            let events =
                cx.subscribe_in(&filter, window, |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.enter_in_browse(window, cx),
                    InputEvent::Change => this.typed_in_browse(cx),
                    _ => {}
                });
            (filter, events)
        };
        filter.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        *browse = Some(Browse {
            ticket,
            found: None,
            filter,
            file_chosen: false,
            events,
        });
        let host = host.clone();
        let reach = self.reach(&host);
        let command = listing(path);
        cx.notify();
        let asked = cx.background_spawn(async move {
            let ssh = ssh.ok_or_else(|| tr("ssh is not installed").to_owned())?;
            let said = reach.run(&ssh, &command)?;
            read(&String::from_utf8_lossy(&said))
                .ok_or_else(|| tr("Empty response from remote").to_owned())
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asked.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(HostForm::Project {
                    browse: Some(browse),
                    ..
                }) = &mut this.hosts.form
                    && browse.ticket == ticket
                {
                    browse.found = Some(found);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    const fn browsing(&mut self) -> Option<&mut Browse> {
        match &mut self.hosts.form {
            Some(HostForm::Project { browse, .. }) => browse.as_mut(),
            _ => None,
        }
    }

    fn typed_in_browse(&mut self, cx: &mut Context<Self>) {
        if let Some(browse) = self.browsing() {
            browse.file_chosen = false;
            cx.notify();
        }
    }

    /// Go to the typed path, or into the only folder that the filter leaves.
    fn enter_in_browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(browse) = self.browsing() else {
            return;
        };
        let Some(Ok(directory)) = browse.found.clone() else {
            return;
        };
        let typed = browse.filter.read(cx).value().to_string();
        if is_path(&typed) {
            return self.browse_host(&typed_path(&typed, &directory.path), window, cx);
        }
        match entered(&filtered(&directory.entries, &typed)) {
            Enter::Into(name) => {
                let to = typed_path(name, &directory.path);
                self.browse_host(&to, window, cx);
            }
            Enter::File => {
                if let Some(browse) = self.browsing() {
                    browse.file_chosen = true;
                    cx.notify();
                }
            }
            Enter::Nothing => {}
        }
    }

    /// Take the directory that is shown as the path of the project.
    fn select_directory(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(HostForm::Project {
            path: input,
            browse,
            ..
        }) = &mut self.hosts.form
        else {
            return;
        };
        *browse = None;
        input.update(cx, |input, cx| input.set_value(path, window, cx));
        self.focus_host_form(window, cx);
        cx.notify();
    }

    /// The browser of directories under the path of the project form.
    pub(super) fn browse_view(browse: &Browse, cx: &Context<Self>) -> Div {
        // Backspace in the empty field goes up.
        let above = match &browse.found {
            Some(Ok(directory)) => Path::new(&directory.path)
                .parent()
                .map(|parent| parent.to_string_lossy().into_owned()),
            _ => None,
        };
        let input = browse.filter.clone();
        let field = div()
            .debug_selector(|| "browse-filter".to_owned())
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "backspace"
                    && input.read(cx).value().is_empty()
                    && let Some(above) = &above
                {
                    cx.stop_propagation();
                    this.browse_host(above, window, cx);
                }
            }))
            .child(Input::new(&browse.filter).aria_label(tr("Filter or path")));
        let view = div().flex().flex_col().gap_1().min_h_0().child(field);
        let directory = match &browse.found {
            None => return view.child(dim(tr("Loading…"), cx)),
            Some(Err(why)) => {
                return view.child(div().text_color(cx.theme().danger).child(clean(why)));
            }
            Some(Ok(directory)) => directory,
        };
        let go = |id: &'static str, label: &'static str, to: String| {
            button(id, label, false, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.browse_host(&to, window, cx);
                }))
        };
        let parent = Path::new(&directory.path).parent();
        let parent = parent.map(|parent| parent.to_string_lossy().into_owned());
        let selected = directory.path.clone();
        let select = button("select-folder", tr("Select folder"), true, cx)
            .debug_selector(|| "select-folder".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_directory(selected.clone(), window, cx);
            }));
        let bar = div()
            .flex()
            .gap_2()
            .child(go("home-folder", tr("Home folder"), String::new()))
            .children(parent.map(|parent| go("parent-folder", tr("Parent folder"), parent)))
            .child(div().flex_1())
            .child(select);
        let muted = cx.theme().muted_foreground;
        let typed = browse.filter.read(cx).value().to_string();
        let rows = filtered(&directory.entries, &typed)
            .into_iter()
            .enumerate()
            .map(|(at, (name, inside))| {
                let row = div()
                    .id(("entry", at))
                    .debug_selector(move || format!("entry-{at}"))
                    .px_2()
                    .flex_none()
                    .truncate();
                if !inside {
                    return row.text_color(muted).child(clean(name)).into_any_element();
                }
                let to = format!("{}/{name}", directory.path.trim_end_matches('/'));
                row.cursor_pointer()
                    .hover(|row| row.bg(cx.theme().accent))
                    .child(format!("{}/", clean(name)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.browse_host(&to, window, cx);
                    }))
                    .into_any_element()
            });
        let empty = directory.entries.is_empty();
        view.child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(clean(&directory.path)),
        )
        .child(bar)
        .children(empty.then(|| dim(tr("Empty directory"), cx)))
        .children(
            browse
                .file_chosen
                .then(|| dim(tr("Files can't be opened as a project"), cx)),
        )
        .child(
            div()
                .id("entries")
                .flex()
                .flex_col()
                .max_h_64()
                .overflow_y_scroll()
                .children(rows),
        )
    }

    /// What the browser shows, for tests.
    #[cfg(test)]
    pub(super) fn browsed(&self) -> Option<Directory> {
        match &self.hosts.form {
            Some(HostForm::Project {
                browse:
                    Some(Browse {
                        found: Some(Ok(directory)),
                        ..
                    }),
                ..
            }) => Some(directory.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{listing, read};

    #[test]
    fn a_path_is_listed_as_one_word_and_directories_come_first() {
        for (path, part) in [
            ("", "cd \"$HOME\" &&"),
            ("~/a b", "cd \"$HOME\"/'\\''a b'\\'' &&"),
        ] {
            assert!(listing(path).contains(part), "{}", listing(path));
        }
        let found = read("/home/x\nb.txt\nZ/\n.git/\n").expect("read");
        assert_eq!(found.path, "/home/x");
        let names: Vec<&str> = found.entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, [".git", "Z", "b.txt"]);
        assert_eq!(read("banner\n"), None);
    }
}

#[cfg(test)]
mod filter_tests {
    use super::{Enter, entered, filtered, is_path, typed_path};

    #[test]
    fn what_is_typed_filters_the_entries_or_names_a_path() {
        let entries = vec![
            ("Projects".to_owned(), true),
            ("pictures".to_owned(), true),
            ("profile".to_owned(), false),
        ];
        let left = filtered(&entries, "PRO");
        assert_eq!(left.len(), 2);
        assert_eq!(entered(&left), Enter::Into("Projects"));
        assert_eq!(entered(&filtered(&entries, "file")), Enter::File);
        assert_eq!(entered(&filtered(&entries, "p")), Enter::Nothing);
        assert!(!is_path("pro") && is_path("a/b") && is_path(".."));
        assert_eq!(typed_path("../x", "/home/a"), "/home/a/../x");
        assert_eq!(typed_path("~/x", "/home/a"), "~/x");
        assert_eq!(typed_path("/srv", "/"), "/srv");
    }
}
