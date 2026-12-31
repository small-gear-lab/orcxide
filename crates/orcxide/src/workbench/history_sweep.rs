//! The chats of workspaces that are gone, deleted once the setting for that is turned on, as Orca does, and looked
//! for again from then on, as Orca's cleanup runs do (`chat-history-sweep-schedule.ts`). Unlike Orca, a later look
//! only says what it found: nothing is deleted before the question that names it is answered.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{
    AppContext as _, Context, Div, FontWeight, InteractiveElement as _, ParentElement as _,
    Styled as _, Window, div, px,
};
use orcxide_core::{
    ChatWithin, Places, Roots, chats_of_gone_workspaces, codex_history_bytes, delete_chat,
};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::removal::chat_lines;
use crate::backend::Backend;
use crate::i18n::{tr, trf};

pub(super) const SETTING: &str = "chat.delete_with_workspace";

/// `HOURLY_SWEEP_INTERVAL_MS` of Orca.
const SWEEP_EVERY: Duration = Duration::from_hours(6);

const ASKED: &str = "Delete Claude Code and Codex history from deleted workspaces?";

/// What is known from one look for chats of gone workspaces to the next.
#[derive(Default)]
pub(super) struct HistorySweep {
    looked: Option<Instant>,
    looking: bool,
    /// Found and not yet answered: the card says so.
    found: Vec<ChatWithin>,
    /// Those the user was shown or put away: they are not told of again while this window lives.
    told: BTreeSet<PathBuf>,
}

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
        let mut confirmation =
            Confirmation::new(tr(ASKED).to_owned(), lines, vec![turn_on], ticket, cx);
        // What is found now is named here: the next look is due later.
        self.notices.sweep.looked = Some(Instant::now());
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

    /// Look again for chats of gone workspaces where the setting is on and a look is due.
    pub(super) fn follow_history_sweep(&mut self, cx: &Context<Self>) {
        if !self.prefs.chat.delete_with_workspace {
            self.notices.sweep = HistorySweep::default();
            return;
        }
        let due = self
            .notices
            .sweep
            .looked
            .is_none_or(|looked| looked.elapsed() >= SWEEP_EVERY);
        if !due || self.notices.sweep.looking || self.sidebar.projects.is_empty() {
            return;
        }
        self.notices.sweep.looking = true;
        self.notices.sweep.looked = Some(Instant::now());
        let (parents, listed) = self.workspace_folders();
        let roots = self.history_roots();
        let looking =
            cx.background_spawn(async move { chats_of_gone_workspaces(&roots, &parents, &listed) });
        cx.spawn(async move |this, cx| {
            let chats = looking.await;
            let _ = this.update(cx, |this, cx| {
                this.notices.sweep.looking = false;
                let news = chats
                    .iter()
                    .any(|chat| !this.notices.sweep.told.contains(&chat.file));
                this.notices.sweep.found = if news { chats } else { Vec::new() };
                cx.notify();
            });
        })
        .detach();
    }

    /// Put the card away: what it counted is not told of again.
    fn dismiss_swept(&mut self, cx: &mut Context<Self>) {
        let found = std::mem::take(&mut self.notices.sweep.found);
        self.notices
            .sweep
            .told
            .extend(found.into_iter().map(|c| c.file));
        cx.notify();
    }

    /// Name the chats that were found and ask whether they go.
    fn ask_swept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let named = self.notices.sweep.found.clone();
        self.dismiss_swept(cx);
        let ticket = self.next_id();
        let mut lines = vec![Line::Text(
            tr("Chats from workspaces you still have are kept. Deleted chats can't be recovered.")
                .to_owned(),
        )];
        lines.extend(chat_lines(&named));
        let delete = Choice::new("delete-swept", "Delete", true, move |this, _, cx| {
            this.delete_still_gone(&named, cx);
        });
        let confirmation = Confirmation::new(tr(ASKED).to_owned(), lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Delete those of `named` whose workspace is still gone: the question may have stood for a while.
    fn delete_still_gone(&self, named: &[ChatWithin], cx: &Context<Self>) {
        let named: BTreeSet<PathBuf> = named.iter().map(|chat| chat.file.clone()).collect();
        let (parents, listed) = self.workspace_folders();
        let roots = self.history_roots();
        let looking =
            cx.background_spawn(async move { chats_of_gone_workspaces(&roots, &parents, &listed) });
        cx.spawn(async move |this, cx| {
            let mut chats = looking.await;
            chats.retain(|chat| named.contains(&chat.file));
            let _ = this.update(cx, |_, cx| Self::delete_swept_chats(chats, cx));
        })
        .detach();
    }

    /// "N chats of deleted workspaces", with "Review…" which names them.
    pub(super) fn swept_card(&self, cx: &Context<Self>) -> Option<Div> {
        if self.notices.sweep.found.is_empty() {
            return None;
        }
        let count = self.notices.sweep.found.len().to_string();
        let close = Button::new("swept-close")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .tooltip(tr("Close"))
            .on_click(cx.listener(|this, _, _, cx| this.dismiss_swept(cx)));
        let review = Button::new("swept-review")
            .outline()
            .small()
            .label(tr("Review…"))
            .on_click(cx.listener(|this, _, window, cx| this.ask_swept(window, cx)));
        let theme = cx.theme();
        Some(
            div()
                .absolute()
                .left_4()
                .bottom(px(40.))
                .w(px(320.))
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .text_sm()
                .shadow_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::BOLD)
                                .child(trf("Chats of deleted workspaces: {}", &[&count])),
                        )
                        .child(
                            div()
                                .debug_selector(|| "swept-close".to_owned())
                                .child(close),
                        ),
                )
                .child(
                    div().flex().justify_end().child(
                        div()
                            .debug_selector(|| "swept-review".to_owned())
                            .child(review),
                    ),
                ),
        )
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
