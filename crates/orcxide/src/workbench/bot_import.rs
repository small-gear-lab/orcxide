// Import from another app follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/ImportBotDialog.tsx
//   src/renderer/src/components/bots/ImportBotExportFields.tsx
//   src/renderer/src/components/bots/ImportBotSourceTitle.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The dialog that brings a bot over from another app: one that `OpenClaw`, Hermes or `OpenBot` keeps here, or an export
//! that the old bot made. The new bot reads the old one's files itself in its first chat.

use std::path::{Path, PathBuf};

use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    BotSettings, EXPORT_PROMPT, ImportApp, ImportCandidate, ImportedFrom, REPLY_MAX,
    import_sources, name_from_export,
};

use super::Workbench;
use super::bots::said;
use super::dialog::button;
use super::sidebar::Question;
use crate::i18n::{tr, trf};

/// What the dialog of an import has chosen.
pub(super) struct ImportAsk {
    found: Vec<ImportCandidate>,
    picked: usize,
    /// An export is brought over, although bots were found.
    from_export: bool,
    folder: Option<PathBuf>,
    files: Vec<PathBuf>,
    reply: Entity<TextareaState>,
    /// The name that was put into the field, which gives way to another pick.
    offered: String,
    copied: bool,
}

impl ImportAsk {
    const fn exporting(&self) -> bool {
        self.from_export || self.found.is_empty()
    }

    fn pick(&self) -> Option<&ImportCandidate> {
        (!self.exporting())
            .then(|| self.found.get(self.picked))
            .flatten()
    }

    /// Where the bot named `name` comes from, once something to bring over is chosen.
    fn came_from(&self, name: &str) -> Option<ImportedFrom> {
        let picked = self.pick().map(|one| ImportedFrom {
            app: one.app,
            path: one.folder.clone(),
            agent: Some(one.agent.clone()),
            files: Vec::new(),
            name: one.name.clone(),
            reply: false,
        });
        picked.or_else(|| {
            let (path, files) = self.exporting().then(|| self.exported()).flatten()?;
            Some(ImportedFrom {
                app: ImportApp::Export,
                path,
                agent: None,
                files,
                name: name.to_owned(),
                reply: false,
            })
        })
    }

    /// The folder the new bot reads first, or the first file when only files were dropped, and the others.
    fn exported(&self) -> Option<(PathBuf, Vec<PathBuf>)> {
        let mut paths = self.folder.iter().chain(&self.files).cloned();
        let first = paths.next()?;
        Some((first, paths.collect()))
    }
}

fn kind(one: &ImportCandidate) -> &'static str {
    match one.app {
        ImportApp::Hermes if one.agent == "default" => tr("default profile"),
        ImportApp::Hermes => tr("profile"),
        _ => tr("agent"),
    }
}

/// A folder or file that was chosen, with the way to take it off.
fn path_chip(index: usize, path: &Path, cx: &Context<Workbench>) -> Div {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    let path = path.to_path_buf();
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .child(div().flex_1().min_w_0().truncate().child(name.into_owned()))
        .child(
            button(("import-remove", index), tr("Remove"), false, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.drop_import_path(&path, cx))),
        )
}

impl Workbench {
    /// What another app's bots are offered to a first bot: `OpenClaw`'s first, else Hermes's, as in Orca.
    pub(super) fn import_nudge(&self) -> Option<(ImportApp, usize)> {
        let store = self.bots.shown()?;
        if !self.bots.list.is_empty() || store.import_nudge_dismissed() {
            return None;
        }
        let home = self.bots.apps_home.as_ref()?;
        let found = import_sources(home, &|name| {
            std::env::var(name).ok().filter(|_| !cfg!(test))
        });
        [ImportApp::Openclaw, ImportApp::Hermes]
            .into_iter()
            .find_map(|app| {
                let count = found.iter().filter(|one| one.app == app).count();
                (count > 0).then_some((app, count))
            })
    }

