// The question before a rewind and putting the files back with the chat follow Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/native-chat/messages/actions/NativeChatRewindDialog.tsx
//   src/main/native-chat/agent-session-wire/rewind/structured-rewind-files.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The files of the workspace with a rewind: keeping them before a message is sent, saying what putting them back
//! would change, and doing it.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use orcxide_core::checkpoints::{self, Kind, Preview, Refusal, Restored};

use crate::i18n::{tr, trf};
use crate::status::Status;
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::{Id, Workbench};

fn millis() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

fn why_not(refusal: &Refusal) -> String {
    match refusal {
        Refusal::NotGit => tr("This folder is not a Git repository.").to_owned(),
        Refusal::NoSnapshot => tr("No file snapshot was saved for this message.").to_owned(),
        Refusal::IndexLocked => tr("Git is busy in this workspace (.git/index.lock is held). Wait for the other Git operation to finish and try again.").to_owned(),
        Refusal::Failed(why) => trf("Couldn't check the file snapshot: {}", &[why]),
    }
}

/// What the question says of the files, and whether they can be put back.
fn file_lines(found: &Result<Preview, Refusal>, busy: bool) -> (Vec<Line>, bool) {
    let preview = match found {
        _ if busy => {
            let why =
                tr("Another chat is active in this workspace. Stop it first to rewind files.");
            return (vec![Line::Text(why.to_owned())], false);
        }
        Ok(preview) => preview,
        Err(refusal) => return (vec![Line::Text(why_not(refusal))], false),
    };
    if preview.changes.is_empty() {
        let same = tr("The workspace files are as they were before this message.");
        return (vec![Line::Text(same.to_owned())], false);
    }
    let of = |kind| {
        let of = preview.changes.iter().filter(move |c| c.kind == kind);
        of.map(|c| c.path.clone()).collect::<Vec<_>>()
    };
    let mut lines = vec![
        Line::Heading(tr("Also rewind workspace files").to_owned()),
        Line::Text(tr("Undoes both agent and manual file edits made since this turn.").to_owned()),
    ];
    lines.extend(listed("Files that are deleted: {}", &of(Kind::Delete)));
    lines.extend(listed(
        "Files whose changes are lost: {}",
        &of(Kind::Replace),
    ));
    lines.extend(listed(
        "Deleted files that come back: {}",
        &of(Kind::Create),
    ));
    (lines, true)
}

impl Workbench {
    pub(super) fn directory_of_pane(&self, pane: Id, cx: &App) -> Option<PathBuf> {
        let pane = self.panes.get(&pane)?;
        pane.view.read(cx).working_directory()
    }

    /// Keep the files of the workspace of `pane` as they are, before `words` is typed into it: what is written
    /// next waits for it. Only the chats of Claude Code on this computer can be rewound.
    pub(in crate::workbench) fn snapshot_before(
        &mut self,
        pane: Id,
        kind: &str,
        words: &str,
        cx: &Context<Self>,
    ) {
        if kind != "claude" {
            return;
        }
        let Some(directory) = self.directory_of_pane(pane, cx) else {
            return;
        };
        let words = words.to_owned();
        let before = self.writing.take();
        self.writing = Some(cx.spawn(async move |_, cx| {
            if let Some(before) = before {
                before.await;
            }
            cx.background_spawn(async move {
                match checkpoints::capture(&directory, &words, millis()) {
                    Ok(()) | Err(Refusal::NotGit) => {}
                    Err(error) => eprintln!("orcxide: file snapshot: {error:?}"),
                }
            })
            .await;
        }));
    }

    /// Whether an agent other than that of `pane` works under `root`.
    fn others_work_in(&self, root: &Path, pane: Id, cx: &App) -> bool {
        self.panes.iter().any(|(&id, other)| {
            id != pane
                && matches!(other.status, Some(Status::Working | Status::Waiting))
                && other
                    .view
                    .read(cx)
                    .working_directory()
                    .is_some_and(|directory| directory.starts_with(root))
        })
    }

    /// Ask before the chat goes back to before the message at `index`. `lost` says what leaves the conversation.
    pub(super) fn ask_rewind_with_files(
        &mut self,
        index: usize,
        lost: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &self.chat else {
            return;
        };
        let Some(message) = chat.messages.get(index) else {
            return;
        };
        let (pane, words, at) = (chat.pane, message.text.clone(), message.at);
        let said = vec![
            Line::Text(
                tr("Discard this message and everything after it. The message returns to the composer so you can edit and resend it.")
                    .to_owned(),
            ),
            Line::Warning(lost),
        ];
        let mut lines = said.clone();
        lines.push(Line::Text(tr("Checking file snapshot...").to_owned()));
        let ticket = self.next_id();
        let title = tr("Rewind to here?").to_owned();
        let mut confirmation = Confirmation::new(title, lines, Vec::new(), ticket, cx);
        confirmation.waiting = true;
        self.ask_confirmation(confirmation, window, cx);
        let directory = self.directory_of_pane(pane, cx);
        let at = at.and_then(|at| u64::try_from(at).ok());
        let look = cx.background_spawn(async move {
            match (directory, at) {
                (Some(directory), Some(at)) => checkpoints::preview(&directory, &words, at),
                (None, _) => Err(Refusal::NotGit),
                (_, None) => Err(Refusal::NoSnapshot),
            }
        });
        cx.spawn(async move |this, cx| {
            let found = look.await;
            let _ = this.update(cx, |this, cx| {
                let busy = found
                    .as_ref()
                    .is_ok_and(|p| this.others_work_in(&p.root, pane, cx));
                let Some(asked) = &mut this.confirmation else {
                    return;
                };
                if asked.ticket != ticket {
                    return;
                }
                let (files, can) = file_lines(&found, busy);
                let mut lines = said;
                lines.extend(files);
                let mut choices = Vec::new();
                if can && let Ok(preview) = found {
                    let with = Choice::new(
                        "rewind-files",
                        "Rewind chat & files",
                        true,
                        move |this, window, cx| {
                            if this.rewind(index, window, cx) {
                                Self::restore_files(preview.clone(), window, cx);
                            }
                        },
                    );
                    choices.push(with);
                }
                choices.push(Choice::new(
                    "rewind-confirm",
                    "Rewind",
                    true,
                    move |this, window, cx| {
                        this.rewind(index, window, cx);
                    },
                ));
                asked.answerable(lines, choices);
                cx.notify();
            });
        })
        .detach();
    }

    fn restore_files(preview: Preview, window: &Window, cx: &Context<Self>) {
        let root = preview.root.clone();
        let restore = cx.background_spawn(async move { checkpoints::restore(&preview, millis()) });
        cx.spawn_in(window, async move |this, cx| {
            let restored = restore.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let said = match restored {
                    Ok(Restored::Done(_)) => None,
                    Ok(Restored::Partly { backup, why }) => Some(trf(
                        "Chat was rewound, but the files in {} may be only partly restored. A backup of your previous files was kept in {}. {}",
                        &[&root.display().to_string(), &backup, &why],
                    )),
                    Err(refusal) => Some(trf(
                        "Chat was rewound, but workspace files could not be restored. File changes on disk were kept. {}",
                        &[&match refusal {
                            Refusal::Failed(why) => why,
                            other => why_not(&other),
                        }],
                    )),
                };
                if let Some(said) = said {
                    this.sidebar.report(said);
                }
                this.refresh(window, cx);
                cx.notify();
            });
        })
        .detach();
    }
}
