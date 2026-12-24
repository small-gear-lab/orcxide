// The editor of a bot's soul follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/bots/BotSoulEditor.tsx
//   src/renderer/src/components/settings/bots/BotSoulPreview.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `SOUL.md` in the settings of a bot: read as it is formatted, or edited. What is typed is saved when the field is
//! left; when the file changed meanwhile, the user says which of the two stays.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Bot, replace_home_file};

use super::Workbench;
use super::bot_page::{BotPage, PageView};
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::sidebar::small;
use crate::i18n::{tr, trf};

const FILE: &str = "SOUL.md";
/// The largest soul that is edited here.
const LARGEST: u64 = 1024 * 1024;

pub(super) struct SoulEdit {
    pub(super) input: Entity<TextareaState>,
    /// The text of the file that what is typed started from.
    base: String,
    /// What the file says now, or why it cannot be read.
    disk: Result<String, String>,
    editing: bool,
    _events: Subscription,
}

impl SoulEdit {
    fn typed(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// Someone else wrote the file while there was typing that is not saved.
    fn changed_on_disk(&self, cx: &App) -> bool {
        let typed = self.typed(cx);
        self.disk
            .as_ref()
            .is_ok_and(|disk| *disk != self.base && *disk != typed)
            && typed != self.base
    }
}

/// The text of the soul in `home`; empty when there is none.
fn read(home: &Path) -> Result<String, String> {
    let file = home.join(FILE);
    match std::fs::metadata(&file) {
        Ok(found) if found.len() > LARGEST => Err(tr("SOUL.md is larger than 1 MiB.").to_owned()),
        Ok(_) => std::fs::read_to_string(&file).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error.to_string()),
    }
}

