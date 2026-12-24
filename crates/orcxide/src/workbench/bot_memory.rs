// The memory of a bot in the right sidebar follows Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/settings/bots/BotMemoryList.tsx
//   src/renderer/src/components/bots/settings-view/BotSettingsView.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The facts of `MEMORY.md` one by one: each is read, added, corrected and forgotten without the rest of the file
//! changing.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    Bot, Fact, MEMORY_LINES, add_memory_fact, edit_memory_fact, find_memory_fact,
    memory_fact_has_words, memory_facts, memory_line_count, memory_source_link, read_memory,
    replace_memory,
};

use super::Workbench;
use super::bot_page::{BotPage, PageView};
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::sidebar::small;
use crate::i18n::{tr, trf};

/// The fact that is being corrected, and what is typed for it.
pub(super) struct Edit {
    fact: Fact,
    pub(super) input: Entity<InputState>,
}

/// What a change to the memory is.
enum Change {
    Add(String),
    /// A fact, and the words that take the place of its own.
    Reword(Fact, String),
    Forget(Fact),
}

/// The memory with `change` made, or why there is nothing to write.
fn changed(text: &str, change: &Change) -> Result<String, &'static str> {
    let today = TimeZone::system().to_datetime(Timestamp::now());
    let date = today.strftime("%Y-%m-%d").to_string();
    let add =
        |words: &str| add_memory_fact(text, words, &date).ok_or("That fact is already in memory.");
    match change {
        Change::Add(words) => add(words),
        // When the bot took the fact out while it was typed, what was typed is saved as a new one.
        Change::Reword(fact, words) => find_memory_fact(text, fact).map_or_else(
            || add(words),
            |found| {
                edit_memory_fact(text, &found, words)
                    .ok_or("Those words would not be read as a fact.")
            },
        ),
        Change::Forget(fact) => find_memory_fact(text, fact)
            .and_then(|found| edit_memory_fact(text, &found, ""))
            .ok_or("That fact is no longer in memory."),
    }
}

