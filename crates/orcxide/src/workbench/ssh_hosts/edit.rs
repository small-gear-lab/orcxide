//! A file of a host in an editor, and writing it back there.

use std::path::{Path, PathBuf};

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::EditorState;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::Git as _;
use orcxide_core::text_encoding::{self, ENCODINGS, Form};

use super::Workbench;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::remotes::{clean, quoted};
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::file_view::{append_line_end, cannot_hold};

/// Writes its input to a new file beside `$1` and puts that in its place. `$2` is the size of the input: a connection
/// that drops ends the input early, and then nothing is changed.
const WRITE: &str = r#"[ ! -L "$1" ] && tmp=$(mktemp "$1.XXXXXX") || exit 1; { [ ! -f "$1" ] || cp -p -- "$1" "$tmp"; } && cat > "$tmp" && [ "$(wc -c < "$tmp")" -eq "$2" ] && mv -f -- "$tmp" "$1" || { rm -f -- "$tmp"; exit 1; }"#;

/// The most lines of what would be lost that are shown.
const SHOWN: usize = 10;

/// A host, and a file on it.
pub(in crate::workbench) type Key = (String, PathBuf);

/// A file of a host as it is edited. It is kept while the window is, so that what was typed is not lost by looking
/// elsewhere.
pub(in crate::workbench) struct Draft {
    pub(super) editor: Entity<EditorState>,
    /// The text of the host as it was read, with `\n` at the end of the lines.
    loaded: String,
    /// What the file of the host holds, and how: the lines that are not changed are written back byte for byte.
    form: Form,
    /// The encoding that was picked for it, when one was.
    chosen: Option<&'static str>,
    saving: bool,
    pub(super) said: Option<SharedString>,
}

impl Draft {
    pub(super) const fn encoding(&self) -> &'static str {
        self.form.encoding
    }

    pub(super) fn unsaved(&self, cx: &App) -> bool {
        self.editor.read(cx).value().as_ref() != self.loaded
    }
}

/// What the host is expected to have when a file is written over it.
pub(super) enum Expected {
    /// What was read of it.
    Loaded,
    /// What was told to be there when it was agreed to overwrite it; nothing for no file.
    There(Option<Vec<u8>>),
}

/// What a save came to.
enum Outcome {
    Written(Vec<u8>),
    /// The host has something else than what was read; nothing when it is not there to be read.
    Differs(Option<Vec<u8>>),
}

/// The lines of `there` that are not among those of `mine`.
fn lost(there: &str, mine: &str) -> Vec<String> {
    let mut left = std::collections::HashMap::<&str, usize>::new();
    for line in mine.lines() {
        *left.entry(line).or_default() += 1;
    }
    let gone = there.lines().filter(|line| match left.get_mut(line) {
        Some(count) if *count > 0 => {
            *count -= 1;
            false
        }
        _ => true,
    });
    gone.map(str::to_owned).collect()
}

impl Workbench {
    /// Show what was read of `key` in its editor: the one with what was typed, when there is one. Nothing is shown
    /// of what is not a text, and `false` is said.
    pub(super) fn keep_draft_of_host(
        &mut self,
        key: &Key,
        bytes: &[u8],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let reading = self.editing.config.reading();
        let held = self.hosts.drafts.get(key);
        let chosen = held.and_then(|draft| draft.chosen);
        let read = chosen.map_or_else(
            || text_encoding::decode(bytes, reading),
            |encoding| text_encoding::decode_as(bytes, encoding),
        );
        let unsaved = held.is_some_and(|draft| draft.unsaved(cx));
        let Some((text, form)) = read else {
            // What was typed stays in reach.
            return unsaved;
        };
        if let Some(draft) = self.hosts.drafts.get_mut(key) {
            if unsaved {
                if *draft.form.bytes != *bytes {
                    draft.said = Some(tr("Changed on the host since it was read").into());
                }
                return true;
            }
            if draft.loaded == text {
                draft.form = form;
                return true;
            }
        }
        let editor = self.new_editor(&key.1, &text, window, cx);
        let draft = Draft {
            editor,
            loaded: text,
            form,
            chosen,
            saving: false,
            said: None,
        };
        self.hosts.drafts.insert(key.clone(), draft);
        true
    }