impl Workbench {
    /// Read the soul of the bot that is shown into its field.
    pub(super) fn open_soul(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let Some(page) = self.bots.pages.get_mut(&bot.folder) else {
            return;
        };
        let disk = read(&bot.home);
        let text = disk.clone().unwrap_or_default();
        // What could not be saved before is still there.
        if page
            .soul
            .as_ref()
            .is_some_and(|soul| soul.typed(cx) != soul.base)
        {
            return;
        }
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(12, 30));
        input.update(cx, |input, cx| input.set_value(text.clone(), window, cx));
        let folder = bot.folder.clone();
        let events = cx.subscribe(&input, move |this, _, event, cx| match event {
            InputEvent::Blur => this.save_soul(&folder, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        page.soul = Some(SoulEdit {
            input,
            editing: text.trim().is_empty(),
            base: text,
            disk,
            _events: events,
        });
        cx.notify();
    }

    /// Write what was typed, unless the file changed under it.
    fn save_soul(&mut self, folder: &str, cx: &mut Context<Self>) {
        let Some(bot) = self
            .bots
            .list
            .iter()
            .find(|bot| bot.folder == folder)
            .cloned()
        else {
            return;
        };
        let file: PathBuf = bot.home.join(FILE);
        let unsaved = self.files.iter().any(|f| f.path == file && f.unsaved(cx));
        let Some(page) = self.bots.pages.get_mut(folder) else {
            return;
        };
        let Some(soul) = &mut page.soul else {
            return;
        };
        let typed = soul.typed(cx);
        if typed == soul.base {
            return;
        }
        soul.disk = read(&bot.home);
        if soul.changed_on_disk(cx) {
            cx.notify();
            return;
        }
        let done = if unsaved {
            Err(tr("Save or close SOUL.md in the editor first.").to_owned())
        } else {
            match replace_home_file(&bot.home, FILE, &soul.base, &typed) {
                // Already what the file says.
                Ok(false) if read(&bot.home).as_ref() == Ok(&typed) => Ok(()),
                Ok(false) => Err(tr("SOUL.md changed meanwhile. Try again.").to_owned()),
                Ok(true) => Ok(()),
                Err(error) => Err(error.to_string()),
            }
        };
        match done {
            Ok(()) => {
                soul.base.clone_from(&typed);
                soul.disk = Ok(typed);
                page.problem = None;
                if let Some(store) = self.bots.shown()
                    && let Err(error) = store.refresh_preamble(&bot)
                {
                    eprintln!("orcxide: the preamble of {}: {error}", bot.name);
                }
            }
            Err(why) => page.problem = Some(why),
        }
        cx.notify();
    }

    /// Save every soul that has typing which can be saved.
    pub(super) fn save_souls(&mut self, cx: &mut Context<Self>) {
        let typed: Vec<String> = self
            .bots
            .pages
            .iter()
            .filter(|(_, page)| {
                page.soul
                    .as_ref()
                    .is_some_and(|soul| soul.typed(cx) != soul.base)
            })
            .map(|(folder, _)| folder.clone())
            .collect();
        for folder in typed {
            self.save_soul(&folder, cx);
        }
    }

    /// Follow the file of the soul that is shown, and save what is typed once the field is not in use.
    pub(super) fn follow_souls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let Some(page) = self.bots.pages.get_mut(&bot.folder) else {
            return;
        };
        let shown = page.view == PageView::Soul;
        let Some(soul) = &mut page.soul else {
            return;
        };
        let focused = soul.input.focus_handle(cx).contains_focused(window, cx);
        if shown && soul.editing && focused {
            return;
        }
        self.save_soul(&bot.folder, cx);
        let Some(soul) = self
            .bots
            .pages
            .get_mut(&bot.folder)
            .and_then(|page| page.soul.as_mut())
        else {
            return;
        };
        let disk = read(&bot.home);
        if disk == soul.disk {
            return;
        }
        soul.disk = disk;
        if soul.typed(cx) == soul.base
            && let Ok(text) = soul.disk.clone()
        {
            soul.base.clone_from(&text);
            soul.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        cx.notify();
    }

    /// Put what the file says in place of what was typed.
    fn use_their_soul(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(soul) = self.page_mut().and_then(|page| page.soul.as_mut()) else {
            return;
        };
        let Ok(text) = soul.disk.clone() else {
            return;
        };
        soul.base.clone_from(&text);
        soul.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        cx.notify();
    }

    fn keep_my_soul(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        if let Some(soul) = self.page_mut().and_then(|page| page.soul.as_mut())
            && let Ok(disk) = soul.disk.clone()
        {
            soul.base = disk;
        }
        self.save_soul(&folder, cx);
    }

    /// Back to the settings; with two texts to choose from, the user is asked first.
    fn leave_soul(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bot) = self.bot_here().cloned()
            && let Some(soul) = self.page_mut().and_then(|page| page.soul.as_mut())
        {
            soul.disk = read(&bot.home);
        }
        let conflict = self
            .page_here()
            .and_then(|(_, page)| page.soul.as_ref())
            .is_some_and(|soul| soul.changed_on_disk(cx));
        if !conflict {
            self.show_page(PageView::Settings, window, cx);
            return;
        }
        let title = trf("{} changed on disk.", &[FILE]);
        let lines = vec![Line::Warning(
            tr("Keep your edit or use the file as it is now before you leave.").to_owned(),
        )];
        let mine = Choice::new("keep-mine", "Keep mine", true, |this, window, cx| {
            this.keep_my_soul(cx);
            this.show_page(PageView::Settings, window, cx);
        });
        let theirs = Choice::new("use-theirs", "Use theirs", true, |this, window, cx| {
            this.use_their_soul(window, cx);
            this.show_page(PageView::Settings, window, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![mine, theirs], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn set_soul_editing(&mut self, editing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        if !editing {
            self.save_soul(&folder, cx);
        }
        let Some(soul) = self.page_mut().and_then(|page| page.soul.as_mut()) else {
            return;
        };
        soul.editing = editing;
        if editing {
            soul.input.update(cx, |input, cx| input.focus(window, cx));
        } else {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    pub(super) fn soul_page(bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let back = small("soul-back", IconName::ChevronLeft)
            .debug_selector(|| "soul-back".to_owned())
            .tooltip(|window, cx| Tooltip::new(tr("Back to Settings")).build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.leave_soul(window, cx)));
        let content = div().flex().flex_col().gap_2().px_3().pt_2().pb_4().child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(back)
                .child(div().truncate().text_color(muted).child(bot.name.clone()))
                .child(div().text_color(muted).child("/"))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("Soul"))),
        );
        let Some(soul) = &page.soul else {
            return content;
        };
        if let Err(error) = &soul.disk {
            return content.child(div().text_color(muted).child(error.clone()));
        }
        let typed = soul.typed(cx);
        let conflict = soul.changed_on_disk(cx);
        let editing = soul.editing || conflict;
        let notice = conflict.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_color(cx.theme().danger)
                        .child(trf("{} changed on disk.", &[FILE])),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button("use-their-soul", tr("Use theirs"), false, cx)
                                .debug_selector(|| "use-their-soul".to_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.use_their_soul(window, cx);
                                })),
                        )
                        .child(
                            button("keep-my-soul", tr("Keep mine"), false, cx)
                                .debug_selector(|| "keep-my-soul".to_owned())
                                .on_click(cx.listener(|this, _, _, cx| this.keep_my_soul(cx))),
                        ),
                )
        });
        let lines = if typed.is_empty() {
            0
        } else {
            typed.split('\n').count()
        };
        let words = typed.split_whitespace().count();
        let body = if editing {
            div().child(Textarea::new(&soul.input))
        } else if typed.trim().is_empty() {
            div().text_color(muted).child(tr(
                "No instructions yet. Double-click or select Edit to write.",
            ))
        } else {
            div().child(TextView::markdown("soul-read", typed.clone()))
        };
        content
            .children(notice)
            .child(Self::soul_bar(bot, typed == soul.base, editing, cx))
            .child(
                div()
                    .id("soul-body")
                    .debug_selector(|| "soul-body".to_owned())
                    .child(body)
                    .when(!editing, |body| {
                        body.on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                            if event.click_count() > 1 {
                                this.set_soul_editing(true, window, cx);
                            }
                        }))
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(muted)
                    .child(trf(
                        "{} lines · {} words",
                        &[&lines.to_string(), &words.to_string()],
                    ))
                    .when(!editing, |footer| footer.child(tr("Double-click to edit"))),
            )
    }

    /// The name of the file, whether it is saved, how it is shown and the way to the file itself.
    fn soul_bar(bot: &Bot, saved: bool, editing: bool, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let file = bot.home.join(FILE);
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().text_xs().child(FILE))
            .child(div().flex_1().text_xs().text_color(muted).child(if saved {
                tr("Saved")
            } else {
                tr("Unsaved")
            }))
            .child(
                button("soul-read-tab", tr("Read"), !editing, cx)
                    .debug_selector(|| "soul-read-tab".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_soul_editing(false, window, cx);
                    })),
            )
            .child(
                button("soul-edit-tab", tr("Edit"), editing, cx)
                    .debug_selector(|| "soul-edit-tab".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_soul_editing(true, window, cx);
                    })),
            )
            .child(
                small("soul-file", IconName::ExternalLink)
                    .debug_selector(|| "soul-file".to_owned())
                    .tooltip(|window, cx| Tooltip::new(tr("Open as file")).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.view_file(&file, window, cx);
                    })),
            )
    }
}
