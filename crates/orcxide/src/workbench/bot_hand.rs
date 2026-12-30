// Hand to bot: its menu entry, its dialog and what the bot is told follow Orca (https://github.com/stablyai/orca),
// commit 482c3f7633df:
//   src/renderer/src/components/bots/hand-to-bot/HandToBotFlow.tsx
//   src/renderer/src/components/bots/hand-to-bot/WorktreeHandToBotMenuItem.tsx
//   src/shared/bots/hand-over-workspace.ts (the name and the purpose of a new bot)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The owner hands a workspace to a bot: the bot is told where it is and who works there, and holds it from then on.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{BOT_NAME_MAX_LENGTH, BOT_PURPOSE_MAX_LENGTH, Bot, TakeOver};

use super::Workbench;
use super::sidebar::{Question, avatar};
use super::sidebar_menu::entry;
use crate::bot_hook::purpose;
use crate::i18n::{tr, trf};

/// The longest goal, as Orca's field takes.
const GOAL_MAX: usize = 4_000;
/// From how many bots on their list is filtered by name.
const FILTER_FROM: usize = 10;
/// A branch's kind of change, which says nothing about what a bot is for.
const BRANCH_KINDS: [&str; 12] = [
    "fix", "feat", "feature", "chore", "refactor", "docs", "test", "perf", "build", "ci", "wip",
    "hotfix",
];

/// "fix-relay-reconnect" is "Relay Reconnect".
fn suggested_name(workspace: &str) -> String {
    let words = words_of(workspace);
    let skip =
        usize::from(words.len() > 1 && BRANCH_KINDS.contains(&words[0].to_lowercase().as_str()));
    let name: Vec<String> = words[skip..].iter().map(|word| capitalized(word)).collect();
    name.join(" ").chars().take(BOT_NAME_MAX_LENGTH).collect()
}

/// Its task's first line, which is the note of the workspace, else its branch in words.
fn suggested_purpose(note: Option<&str>, branch: &str) -> String {
    let note = note.and_then(|note| note.lines().map(str::trim).find(|line| !line.is_empty()));
    let said = note.map_or_else(|| capitalized(&words_of(branch).join(" ")), str::to_owned);
    said.chars().take(BOT_PURPOSE_MAX_LENGTH).collect()
}

