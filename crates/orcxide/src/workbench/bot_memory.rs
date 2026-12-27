// The memory of a bot in the right sidebar follows Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/settings/bots/BotMemoryList.tsx
//   src/renderer/src/components/bots/settings-view/BotSettingsView.tsx
//   src/renderer/src/components/settings/bots/BotMemoryHistory.tsx (at commit f1b33602821c, as are the two below)
//   src/shared/bots/bot-memory-history-copy.ts
//   src/renderer/src/components/bots/settings-view/BotMemoryTopicFiles.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The facts of `MEMORY.md` one by one: each is read, added, corrected and forgotten without the rest of the file
//! changing. Below them, the topic files and what changed in the file, to be undone.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    Bot, Fact, MEMORY_LINES, MemoryAuthor, MemoryChange, add_memory_fact, edit_memory_fact,
    find_memory_fact, memory_fact_has_words, memory_facts, memory_line_count, memory_source_link,
    read_memory, replace_memory, undo_memory_change,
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
    /// Take back what a row of the history says.
    Undo(MemoryChange),
}

/// A file of `memory/`.
pub(super) struct Topic {
    name: String,
    /// Those with words in them.
    lines: usize,
}

/// The topic files of the bot at `home` by name, the archive of what was left out of the memory last.
fn topic_files(home: &Path) -> Vec<Topic> {
    let Ok(entries) = std::fs::read_dir(home.join("memory")) else {
        return Vec::new();
    };
    let mut topics: Vec<Topic> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let file = entry.path();
            let markdown = file.extension().is_some_and(|e| e == "md") && file.is_file();
            markdown.then(|| {
                let text = std::fs::read_to_string(file).unwrap_or_default();
                let lines = text.lines().filter(|line| !line.trim().is_empty()).count();
                Topic { name, lines }
            })
        })
        .collect();
    topics.sort_by_key(|topic| (topic.name == "archive.md", topic.name.clone()));
    topics
}

/// A line without its bullet.
fn shown(line: &str) -> String {
    let line = line.trim();
    let rest = line.strip_prefix(['-', '*']).map(str::trim_start);
    rest.unwrap_or(line).to_owned()
}