    /// The line of the dialog of a first bot about the bots of another app.
    pub(super) fn nudge_line(&self, cx: &Context<Self>) -> Option<Div> {
        let (app, count) = self.bots.nudge?;
        let (found, bring) = if count == 1 {
            (
                trf("We found a bot in {}.", &[app.label()]),
                tr("Bring it over"),
            )
        } else {
            (
                trf(
                    "We found {} bots in {}.",
                    &[&count.to_string(), app.label()],
                ),
                tr("Bring one over"),
            )
        };
        let bring = button("bot-nudge-import", bring, false, cx)
            .debug_selector(|| "bot-nudge-import".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.ask_import(window, cx)));
        let dismiss = button("bot-nudge-dismiss", tr("Don't show again"), false, cx)
            .debug_selector(|| "bot-nudge-dismiss".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.dismiss_import_nudge(cx)));
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().flex_1().child(found))
                .child(bring)
                .child(dismiss),
        )
    }

    fn dismiss_import_nudge(&mut self, cx: &mut Context<Self>) {
        self.bots.nudge = None;
        if let Some(Err(error)) = self
            .bots
            .shown()
            .map(orcxide_core::Bots::dismiss_import_nudge)
        {
            self.sidebar.report(error.to_string());
        }
        cx.notify();
    }

    pub(super) fn ask_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let home = self.bots.apps_home.clone();
        let found = home.map_or_default(|home| {
            import_sources(&home, &|name| {
                std::env::var(name).ok().filter(|_| !cfg!(test))
            })
        });
        self.ask(Question::Import, tr("Name your bot"), window, cx);
        self.sidebar.agent = self
            .bot_launches()
            .first()
            .map(|launch| launch.name.clone());
        self.sidebar.model = None;
        let reply = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 4)
                .placeholder(tr("Paste its reply, if it wrote one"))
        });
        self.bots.import = Some(ImportAsk {
            found,
            picked: 0,
            from_export: false,
            folder: None,
            files: Vec::new(),
            reply,
            offered: String::new(),
            copied: false,
        });
        self.offer_import_name(window, cx);
    }

    /// The name of the bot brought over under this pick, while it is still there.
    fn imported_as(&self, one: &ImportCandidate) -> Option<(String, String)> {
        self.bots.list.iter().find_map(|bot| {
            let from = ImportedFrom::of_home(&bot.home)?;
            ((from.app, &from.path) == (one.app, &one.folder))
                .then(|| (bot.folder.clone(), bot.name.clone()))
        })
    }

    /// Put the name that goes with what is picked into the field, unless one was typed.
    fn offer_import_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(ask), Some(field)) = (&self.bots.import, &self.sidebar.field) else {
            return;
        };
        // A bot imported before starts unnamed: update it, or name a new bot to make another.
        let name = match ask.pick() {
            Some(one) if self.imported_as(one).is_none() => one.name.clone(),
            Some(_) => String::new(),
            None => {
                let exported = ask.exported();
                exported
                    .and_then(|(path, _)| name_from_export(&path))
                    .unwrap_or_default()
            }
        };
        let input = field.input.clone();
        let typed = input.read(cx).value().to_string();
        if typed.is_empty() || typed == ask.offered {
            input.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
            if let Some(ask) = &mut self.bots.import {
                ask.offered = name;
            }
        }
        cx.notify();
    }

    fn pick_import(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ask) = &mut self.bots.import {
            ask.picked = index;
        }
        self.offer_import_name(window, cx);
    }

    fn switch_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ask) = &mut self.bots.import {
            ask.from_export = !ask.from_export;
        }
        self.offer_import_name(window, cx);
    }

    pub(super) fn take_export_folder(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ask) = &mut self.bots.import {
            ask.folder = Some(folder);
        }
        self.offer_import_name(window, cx);
    }

    fn drop_import_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(ask) = &mut self.bots.import {
            ask.folder = ask.folder.take().filter(|folder| folder != path);
            ask.files.retain(|file| file != path);
            cx.notify();
        }
    }

    fn choose_export_folder(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Open").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(folder) = paths.into_iter().next() {
                        this.take_export_folder(folder, window, cx);
                    }
                }
                Ok(Err(error)) => this.import_problem(error.to_string(), cx),
                Ok(Ok(None)) | Err(_) => {}
            });
        })
        .detach();
    }

    fn import_problem(&mut self, problem: String, cx: &mut Context<Self>) {
        if let Some(field) = &mut self.sidebar.field {
            field.error = Some(problem.into());
            cx.notify();
        }
    }

    /// Make the bot that takes the old one over, and start its first chat.
    pub(super) fn create_import(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = &self.bots.import else {
            return;
        };
        if name.is_empty() {
            return self.import_problem(tr("Name your bot").to_owned(), cx);
        }
        let Some(mut from) = ask.came_from(name) else {
            let problem = tr("Choose a folder or drop the exported files here.");
            return self.import_problem(problem.to_owned(), cx);
        };
        let reply = if ask.exporting() {
            ask.reply.read(cx).value().chars().take(REPLY_MAX).collect()
        } else {
            String::new()
        };
        let chosen = self
            .bot_launches()
            .into_iter()
            .find(|launch| Some(&launch.name) == self.sidebar.agent.as_ref());
        let (Some(store), Some(launch)) = (self.bots.shown(), chosen) else {
            let problem = tr("Choose an agent that is installed.");
            return self.import_problem(problem.to_owned(), cx);
        };
        let settings = BotSettings {
            agent: launch.key.unwrap_or_default(),
            model: self.sidebar.model.map(str::to_owned),
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let made = store
            .create(name, settings)
            .map_err(|error| said(&error))
            .and_then(|bot| match from.furnish(&bot.home, &reply) {
                Ok(()) => Ok(bot),
                Err(error) => {
                    // It was made just now and holds nothing of the user's.
                    drop(store.remove(&bot.folder));
                    drop(std::fs::remove_dir_all(&bot.home));
                    Err(error.to_string())
                }
            });
        match made {
            Ok(bot) => {
                self.close_field(window, cx);
                self.fold_bots(false);
                self.read_bots();
                self.enter_workspace(Some(bot.home.clone()));
                self.start_home_chat(&bot, Some(&from.kickoff()), window, cx);
                self.refresh_side(window, cx);
            }
            Err(error) => self.import_problem(error, cx),
        }
        cx.notify();
    }

    /// The bot an earlier import made gets the new things, instead of a second bot: what to say is typed into its
    /// chat and left for the owner to send.
    fn update_import(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(one) = self.bots.import.as_ref().and_then(ImportAsk::pick) else {
            return;
        };
        let draft = trf(
            "Bring over anything new from {} in {}.",
            &[&one.name, one.app.label()],
        );
        self.close_field(window, cx);
        self.open_bot(folder, window, cx);
        self.draft_when_ready(draft, window, cx);
    }

    /// The title of the dialog, and with several bots found, the way to choose between them.
    fn import_source(&self, ask: &ImportAsk, cx: &Context<Self>) -> Option<AnyElement> {
        let picked = ask.pick()?;
        let label = trf("Import from {}", &[picked.app.label()]);
        if ask.found.len() < 2 {
            return Some(div().child(label).into_any_element());
        }
        let rows: Vec<String> = ask
            .found
            .iter()
            .map(|one| {
                let detail = self.imported_as(one).map_or_else(
                    || format!("{} {}", one.app.label(), kind(one)),
                    |(_, bot)| trf("imported before as {}", &[&bot]),
                );
                format!("{} — {detail}", one.name)
            })
            .collect();
        let (workbench, chosen) = (cx.weak_entity(), ask.picked);
        let menu = gpui_kit::component::button::Button::new("import-source")
            .debug_selector(|| "import-source".to_owned())
            .label(format!("{label}: {}", picked.name))
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                rows.iter().enumerate().fold(menu, |menu, (index, row)| {
                    let workbench = workbench.clone();
                    let item = PopupMenuItem::new(row.clone()).checked(index == chosen);
                    menu.item(item.on_click(move |_, window, cx| {
                        let _ =
                            workbench.update(cx, |this, cx| this.pick_import(index, window, cx));
                    }))
                })
            });
        Some(div().flex().child(menu).into_any_element())
    }

    /// The steps of bringing over an export: the message to the old bot, and the folder it made.
    fn export_steps(ask: &ImportAsk, cx: &Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let copy = if ask.copied {
            tr("Copied")
        } else {
            tr("Copy message")
        };
        let paths = ask.folder.iter().chain(&ask.files).enumerate();
        let chosen = ask.exported().is_some();
        div()
            .id("export-steps")
            .debug_selector(|| "export-steps".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .child(div().child(tr("1. Send your old bot this message")))
            .child(
                div().flex().child(
                    button("copy-export-prompt", copy, false, cx)
                        .debug_selector(|| "copy-export-prompt".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let text = EXPORT_PROMPT.to_owned();
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            if let Some(ask) = &mut this.bots.import {
                                ask.copied = true;
                                cx.notify();
                            }
                        })),
                ),
            )
            .child(div().text_xs().text_color(muted).child(EXPORT_PROMPT))
            .child(div().child(tr("2. Add the folder it made")))
            .children(paths.map(|(index, path)| path_chip(index, path, cx)))
            .when(!chosen, |steps| {
                steps.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_dashed()
                        .border_color(cx.theme().border)
                        .child(note(tr("Drop it here, or")))
                        .child(
                            button("choose-export", tr("choose a folder…"), false, cx)
                                .debug_selector(|| "choose-export".to_owned())
                                .on_click(cx.listener(|_, _, window, cx| {
                                    Self::choose_export_folder(window, cx);
                                })),
                        ),
                )
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let Some(ask) = &mut this.bots.import {
                    for path in paths.paths() {
                        if !ask.files.contains(path) {
                            ask.files.push(path.clone());
                        }
                    }
                }
                this.offer_import_name(window, cx);
            }))
            .when(chosen, |steps| steps.child(Textarea::new(&ask.reply)))
    }

    /// What the dialog of an import asks for beside the name.
    pub(super) fn import_choice(&self, cx: &Context<Self>) -> Option<Div> {
        let ask = self.bots.import.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().text_xs().text_color(muted).child(text);
        let exporting = ask.exporting();
        let about = if exporting {
            tr("Ask your old bot for a copy of itself, then give the copy to your new bot.")
        } else {
            tr("Your new bot reads the old one and sets itself up.")
        };
        let before = ask.pick().and_then(|one| self.imported_as(one));
        let again = before.map(|(folder, bot)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(note(trf("{} came from this bot", &[&bot])))
                .child(
                    button("import-update", trf("Update {}", &[&bot]), false, cx)
                        .debug_selector(|| "import-update".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.update_import(&folder, window, cx);
                        })),
                )
        });
        let nothing_found = ask.found.is_empty().then(|| {
            note(
                tr("No bots found in OpenClaw (~/.openclaw), Hermes (~/.hermes) or OpenBot.")
                    .to_owned(),
            )
        });
        let other = if ask.from_export {
            tr("Back")
        } else {
            tr("From export")
        };
        let switch = (!ask.found.is_empty()).then(|| {
            div().flex().child(
                button("import-from-export", other, false, cx)
                    .debug_selector(|| "import-from-export".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.switch_import(window, cx))),
            )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(self.import_source(ask, cx))
                .child(note(about.to_owned()))
                .children(again)
                .children(switch)
                .children(nothing_found)
                .when(exporting, |content| {
                    content.child(Self::export_steps(ask, cx))
                }),
        )
    }
}