    /// Read what was read of the host again in another encoding. What was typed is not thrown away for that.
    pub(super) fn reopen_host_file_in(
        &mut self,
        key: &Key,
        encoding: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.hosts.drafts.get_mut(key) else {
            return;
        };
        cx.notify();
        if draft.unsaved(cx) {
            draft.said = Some(tr("Save or reload the file before changing its encoding").into());
            return;
        }
        let Some((text, form)) = text_encoding::decode_as(&draft.form.bytes, encoding) else {
            draft.said = Some(trf("not a text in {}", &[text_encoding::label(encoding)]).into());
            return;
        };
        draft.editor.update(cx, |editor, cx| {
            editor.set_value(text.clone(), window, cx);
        });
        draft.loaded = text;
        draft.form = form;
        draft.chosen = Some(encoding);
        draft.said = None;
    }

    /// The menu of encodings of a file of a host.
    pub(super) fn host_encoding_button(
        key: &Key,
        now: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let workbench = cx.weak_entity();
        let key = key.clone();
        Button::new("host-encoding")
            .debug_selector(|| "host-encoding".to_owned())
            .label(text_encoding::label(now))
            .ghost()
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.0));
                ENCODINGS.iter().fold(menu, |menu, &(encoding, label)| {
                    let (workbench, key) = (workbench.clone(), key.clone());
                    let item = PopupMenuItem::new(label).checked(now == encoding);
                    menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.reopen_host_file_in(&key, encoding, window, cx);
                        });
                    }))
                })
            })
            .into_any_element()
    }

    /// Write what the editor of `key` holds. Unless `over` is what the host has, something else there is asked about.
    pub(super) fn save_on_host(
        &mut self,
        key: Key,
        over: Expected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let git = self.git_of(&key.0);
        let ssh = self.ssh();
        let reach = self.reach(&key.0);
        let config = self.editing.config.clone();
        let Some(draft) = self.hosts.drafts.get_mut(&key) else {
            return;
        };
        if draft.saving {
            return;
        }
        let (Some(git), Some(ssh)) = (git, ssh) else {
            draft.said = Some(tr("ssh is not installed").into());
            return;
        };
        let mut text = draft.editor.read(cx).value().to_string();
        if config.insert_final_newline
            && let Some(ended) = text_encoding::with_final_newline(&text)
        {
            append_line_end(&draft.editor, &ended, window, cx);
            text = ended;
        }
        let written = match text_encoding::encode(&text, &draft.form, config.end_of_line.end()) {
            Ok(written) => written,
            Err(lost) => {
                draft.said = Some(cannot_hold(lost, &draft.form).into());
                cx.notify();
                return;
            }
        };
        draft.saving = true;
        draft.said = Some(tr("Saving…").into());
        let expected = match over {
            Expected::Loaded => Some(draft.form.bytes.to_vec()),
            Expected::There(there) => there,
        };
        let path = key.1.clone();
        cx.notify();
        let writing = cx.background_spawn(async move {
            let now = git.content(&path).map_err(|error| error.to_string())?;
            if now != expected {
                return Ok(Outcome::Differs(now));
            }
            let path = path
                .to_str()
                .ok_or_else(|| tr("The path is not UTF-8").to_owned())?;
            let command = format!(
                "sh -c {} sh {} {}",
                quoted(WRITE),
                quoted(path),
                written.len()
            );
            reach.send(&ssh, &command, written.clone())?;
            Ok::<_, String>(Outcome::Written(written))
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = writing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saved_on_host(&key, text, done, window, cx);
            });
        })
        .detach();
    }

    fn saved_on_host(
        &mut self,
        key: &Key,
        text: String,
        done: Result<Outcome, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.hosts.drafts.get_mut(key) else {
            return;
        };
        draft.saving = false;
        cx.notify();
        match done {
            Ok(Outcome::Written(written)) => {
                draft.form.bytes = written.into();
                draft.loaded = text;
                draft.said = Some(tr("Saved").into());
            }
            Ok(Outcome::Differs(there)) => {
                draft.said = Some(tr("Changed on the host since it was read").into());
                self.ask_overwrite(key.clone(), &text, there, window, cx);
            }
            Err(why) => draft.said = Some(trf("Not saved: {}", &[&clean(&why)]).into()),
        }
    }

    fn ask_overwrite(
        &mut self,
        key: Key,
        mine: &str,
        there: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut lines = vec![Line::Text(clean(&key.1.display().to_string()))];
        if let Some(bytes) = &there {
            let encoding = self.hosts.drafts.get(&key).map(|d| d.form.encoding);
            let there = encoding
                .and_then(|encoding| text_encoding::decode_as(bytes, encoding))
                .map_or_else(
                    || String::from_utf8_lossy(bytes).into_owned(),
                    |(there, _)| there,
                );
            let gone = lost(&there, mine);
            lines.push(Line::Warning(trf(
                "Saving overwrites what was changed on the host. Lines of the host that are lost: {}",
                &[&gone.len().to_string()],
            )));
            let shown = gone.iter().take(SHOWN);
            lines.extend(shown.map(|line| Line::Item(clean(line))));
        } else {
            lines.push(Line::Warning(
                tr("It is no longer on the host, or cannot be read as text there.").to_owned(),
            ));
        }
        let overwrite = Choice::new("overwrite", "Overwrite", true, move |this, window, cx| {
            this.save_on_host(key.clone(), Expected::There(there.clone()), window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Overwrite file").to_owned();
        let asked = Confirmation::new(title, lines, vec![overwrite], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// The files of hosts with changes that are not saved.
    pub(in crate::workbench) fn unsaved_on_hosts(&self, cx: &App) -> Vec<Key> {
        let drafts = self.hosts.drafts.iter();
        let unsaved = drafts.filter(|(_, draft)| draft.unsaved(cx));
        unsaved.map(|(key, _)| key.clone()).collect()
    }

    /// Ask before the window goes with changes of files of hosts that are not saved.
    pub(in crate::workbench) fn ask_unsaved_on_hosts(
        &mut self,
        panes: Vec<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = self.unsaved_on_hosts(cx);
        let names: Vec<String> = files.iter().map(name_of).collect();
        let lines = listed("Files on hosts with changes that are not saved: {}", &names);
        let discard = Choice::new("discard", "Don't Save", true, move |this, window, cx| {
            this.hosts.drafts.clear();
            this.ask_or_end(panes.clone(), window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Unsaved Changes").to_owned();
        let asked = Confirmation::new(title, lines, vec![discard], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }
}

#[cfg(test)]
impl Workbench {
    pub(super) fn unsaved_drafts(&self) -> Option<()> {
        (!self.hosts.drafts.is_empty()).then_some(())
    }

    /// Put `text` before what the only draft holds.
    pub(super) fn type_in_draft(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.hosts.drafts.values().next() {
            let text = format!("{text}{}", draft.editor.read(cx).value());
            let editor = draft.editor.clone();
            editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
        }
    }

    pub(super) fn draft_said(&self) -> Option<String> {
        let draft = self.hosts.drafts.values().next()?;
        draft.said.as_ref().map(ToString::to_string)
    }
}

pub(super) fn name_of(key: &Key) -> String {
    clean(&format!("{}:{}", key.0, Path::display(&key.1)))
}

#[cfg(test)]
mod tests {
    use super::lost;

    #[test]
    fn what_would_be_overwritten_is_what_the_other_text_does_not_have() {
        assert_eq!(lost("a\nb\nb\nc\n", "b\nc\nd\n"), ["a", "b"]);
        assert_eq!(lost("a\n", "a\n"), [""; 0]);
    }
}