impl Workbench {
    /// Change the memory of `bot` on disk; false, with the reason on its page, when it was not.
    fn change_memory(&mut self, bot: &Bot, change: &Change, cx: &mut Context<Self>) -> bool {
        let file = bot.home.join("MEMORY.md");
        // Saving the editor afterwards would undo the change.
        let unsaved = self.files.iter().any(|f| f.path == file && f.unsaved(cx));
        let done = if unsaved {
            Err(tr("Save or close MEMORY.md in the editor first.").to_owned())
        } else {
            read_memory(&bot.home)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    let next = changed(&text, change).map_err(|why| tr(why).to_owned())?;
                    match replace_memory(&bot.home, &text, &next) {
                        Ok(true) => Ok(()),
                        Ok(false) => Err(tr("MEMORY.md changed meanwhile. Try again.").to_owned()),
                        Err(error) => Err(error.to_string()),
                    }
                })
        };
        let ok = done.is_ok();
        if let Some(page) = self.bots.pages.get_mut(&bot.folder) {
            page.problem = done.err();
        }
        self.read_bot_page(cx);
        cx.notify();
        ok
    }

    pub(super) fn add_fact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((bot, page)) = self.page_here() else {
            return;
        };
        let (bot, input) = (bot.clone(), page.add.clone());
        let words = input.read(cx).value().to_string();
        if !memory_fact_has_words(&words) {
            self.say_on_page(&bot, tr("Add some words first."), cx);
        } else if self.change_memory(&bot, &Change::Add(words), cx) {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn say_on_page(&mut self, bot: &Bot, said: &str, cx: &mut Context<Self>) {
        if let Some(page) = self.bots.pages.get_mut(&bot.folder) {
            page.problem = Some(said.to_owned());
        }
        cx.notify();
    }

    fn edit_fact(&mut self, fact: Fact, window: &mut Window, cx: &mut Context<Self>) {
        let input = Self::enter_input(Self::save_fact, window, cx);
        let words = fact.text.clone();
        input.update(cx, |input, cx| {
            input.set_value(words, window, cx);
            input.focus(window, cx);
        });
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        if let Some(page) = self.bots.pages.get_mut(&folder) {
            page.edit = Some(Edit { fact, input });
            page.problem = None;
        }
        cx.notify();
    }

    pub(super) fn save_fact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((bot, page)) = self.page_here() else {
            return;
        };
        let Some(edit) = &page.edit else {
            return;
        };
        let words = edit.input.read(cx).value().to_string();
        let (bot, fact) = (bot.clone(), edit.fact.clone());
        if !memory_fact_has_words(&words) {
            self.say_on_page(&bot, tr("Add some words first."), cx);
        } else if words == fact.text || self.change_memory(&bot, &Change::Reword(fact, words), cx) {
            self.close_edit(&bot.folder, window, cx);
        }
    }

    /// Take the field of a correction away, and give the keys back.
    fn close_edit(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = self.bots.pages.get_mut(folder) {
            page.edit = None;
            page.problem = None;
        }
        self.focus_active(window, cx);
    }

    /// Ask before a fact is forgotten, showing it.
    fn ask_forget_fact(&mut self, fact: Fact, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let lines = vec![Line::Item(fact.text.clone())];
        let forget = Choice::new("forget-fact", "Forget", true, move |this, _, cx| {
            this.change_memory(&bot, &Change::Forget(fact.clone()), cx);
        });
        let ticket = self.next_id();
        let title = tr("Forget this fact?").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![forget], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The memory in place of the home of the bot's page.
    pub(super) fn bot_memory_panel(bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let back = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(
                small("memory-back", IconName::ChevronLeft)
                    .debug_selector(|| "memory-back".to_owned())
                    .tooltip(|window, cx| Tooltip::new(tr("Back to Home")).build(window, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show_page(PageView::Home, window, cx);
                    })),
            )
            .child(div().truncate().text_color(muted).child(bot.name.clone()))
            .child(div().text_color(muted).child("/"))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("Memory")));
        let adding = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(div().flex_1().child(Input::new(&page.add).small()))
            .child(
                button("add-fact", tr("Save"), false, cx)
                    .debug_selector(|| "add-fact".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.add_fact(window, cx))),
            );
        let panel = div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pt_2()
            .min_h_0()
            .child(back)
            .child(adding)
            .children(
                page.problem
                    .clone()
                    .map(|said| div().text_xs().text_color(cx.theme().danger).child(said)),
            );
        let text = match &page.memory {
            Ok(text) => text,
            Err(error) => {
                return panel.child(
                    div()
                        .text_color(muted)
                        .child(trf("MEMORY.md cannot be read: {}", &[error])),
                );
            }
        };
        let facts = memory_facts(text);
        let none = facts.is_empty().then(|| {
            div()
                .text_xs()
                .text_color(muted)
                .child(tr("No facts saved yet."))
        });
        // The bot may write while a fact is corrected: the field follows its line, and stays when the fact is gone.
        let edit = page.edit.as_ref();
        let edited = edit.and_then(|edit| find_memory_fact(text, &edit.fact));
        let orphan = edit
            .filter(|_| edited.is_none())
            .map(|edit| Self::edit_row(edit, cx));
        let rows = facts.into_iter().enumerate().map(|(at, fact)| {
            edit.filter(|_| edited.as_ref() == Some(&fact)).map_or_else(
                || Self::fact_row(at, fact, cx),
                |edit| Self::edit_row(edit, cx),
            )
        });
        panel
            .child(Self::memory_heading(bot, memory_line_count(text), cx))
            .children(none)
            .child(
                div()
                    .id("bot-facts")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(orphan)
                    .children(rows),
            )
    }

    /// The name of the file, which opens it, and how full the loaded part is.
    fn memory_heading(bot: &Bot, lines: usize, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let file = bot.home.join("MEMORY.md");
        let full = lines.min(MEMORY_LINES);
        // Both are at most 200.
        let part = f32::from(u16::try_from(full).unwrap_or(0))
            / f32::from(u16::try_from(MEMORY_LINES).unwrap_or(1));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(muted)
            .child("MEMORY.md")
            .child(
                small("memory-file", IconName::ExternalLink)
                    .debug_selector(|| "memory-file".to_owned())
                    .tooltip(|window, cx| Tooltip::new(tr("Open as file")).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.view_file(&file, window, cx);
                    })),
            )
            .child(div().flex_1())
            .child(trf(
                "{} / {} lines",
                &[&lines.to_string(), &MEMORY_LINES.to_string()],
            ))
            .child(
                div()
                    .w(px(40.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(cx.theme().border)
                    .child(div().h_full().w(relative(part)).rounded_full().bg(muted)),
            )
    }

    fn row_frame(cx: &Context<Self>) -> Div {
        div()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().sidebar_border)
    }

    /// The field in place of a fact that is corrected.
    fn edit_row(edit: &Edit, cx: &Context<Self>) -> Div {
        let cancel = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(folder) = this.bot_here().map(|bot| bot.folder.clone()) {
                this.close_edit(&folder, window, cx);
            }
        };
        Self::row_frame(cx)
            .child(Input::new(&edit.input).small())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_1()
                    .pt_1()
                    .child(
                        button("cancel-fact", tr("Cancel"), false, cx)
                            .debug_selector(|| "cancel-fact".to_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cancel(this, window, cx);
                            })),
                    )
                    .child(
                        button("save-fact", tr("Save"), true, cx)
                            .debug_selector(|| "save-fact".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_fact(window, cx);
                            })),
                    ),
            )
    }

    fn fact_row(at: usize, fact: Fact, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let source = fact.source.clone().map(|source| {
            let (words, url) = memory_source_link(&source);
            let url = url.map(str::to_owned);
            div()
                .id(("fact-source", at))
                .min_w_0()
                .truncate()
                .child(trf("From {}", &[words]))
                .when_some(url, |source, url| {
                    source
                        .cursor_pointer()
                        .underline()
                        .on_click(move |_, _, cx| cx.open_url(&url))
                })
        });
        let (edited, forgotten) = (fact.clone(), fact.clone());
        let action = |id: &'static str, icon: IconName, said: &'static str| {
            small((id, at), icon)
                .debug_selector(move || format!("{id}-{at}"))
                .text_color(muted)
                .tooltip(move |window, cx| Tooltip::new(tr(said)).build(window, cx))
        };
        Self::row_frame(cx)
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(fact.text))
                    .child(
                        action("edit-fact", IconName::Pencil, "Edit").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.edit_fact(edited.clone(), window, cx);
                            },
                        )),
                    )
                    .child(
                        action("forget-fact", IconName::Trash, "Forget").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.ask_forget_fact(forgotten.clone(), window, cx);
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_1p5()
                    .text_xs()
                    .text_color(muted)
                    .children(fact.date)
                    .children(source),
            )
    }
}
