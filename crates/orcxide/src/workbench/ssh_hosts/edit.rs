//! A file of a host in an editor, and writing it back there.

use std::path::{Path, PathBuf};

use gpui_kit::component::input::EditorState;
use gpui_kit::*;
use orcxide_core::Git as _;

use super::Workbench;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::remotes::{clean, quoted};
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};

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
    /// The lines of the host end in `\r\n`.
    crlf: bool,
    saving: bool,
    pub(super) said: Option<SharedString>,
}

impl Draft {
    pub(super) fn unsaved(&self, cx: &App) -> bool {
        self.editor.read(cx).value().as_ref() != self.loaded
    }
}

/// What the host is expected to have when a file is written over it.
pub(super) enum Expected {
    /// What was read of it.
    Loaded,
    /// What was told to be there when it was agreed to overwrite it; nothing for no text.
    There(Option<String>),
}

/// What a save came to.
enum Outcome {
    Written,
    /// The host has something else than what was read; nothing when it is not there as text.
    Differs(Option<String>),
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
    /// Show what was read of `key` in its editor: the one with what was typed, when there is one.
    pub(super) fn keep_draft_of_host(
        &mut self,
        key: &Key,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let crlf = text.contains("\r\n");
        let text = text.replace("\r\n", "\n");
        if let Some(draft) = self.hosts.drafts.get_mut(key) {
            if draft.unsaved(cx) {
                if draft.loaded != text {
                    draft.said = Some(tr("Changed on the host since it was read").into());
                }
                return;
            }
            if draft.loaded == text {
                draft.crlf = crlf;
                return;
            }
        }
        let editor = self.new_editor(&key.1, &text, window, cx);
        let draft = Draft {
            editor,
            loaded: text,
            crlf,
            saving: false,
            said: None,
        };
        self.hosts.drafts.insert(key.clone(), draft);
    }

    /// Write what the editor of `key` holds. Unless `over` is what the host has, something else there is asked about.
    pub(super) fn save_on_host(
        &mut self,
        key: Key,
        over: Expected,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let git = self.git_of(&key.0);
        let ssh = self.ssh();
        let reach = self.reach(&key.0);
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
        draft.saving = true;
        draft.said = Some(tr("Saving…").into());
        let text = draft.editor.read(cx).value().to_string();
        let written = if draft.crlf {
            text.replace('\n', "\r\n")
        } else {
            text.clone()
        };
        let expected = match over {
            Expected::Loaded => Some(draft.loaded.clone()),
            Expected::There(there) => there,
        };
        let path = key.1.clone();
        cx.notify();
        let writing = cx.background_spawn(async move {
            let now = git.text(&path).map_err(|error| error.to_string())?;
            let now = now.map(|now| now.replace("\r\n", "\n"));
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
            reach.send(&ssh, &command, written.into_bytes())?;
            Ok::<_, String>(Outcome::Written)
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
            Ok(Outcome::Written) => {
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
        there: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut lines = vec![Line::Text(clean(&key.1.display().to_string()))];
        if let Some(there) = &there {
            let gone = lost(there, mine);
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