/// What changed, in a few words.
fn summary(change: &MemoryChange) -> String {
    let fact = |line: &str| {
        let facts = memory_facts(line);
        facts
            .into_iter()
            .next()
            .map_or_else(|| shown(line), |f| f.text)
    };
    match (&change.added[..], &change.removed[..]) {
        ([added], []) => trf("Added: {}", &[&fact(&added.line)]),
        ([added], [_]) => trf("Edited: {}", &[&fact(&added.line)]),
        ([], [removed]) => trf("Forgot: {}", &[&fact(&removed.line)]),
        (added, []) => trf("Added {} lines", &[&added.len().to_string()]),
        ([], removed) => trf("Forgot {} lines", &[&removed.len().to_string()]),
        (added, removed) => trf(
            "Changed {} lines",
            &[&(added.len() + removed.len()).to_string()],
        ),
    }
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
        Change::Undo(change) => undo_memory_change(text, change)
            .ok_or("Nothing left to undo: those lines changed since."),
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
                    // What others wrote until now is theirs in the history.
                    self.note_memory(bot, &text, MemoryAuthor::Elsewhere);
                    let by = match change {
                        Change::Undo(_) => MemoryAuthor::Undo,
                        _ => MemoryAuthor::Owner,
                    };
                    match replace_memory(&bot.home, &text, &next) {
                        Ok(true) => {
                            // What the owner saved is not what a turn wrote.
                            self.bots.forget_turns(&bot.home);
                            self.note_memory(bot, &next, by);
                            self.rewrite_preamble(bot);
                            Ok(())
                        }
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

    /// What was forgotten must not stay in the preamble of the chats that were started before.
    fn rewrite_preamble(&self, bot: &Bot) {
        if let Some(store) = self.bots.shown()
            && let Err(error) = store.refresh_preamble(bot)
        {
            eprintln!("orcxide: the preamble of {}: {error}", bot.name);
        }
    }

    /// Keep in the history what the memory of `bot` says now.
    fn note_memory(&self, bot: &Bot, text: &str, by: MemoryAuthor) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let at = Timestamp::now().as_second();
        if let Err(error) = store.memory_history(&bot.folder).observe(text, by, at) {
            eprintln!("orcxide: the history of {}'s memory: {error}", bot.name);
        }
    }

    /// A chat in `home` came to rest: what it wrote to the memory goes to the history.
    pub(super) fn note_memory_of(&self, home: &Path) {
        if let Some(bot) = self.bots.list.iter().find(|bot| bot.home == home)
            && let Ok(text) = read_memory(&bot.home)
        {
            self.note_memory(bot, &text, MemoryAuthor::Elsewhere);
        }
    }

    /// Note the memory and read what the page lists of it.
    pub(super) fn read_memory_record(&mut self, bot: &Bot) {
        let text = read_memory(&bot.home);
        if let Ok(text) = &text {
            self.note_memory(bot, text, MemoryAuthor::Elsewhere);
        }
        let changes = self.bots.shown().map_or_else(
            || Ok(Vec::new()),
            |store| store.memory_history(&bot.folder).changes(),
        );
        let topics = topic_files(&bot.home);
        if let Some(page) = self.bots.pages.get_mut(&bot.folder) {
            page.memory = text.map_err(|error| error.to_string());
            page.history = changes.map_err(|error| error.to_string());
            page.topics = topics;
        }
    }

    /// Take back what a row of the history says.
    pub(super) fn undo_in_memory(
        &mut self,
        bot: &Bot,
        change: MemoryChange,
        cx: &mut Context<Self>,
    ) -> bool {
        self.change_memory(bot, &Change::Undo(change), cx)
    }

    /// Undo a change; what it takes out of the file is asked about first.
    fn undo_change(&mut self, change: MemoryChange, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        if change.added.is_empty() {
            self.change_memory(&bot, &Change::Undo(change), cx);
            return;
        }
        let lines = change.added.iter();
        let lines = lines.map(|l| Line::Item(shown(&l.line))).collect();
        let title = tr("Undo this change? These lines are taken out of the memory:").to_owned();
        let undo = Choice::new("undo-change", "Undo", true, move |this, _, cx| {
            this.change_memory(&bot, &Change::Undo(change.clone()), cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![undo], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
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

    /// What was typed on the page that is left is saved, not lost.
    pub(super) fn leave_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_souls(cx);
        let Some((_, page)) = self.page_here() else {
            return;
        };
        if page.view != PageView::Memory {
            return;
        }
        let typed = !page.add.read(cx).value().trim().is_empty();
        if page.edit.is_some() {
            self.save_fact(window, cx);
        }
        if typed {
            self.add_fact(window, cx);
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
                    .children(rows)
                    .children(Self::topic_rows(bot, &page.topics, cx))
                    .child(Self::history_rows(page, cx)),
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

    /// The files of `memory/`, which the bot reads when it needs them; each opens in the editor.
    fn topic_rows(bot: &Bot, topics: &[Topic], cx: &Context<Self>) -> Option<Div> {
        if topics.is_empty() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let rows = topics.iter().enumerate().map(|(at, topic)| {
            let file = bot.home.join("memory").join(&topic.name);
            let lines = if topic.lines == 1 {
                tr("1 line").to_owned()
            } else {
                trf("{} lines", &[&topic.lines.to_string()])
            };
            Self::row_frame(cx)
                .id(("topic", at))
                .debug_selector(move || format!("topic-{at}"))
                .flex()
                .justify_between()
                .cursor_pointer()
                .child(div().truncate().child(topic.name.clone()))
                .child(div().text_xs().text_color(muted).child(lines))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.view_file(&file, window, cx);
                }))
        });
        let title = div()
            .pt_3()
            .text_xs()
            .text_color(muted)
            .child(tr("Topic files"));
        Some(div().child(title).children(rows))
    }

    /// Every change to the file, newest first, under the day it was made.
    fn history_rows(page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let small_text = |text: String| div().text_xs().text_color(muted).child(text);
        let section = div().child(div().pt_3().child(small_text(tr("History").to_owned())));
        let changes = match &page.history {
            Ok(changes) => changes,
            Err(error) => return section.child(small_text(error.clone())),
        };
        if changes.is_empty() {
            return section.child(small_text(tr("No changes yet.").to_owned()));
        }
        let zone = TimeZone::system();
        let now = zone.to_datetime(Timestamp::now());
        let mut last = String::new();
        let rows = changes.iter().enumerate().flat_map(|(at, change)| {
            let made = Timestamp::from_second(change.at).map(|t| zone.to_datetime(t));
            let (day, time) = made.map_or_default(|made| {
                let day = if made.date() == now.date() {
                    tr("Today").to_owned()
                } else if now.date().yesterday().is_ok_and(|day| day == made.date()) {
                    tr("Yesterday").to_owned()
                } else {
                    made.strftime("%F").to_string()
                };
                (day, made.strftime("%R").to_string())
            });
            let heading = (day != last).then(|| small_text(day.clone()).pt_1());
            last = day;
            let open = page.opened == Some(change.id);
            let row = Self::change_row(at, change, &time, open, cx);
            heading
                .into_iter()
                .map(IntoElement::into_any_element)
                .chain([row])
        });
        section.children(rows.collect::<Vec<_>>())
    }

    fn change_row(
        at: usize,
        change: &MemoryChange,
        time: &str,
        open: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let by = match change.by {
            MemoryAuthor::Owner => tr("You, in Settings"),
            MemoryAuthor::Elsewhere => tr("A chat, or the file"),
            MemoryAuthor::Undo => tr("Undo"),
            MemoryAuthor::TidyUp => tr("Tidy-up"),
        };
        let by = if change.undoable() {
            by.to_owned()
        } else {
            trf("{} · Can’t be undone: it held a secret", &[by])
        };
        let id = change.id;
        let head = div()
            .id(("change", at))
            .debug_selector(move || format!("change-{at}"))
            .cursor_pointer()
            .child(div().truncate().child(summary(change)))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(muted)
                    .child(by)
                    .child(time.to_owned()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let folder = this.bot_here().map(|bot| bot.folder.clone());
                if let Some(page) = folder.and_then(|f| this.bots.pages.get_mut(&f)) {
                    page.opened = (page.opened != Some(id)).then_some(id);
                    cx.notify();
                }
            }));
        let lines = open.then(|| {
            let removed = change
                .removed
                .iter()
                .map(|l| format!("− {}", shown(&l.line)));
            let added = change.added.iter().map(|l| format!("+ {}", shown(&l.line)));
            let undone = change.clone();
            let undo = change.undoable().then(|| {
                div().flex().justify_end().child(
                    button("undo-change", tr("Undo"), false, cx)
                        .debug_selector(|| "undo-change".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.undo_change(undone.clone(), window, cx);
                        })),
                )
            });
            div()
                .text_xs()
                .children(removed.map(|line| div().text_color(muted).child(line)))
                .children(added.map(|line| div().child(line)))
                .children(undo)
        });
        Self::row_frame(cx)
            .child(head)
            .children(lines)
            .into_any_element()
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