fn words_of(name: &str) -> Vec<&str> {
    let last = name.split('/').rfind(|part| !part.is_empty());
    last.unwrap_or(name)
        .split(|c: char| c == '-' || c == '_' || c == '.' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect()
}

fn capitalized(word: &str) -> String {
    let mut rest = word.chars();
    rest.next()
        .map_or_default(|first| first.to_uppercase().collect::<String>() + rest.as_str())
}

impl Workbench {
    /// "Hand to bot…" in the menu of a workspace of a repository.
    pub(super) fn hand_entry(
        &self,
        workbench: &WeakEntity<Self>,
        path: &Path,
        menu: PopupMenu,
    ) -> PopupMenu {
        let store = self.bots.shown();
        if !self.bots.enabled || store.is_none_or(|store| store.of_home(path).is_some()) {
            return menu;
        }
        let at = path.to_owned();
        let mut menu = menu.separator();
        if self.bot_over(path).is_some() {
            let at = at.clone();
            menu = menu.item(entry(workbench, "Move to Project", move |this, _, cx| {
                this.move_to_project(&at, cx);
            }));
        }
        menu.item(entry(
            workbench,
            "Hand to bot…",
            move |this, window, cx| {
                this.ask_hand_over(at.clone(), window, cx);
            },
        ))
    }

    pub(super) fn ask_hand_over(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bots.picked.clear();
        let many = self.bots.list.len() > FILTER_FROM;
        self.bots.hand_filter = many
            .then(|| cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter by name…"))));
        self.ask(
            Question::HandOver(path),
            tr("e.g. get it merged by Friday"),
            window,
            cx,
        );
    }

    /// The bot that holds the workspace at `path`.
    fn holder_of(&self, path: &Path) -> Option<&Bot> {
        let folder = self.bots.shown()?.handed().read().ok()?.remove(path)?;
        self.bots.list.iter().find(|bot| bot.folder == folder)
    }

    fn take_over_of(&self, path: &Path) -> TakeOver {
        let (project, name) = self.labels_of(path);
        let tabs = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_deref() == Some(path))
            .flat_map(|w| &w.tabs);
        let agents = tabs
            .filter(|tab| tab.agent.is_some())
            .map(|tab| {
                let named = tab.name.clone().or_else(|| tab.agent.clone());
                named.unwrap_or_default()
            })
            .collect();
        TakeOver {
            name,
            path: path.to_owned(),
            project,
            agents,
        }
    }

    /// Which bot takes the workspace, above the field of what it should do with it.
    pub(super) fn hand_over_choice(&self, path: &Path, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let take_over = self.take_over_of(path);
        let owner = self.holder_of(path);
        let agents = match take_over.agents.len() {
            0 => tr("It has no agents running.").to_owned(),
            1 => tr("Its agent keeps running and works for the bot.").to_owned(),
            n => trf(
                "Its {} agents keep running and work for the bot.",
                &[&n.to_string()],
            ),
        };
        let picked = self.bots.picked.first();
        let filter = self.bots.hand_filter.as_ref();
        let query = filter.map_or_default(|input| input.read(cx).value().trim().to_lowercase());
        let shown = self.bots.list.iter();
        let shown = shown.filter(|bot| bot.name.to_lowercase().contains(&query));
        let rows = shown.map(|bot| {
            let has = owner.is_some_and(|owner| owner.folder == bot.folder);
            let folder = bot.folder.clone();
            let selector = format!("hand-{folder}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .when(picked == Some(&bot.folder), |row| {
                    row.bg(cx.theme().secondary)
                })
                .child(avatar(bot))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(bot.name.clone()))
                        .children(purpose(bot).map(|purpose| {
                            div().truncate().text_xs().text_color(muted).child(purpose)
                        })),
                )
                .when(has, |row| {
                    row.text_color(muted)
                        .child(div().text_xs().child(tr("Has it now")))
                })
                .when(!has, |row| {
                    row.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bots.picked = vec![folder.clone()];
                            cx.notify();
                        }))
                })
        });
        let new_bot = Self::hand_to_new_bot(path, cx);
        let moved = owner
            .zip(picked.and_then(|folder| self.bots.list.iter().find(|b| &b.folder == folder)))
            .map(|(owner, picked)| {
                trf(
                    "{} has this workspace now. Handing it over moves it, and its agents, to {}.",
                    &[&owner.name, &picked.name],
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(muted).child(agents))
            .children(filter.map(|input| Input::new(input).small()))
            .child(new_bot)
            .child(
                div()
                    .id("hand-bots")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children(moved.map(|moved| div().text_xs().text_color(muted).child(moved)))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("What should it do with this? (optional)")),
            )
    }

    /// "New bot…", the first row.
    fn hand_to_new_bot(path: &Path, cx: &Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let new_path = path.to_owned();
        div()
            .id("hand-new-bot")
            .debug_selector(|| "hand-new-bot".to_owned())
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().secondary))
            .child(Icon::new(IconName::Plus).size_4())
            .child(
                div().flex_1().child(tr("New bot…")).child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("Set one up for this workspace")),
                ),
            )
            .child(Icon::new(IconName::ChevronRight).size_4().text_color(muted))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ask_bot_for(new_path.clone(), window, cx);
            }))
    }

    /// The dialog of a new bot for this workspace, which takes it over once it is made.
    fn ask_bot_for(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let goal = self
            .sidebar
            .field
            .as_ref()
            .map_or_default(|field| field.input.read(cx).value().to_string());
        let take_over = self.take_over_of(&path);
        let note = self
            .sidebar
            .projects
            .iter()
            .find_map(|project| project.details.get(&path)?.comment.clone());
        self.ask_new_bot(window, cx);
        let name = suggested_name(&take_over.name);
        if let Some(field) = &self.sidebar.field {
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value(name, window, cx));
        }
        if let Some(input) = self.bots.purpose.clone() {
            let purpose = suggested_purpose(note.as_deref(), &take_over.name);
            input.update(cx, |input, cx| input.set_value(purpose, window, cx));
        }
        self.bots.hand_over = Some((path, goal));
    }

    /// Give the workspace to the bot that is picked, and tell it in a new chat.
    pub(super) fn answer_hand_over(
        &mut self,
        path: &Path,
        goal: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The button does nothing until a bot is picked.
        let Some(folder) = self.bots.picked.first().cloned() else {
            return;
        };
        if goal.chars().count() > GOAL_MAX {
            let most = GOAL_MAX.to_string();
            if let Some(field) = &mut self.sidebar.field {
                field.error = Some(trf("A goal of at most {} characters", &[&most]).into());
            }
            cx.notify();
            return;
        }
        let Some(bot) = self.bots.shown().and_then(|store| store.get(&folder).ok()) else {
            return;
        };
        let take_over = self.take_over_of(path);
        self.close_field(window, cx);
        self.enter_workspace(Some(bot.home.clone()));
        // A chat of its own, which leaves the Home Chat to what it is doing.
        if self.start_bot_chat(&bot, Some(&take_over.words(goal)), window, cx) {
            if let Some(tab) = self.tab_mut() {
                tab.custom_title = Some(trf("Took over {}", &[&take_over.name]));
            }
            self.remember();
            self.keep_handed(path, &bot.folder);
            self.follow_bot_rows(cx);
        }
        self.refresh_side(window, cx);
        cx.notify();
    }

    /// What the dialog's button says, and whether it has a bot to hand to.
    pub(super) fn hand_over_button(&self, path: &Path) -> (SharedString, bool) {
        let picked = self.bots.picked.first();
        let picked = picked.and_then(|folder| self.bots.list.iter().find(|b| &b.folder == folder));
        let label = match picked {
            Some(bot) if self.holder_of(path).is_some() => trf("Move to {}", &[&bot.name]).into(),
            _ => tr("Hand over").into(),
        };
        (label, picked.is_some())
    }

    /// The words that a bot just made for a workspace is told first, in place of its greeting.
    pub(super) fn hand_over_words(&self, path: &Path, goal: &str) -> String {
        self.take_over_of(path).words(goal)
    }

    pub(super) fn keep_handed(&mut self, path: &Path, folder: &str) {
        let kept = self
            .bots
            .shown()
            .map(|store| store.handed().give(path, folder));
        if let Some(Err(error)) = kept {
            self.sidebar.report(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{suggested_name, suggested_purpose};

    #[test]
    fn a_new_bot_is_named_after_the_work() {
        assert_eq!(suggested_name("fix-relay-reconnect"), "Relay Reconnect");
        assert_eq!(suggested_name("me/fix"), "Fix");
        assert_eq!(
            suggested_purpose(Some("\n Mend the relay \nmore"), "x"),
            "Mend the relay"
        );
        assert_eq!(suggested_purpose(None, "feat/dark-mode"), "Dark mode");
    }
}
