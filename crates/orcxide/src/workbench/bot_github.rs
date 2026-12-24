// The GitHub settings of a bot follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/github/BotGitHubCard.tsx
//   src/renderer/src/components/bots/github/bot-github-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a bot watches on GitHub and who may ask it there, as a page of its settings.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Bot, BotGitHub, GITHUB_ASK};

use super::Workbench;
use super::bot_page::BotPage;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::settings::switch;
use super::sidebar::small;
use crate::cli::bot::github::set;
use crate::i18n::{tr, trf};

/// The page's two fields and what is kept for the bot.
pub(super) struct GitHubPage {
    pub(super) repository: Entity<InputState>,
    pub(super) person: Entity<InputState>,
    record: Result<BotGitHub, String>,
}

/// One of the two lists.
#[derive(Clone, Copy)]
enum List {
    Repositories,
    People,
}

impl Workbench {
    pub(super) fn new_github_page(window: &mut Window, cx: &mut Context<Self>) -> GitHubPage {
        let repository = Self::enter_input(Self::watch_repository, window, cx);
        repository.update(cx, |input, cx| {
            input.set_placeholder("owner/name", window, cx);
        });
        let person = Self::enter_input(Self::allow_person, window, cx);
        person.update(cx, |input, cx| {
            input.set_placeholder(tr("GitHub username"), window, cx);
        });
        GitHubPage {
            repository,
            person,
            record: Ok(BotGitHub::default()),
        }
    }

    pub(super) fn read_github(&mut self, bot: &Bot) {
        let Some(record) = self
            .bots
            .shown()
            .map(|store| store.github().get(&bot.folder))
        else {
            return;
        };
        if let Some(page) = self.bots.pages.get_mut(&bot.folder) {
            page.github.record = record;
        }
    }

    /// Change the record of the bot that is shown; false, with the reason on its page, when it was not.
    fn set_github(&mut self, action: &str, value: Option<&str>, cx: &mut Context<Self>) -> bool {
        let Some(bot) = self.bot_here().cloned() else {
            return false;
        };
        let Some(store) = self.bots.shown() else {
            return false;
        };
        let done = set(store, &bot.folder, action, value);
        let ok = done.is_ok();
        if let Some(page) = self.bots.pages.get_mut(&bot.folder) {
            page.problem = done.err().map(|why| tr_reason(&why));
        }
        self.read_github(&bot);
        cx.notify();
        ok
    }

    fn watch_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, page)) = self.page_here() else {
            return;
        };
        let input = page.github.repository.clone();
        let name = input.read(cx).value().trim().to_owned();
        if !name.is_empty() && self.set_github("watch", Some(&name), cx) {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn allow_person(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, page)) = self.page_here() else {
            return;
        };
        let input = page.github.person.clone();
        let name = input.read(cx).value().trim().to_owned();
        if !name.is_empty() && self.set_github("allow", Some(&name), cx) {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Ask before an entry of a list is removed, naming it.
    fn ask_github_removal(
        &mut self,
        list: List,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self.bot_here() else {
            return;
        };
        let (title, warning, action) = match list {
            List::Repositories => (
                trf("Stop watching {}?", &[&name]),
                trf("Comments there no longer ask {}.", &[&bot.name]),
                "unwatch",
            ),
            List::People => (
                trf("Remove @{}?", &[&name]),
                trf("They can no longer ask {} on GitHub.", &[&bot.name]),
                "deny",
            ),
        };
        let lines = vec![Line::Warning(warning)];
        let remove = Choice::new("remove-github", "Remove", true, move |this, _, cx| {
            this.set_github(action, Some(&name), cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn github_list(list: List, names: &[String], cx: &Context<Self>) -> Div {
        let (id, at_sign) = match list {
            List::Repositories => ("github-repository", ""),
            List::People => ("github-person", "@"),
        };
        div().children(names.iter().enumerate().map(|(at, name)| {
            let removed = name.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().truncate().child(format!("{at_sign}{name}")))
                .child(
                    small((id, at), IconName::Trash)
                        .debug_selector(move || format!("{id}-{at}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.ask_github_removal(list, removed.clone(), window, cx);
                        })),
                )
        }))
    }

    /// A switch of the page, which runs the first of `actions` to turn it on and the second to turn it off.
    fn github_switch(
        id: &'static str,
        title: &'static str,
        on: bool,
        actions: (&'static str, &'static str),
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(div().flex_1().child(tr(title)))
            .child(switch(on, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                let action = if on { actions.1 } else { actions.0 };
                this.set_github(action, None, cx);
            }))
    }

    pub(super) fn github_page(bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().text_xs().text_color(muted).child(text);
        let title = |text: &'static str| {
            div()
                .pt_2()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(tr(text))
        };
        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pt_2()
            .pb_4()
            .child(Self::crumb(bot, Some("GitHub"), cx));
        let record = match &page.github.record {
            Ok(record) => record,
            Err(error) => return content.child(note(error.clone())),
        };
        let add = |input: &Entity<InputState>,
                   id: &'static str,
                   run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().flex_1().child(Input::new(input)))
                .child(
                    button(id, tr("Add"), false, cx)
                        .debug_selector(move || id.to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx))),
                )
        };
        content
            .child(Self::github_switch(
                "github-on",
                "Answer on GitHub",
                record.on,
                ("on", "off"),
                cx,
            ))
            .child(note(trf(
                "Write {} on a line of a comment or description of an issue or pull request.",
                &[&format!("{GITHUB_ASK} {} …", bot.folder)],
            )))
            .child(note(
                tr("The bot answers there with your gh account. Comments are looked for every few minutes.")
                    .to_owned(),
            ))
            .children(record.error.as_ref().map(|error| {
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
            }))
            .child(Self::github_switch(
                "github-default",
                "Default bot for my requests",
                record.default,
                ("default", "undefault"),
                cx,
            ))
            .child(note(trf(
                "It takes a line of yours that starts with {} and names no bot.",
                &[GITHUB_ASK],
            )))
            .child(title("Watched repositories"))
            .child(Self::github_list(
                List::Repositories,
                &record.repositories,
                cx,
            ))
            .when(record.repositories.is_empty(), |content| {
                content.child(note(tr("No repository is watched yet.").to_owned()))
            })
            .child(add(
                &page.github.repository,
                "github-watch",
                Self::watch_repository,
            ))
            .child(title("Who can ask"))
            .child(note(tr("You, as gh is signed in, can always ask.").to_owned()))
            .child(Self::github_list(List::People, &record.people, cx))
            .child(add(
                &page.github.person,
                "github-allow",
                Self::allow_person,
            ))
    }
}

/// Why a change was refused, in the language of the window.
fn tr_reason(why: &str) -> String {
    const KNOWN: [&str; 2] = [
        "A repository is written as owner/name.",
        "That is not a GitHub username.",
    ];
    KNOWN
        .iter()
        .find(|&&known| known == why)
        .map_or_else(|| why.to_owned(), |&known| tr(known).to_owned())
}
