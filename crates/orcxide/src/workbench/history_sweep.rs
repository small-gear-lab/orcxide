//! The chats of workspaces that are gone, deleted once the setting for that is turned on, as Orca does.

use gpui_kit::{AppContext as _, Context, Window};
use orcxide_core::{
    ChatWithin, Places, Roots, chats_of_gone_workspaces, codex_history_bytes, delete_chat,
};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::removal::chat_lines;
use crate::backend::Backend;
use crate::i18n::{tr, trf};

pub(super) const SETTING: &str = "chat.delete_with_workspace";

impl Workbench {
    /// Ask before the setting is turned on, naming the chats that go at once.
    pub(super) fn ask_history_sweep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let said = tr(
            "orcxide will delete Claude Code and Codex chats from workspaces that no longer exist, including ones deleted before today. Chats from workspaces you still have are kept. Deleted chats can't be recovered.",
        );
        let lines = vec![
            Line::Text(said.to_owned()),
            Line::Text(tr("Loading...").to_owned()),
        ];
        let found: Rc<RefCell<Vec<ChatWithin>>> = Rc::default();
        let turn_on = Choice::new("turn-on", "Turn on", true, {
            let found = found.clone();
            move |this, window, cx| {
                this.put_setting(SETTING, Some(true.into()), window, cx);
                // Only those the question named.
                Self::delete_swept_chats(found.take(), cx);
            }
        });
        let title = tr("Delete Claude Code and Codex history from deleted workspaces?");
        let mut confirmation =
            Confirmation::new(title.to_owned(), lines, vec![turn_on], ticket, cx);
        confirmation.waiting = true;
        self.ask_confirmation(confirmation, window, cx);
        let (parents, listed) = self.workspace_folders();
        let roots = self.history_roots();
        let looking =
            cx.background_spawn(async move { chats_of_gone_workspaces(&roots, &parents, &listed) });
        cx.spawn(async move |this, cx| {
            let chats = looking.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(asked) = this.confirmation.as_mut().filter(|c| c.ticket == ticket) {
                    asked.lines = vec![Line::Text(said.to_owned())];
                    asked.lines.extend(chat_lines(&chats));
                    asked.waiting = false;
                    found.replace(chats);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn history_roots(&self) -> Vec<Roots> {
        let places = self.distinct_history().into_iter();
        places.map(|(_, roots)| roots).collect()
    }

    /// The directories whose children are workspaces, `<workspaces>/<project>`, and all that is listed.
    fn workspace_folders(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let mut tops = Vec::new();
        match &self.backend {
            Backend::Local(Some(projects)) => tops.push(projects.workspaces_root().to_owned()),
            _ => tops.extend(Places::of_user().map(|places| places.worktrees)),
        }
        if let Some(workspaces) = &self.prefs.workspaces {
            let chosen = workspaces.directory.trim();
            let chosen = (!chosen.is_empty()).then(|| super::expanded(chosen));
            tops.extend(chosen.filter(|directory| directory.is_absolute()));
        }
        let mut parents = Vec::new();
        let mut listed = Vec::new();
        for project in &self.sidebar.projects {
            let repository = &project.repository.path;
            listed.push(repository.clone());
            listed.extend(project.worktrees.iter().map(|w| w.path.clone()));
            if let Some(name) = repository.file_name() {
                parents.extend(tops.iter().map(|top| top.join(name)));
            }
        }
        (parents, listed)
    }

    fn delete_swept_chats(chats: Vec<ChatWithin>, cx: &Context<Self>) {
        let deleting = cx.background_spawn(async move {
            chats
                .iter()
                .filter_map(|chat| {
                    let error = delete_chat(chat).err()?;
                    Some(format!("{}: {error}", chat.file.display()))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let failed = deleting.await;
            let _ = this.update(cx, |this, cx| {
                if !failed.is_empty() {
                    this.sidebar.report(failed.join("\n"));
                }
                this.measure_codex_history(cx);
            });
        })
        .detach();
    }

    /// Look at what the history of Codex takes, for the row of the setting.
    pub(super) fn measure_codex_history(&self, cx: &Context<Self>) {
        let roots = self.history_roots();
        let measuring = cx.background_spawn(async move { codex_history_bytes(&roots) });
        cx.spawn(async move |this, cx| {
            let bytes = measuring.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.codex_history = Some(bytes);
                cx.notify();
            });
        })
        .detach();
    }

    /// "Codex history: 12 MB", where there is some.
    pub(super) fn codex_history_said(&self) -> Option<String> {
        let bytes = self.settings.codex_history.filter(|bytes| *bytes > 0)?;
        Some(trf(
            "Codex history: {}",
            &[&super::file_view::viewer::size_text(bytes)],
        ))
    }
}
