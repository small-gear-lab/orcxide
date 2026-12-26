// Giving a copy of a bot and taking one follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/sharing/BotShareDialog.tsx
//   src/renderer/src/components/bots/sharing/BotShareReviewPages.tsx
//   src/renderer/src/components/bots/sharing/BotShareReceiveFlow.tsx
//   src/renderer/src/components/bots/sharing/bot-share-flags.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A copy of a bot as a file: the page of its settings that writes one, and the review before a bot is made from
//! one.

use std::path::{Path, PathBuf};

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Bot, BotSettings, Permissions};

use super::Workbench;
use super::bot_page::{BotPage, PageView};
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::settings::switch;
use crate::bot_package::{self, LeftOut, Package, flag_label};
use crate::i18n::{tr, trf};

/// How much of a soul the review shows.
const SOUL_LINES: usize = 12;

/// The page that writes a copy.
pub(super) struct SharePage {
    memory: bool,
    pub(super) note: Entity<InputState>,
    preview: Option<Result<(Package, LeftOut), String>>,
    saved: Option<PathBuf>,
}

impl Workbench {
    pub(super) fn new_share_page(window: &mut Window, cx: &mut Context<Self>) -> SharePage {
        let note = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("What they need to set up, if anything"))
        });
        SharePage {
            memory: false,
            note,
            preview: None,
            saved: None,
        }
    }

    /// The copy of `bot` as it would be written now.
    fn copy_of(&self, bot: &Bot, memory: bool, note: &str) -> Result<(Package, LeftOut), String> {
        let automations = match &self.bots.automations {
            Some(store) => store.automations()?,
            None => Vec::new(),
        };
        bot_package::pack(bot, &automations, memory, note)
    }

    pub(super) fn read_share(&mut self, bot: &Bot) {
        let Some(page) = self.bots.pages.get(&bot.folder) else {
            return;
        };
        if page.view != PageView::Share {
            return;
        }
        let preview = self.copy_of(bot, page.share.memory, "");
        if let Some(page) = self.bots.pages.get_mut(&bot.folder) {
            page.share.preview = Some(preview);
        }
    }

    fn include_memory(&mut self, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        if let Some(page) = self.bots.pages.get_mut(&bot.folder) {
            page.share.memory = !page.share.memory;
        }
        self.read_share(&bot);
        cx.notify();
    }

    /// Ask the desktop where the copy goes.
    fn save_copy(&self, window: &Window, cx: &Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let home = std::env::home_dir().filter(|_| !cfg!(test));
        let directory = home.unwrap_or_else(|| bot.home.clone());
        let name = format!("{}.orcxide-bot.json", bot.folder);
        let picked = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(path))) => this.copy_to(&bot, &path, window, cx),
                Ok(Err(error)) => {
                    if let Some(page) = this.page_mut() {
                        page.problem = Some(error.to_string());
                        cx.notify();
                    }
                }
                Ok(Ok(None)) | Err(_) => {}
            });
        })
        .detach();
    }

    /// Write the copy of `bot` to `path`; a file that is there is only replaced once agreed.
    fn copy_to(&mut self, bot: &Bot, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if path.symlink_metadata().is_err() {
            self.write_copy(bot, path, false, cx);
            return;
        }
        let shown = path.display().to_string();
        let lines = vec![Line::Warning(trf("What is in {} is lost.", &[&shown]))];
        let (bot, path) = (bot.clone(), path.to_path_buf());
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let title = trf("Replace {}?", &[&name]);
        let replace = Choice::new("replace-copy", "Replace", true, move |this, _, cx| {
            this.write_copy(&bot, &path, true, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![replace], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn write_copy(&mut self, bot: &Bot, path: &Path, replace: bool, cx: &mut Context<Self>) {
        let Some(page) = self.bots.pages.get(&bot.folder) else {
            return;
        };
        let note = page.share.note.read(cx).value().to_string();
        let done = self
            .copy_of(bot, page.share.memory, &note)
            .and_then(|(package, _)| bot_package::write(path, &package, replace));
        if let Some(page) = self.bots.pages.get_mut(&bot.folder) {
            page.share.saved = done.is_ok().then(|| path.to_path_buf());
            page.problem = done.err();
        }
        cx.notify();
    }

    pub(super) fn share_page(bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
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
            .gap_1()
            .px_3()
            .pt_2()
            .pb_4()
            .child(Self::crumb(bot, Some("Send a copy"), cx))
            .child(note(
                tr("A file that someone else can make this bot from. It is a copy: nothing that happens to either reaches the other.")
                    .to_owned(),
            ));
        let (package, left_out) = match &page.share.preview {
            Some(Ok(preview)) => preview,
            Some(Err(error)) => return content.child(note(error.clone())),
            None => return content,
        };
        let listed = |names: Vec<&str>| {
            if names.is_empty() {
                note(tr("None").to_owned())
            } else {
                div().text_sm().child(names.join(", "))
            }
        };
        let tools = package.tools.iter().map(|t| t.name.as_str()).collect();
        let automations = package
            .automations
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        content
            .child(title("Skills"))
            .child(listed(package.skill_names()))
            .child(title("Tools"))
            .child(listed(tools))
            .child(title("Automations"))
            .child(listed(automations))
            .child(
                div()
                    .id("share-memory")
                    .debug_selector(|| "share-memory".to_owned())
                    .pt_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .child(div().flex_1().child(tr("Include memory")))
                    .child(switch(page.share.memory, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.include_memory(cx))),
            )
            .children(package.memory.iter().map(|file| note(file.path.clone())))
            .children((!left_out.is_empty()).then(|| title("Not shared")))
            .children(
                left_out
                    .iter()
                    .map(|(what, why)| note(format!("{what} — {}", tr(why)))),
            )
            .child(Self::safety_check(package, cx))
            .child(title("Setup note"))
            .child(Input::new(&page.share.note).small())
            .child(
                div().pt_2().flex().child(
                    button("share-save", tr("Save a copy…"), false, cx)
                        .debug_selector(|| "share-save".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| this.save_copy(window, cx))),
                ),
            )
            .children(
                page.share
                    .saved
                    .as_ref()
                    .map(|path| note(trf("Saved to {}", &[&path.display().to_string()]))),
            )
    }

    fn safety_check(package: &Package, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let flags = package.flags();
        let found = flags.iter().map(|(flag, at, line)| {
            let what = tr(flag_label(*flag));
            let text = trf("{} in {}, line {}", &[what, at, &line.to_string()]);
            div().text_xs().text_color(cx.theme().danger).child(text)
        });
        let nothing = flags
            .is_empty()
            .then(|| div().text_xs().text_color(muted).child(tr("Nothing found")));
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(tr("Safety check")),
            )
            .children(found)
            .children(nothing)
            .children(
                package
                    .secret()
                    .map(|_| div().text_sm().child(tr("Remove the secret to share"))),
            )
    }

    /// Ask the desktop for a copy that someone gave, from the dialog of a new bot.
    pub(super) fn pick_copy(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Open").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let path = match picked {
                    Ok(Ok(Some(paths))) => paths.into_iter().next(),
                    Ok(Ok(None)) | Err(_) => None,
                    Ok(Err(error)) => {
                        this.say_in_field(error.to_string(), cx);
                        None
                    }
                };
                if let Some(path) = path {
                    this.review_copy(&path, window, cx);
                }
            });
        })
        .detach();
    }

    fn say_in_field(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(field) = &mut self.sidebar.field {
            field.error = Some(text.into());
            cx.notify();
        }
    }

    /// Show what the copy at `path` holds, and make the bot only once agreed.
    fn review_copy(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let package = match bot_package::read(path) {
            Ok(package) => package,
            Err(why) => return self.say_in_field(why, cx),
        };
        let chosen = self
            .bot_launches()
            .into_iter()
            .find(|launch| Some(&launch.name) == self.sidebar.agent.as_ref());
        let Some(agent) = chosen.and_then(|launch| launch.key) else {
            return self.say_in_field(tr("Choose an agent that is installed.").to_owned(), cx);
        };
        let settings = BotSettings {
            agent,
            model: self.sidebar.model.map(str::to_owned),
            directory: None,
            // What someone else wrote asks before it does anything, unless said otherwise.
            permissions: self.bots.permissions.or(Some(Permissions::Manual)),
            project: None,
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        self.close_field(window, cx);
        let title = trf("Create {} from this copy?", &[&package.name]);
        let lines = reviewed(&package);
        let create = Choice::new(
            "create-from-copy",
            "Create",
            false,
            move |this, window, cx| {
                this.create_from_copy(&package, settings.clone(), window, cx);
            },
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![create], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn create_from_copy(
        &mut self,
        package: &Package,
        settings: BotSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let automations = self.bots.automations.as_ref();
        match bot_package::unpack(store, automations, package, settings) {
            Ok(bot) => {
                self.fold_bots(false);
                self.read_bots();
                self.enter_workspace(Some(bot.home));
                self.refresh_side(window, cx);
            }
            Err(error) => {
                let lines = vec![Line::Warning(error)];
                let ticket = self.next_id();
                let title = tr("The bot was not made").to_owned();
                let confirmation = Confirmation::new(title, lines, Vec::new(), ticket, cx);
                self.ask_confirmation(confirmation, window, cx);
            }
        }
        cx.notify();
    }
}

/// What a copy holds, as the review lists it.
fn reviewed(package: &Package) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut listed = |title: &str, items: Vec<String>| {
        if !items.is_empty() {
            lines.push(Line::Heading(title.to_owned()));
            lines.extend(items.into_iter().map(Line::Item));
        }
    };
    let soul = package.soul.lines().filter(|line| !line.trim().is_empty());
    let mut shown: Vec<String> = soul.clone().take(SOUL_LINES).map(str::to_owned).collect();
    if soul.count() > SOUL_LINES {
        shown.push("…".to_owned());
    }
    listed("SOUL.md", shown);
    listed(
        tr("Skills"),
        package
            .skill_names()
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    let tools = package.tools.iter().map(|tool| {
        let mut said = format!("{} — {}", tool.name, tool.url);
        if !tool.variables.is_empty() {
            let variables = tool.variables.join(", ");
            said = format!("{said} ({})", trf("not set: {}", &[&variables]));
        }
        said
    });
    listed(tr("Tools"), tools.collect());
    let automations = package.automations.iter().map(|a| a.name.clone());
    listed(tr("Automations, turned off"), automations.collect());
    listed(
        tr("Memory"),
        package.memory.iter().map(|f| f.path.clone()).collect(),
    );
    if !package.setup_note.is_empty() {
        listed(tr("Setup note"), vec![package.setup_note.clone()]);
    }
    for (flag, at, line) in package.flags() {
        let what = tr(flag_label(flag));
        let text = trf("{} in {}, line {}", &[what, &at, &line.to_string()]);
        lines.push(Line::Warning(text));
    }
    lines
}
