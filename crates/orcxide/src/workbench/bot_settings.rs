// The settings of a bot as a view of its own follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/settings-view/BotSettingsView.tsx
//   src/renderer/src/components/bots/settings-view/BotSettingsRoot.tsx
//   src/renderer/src/components/bots/settings-view/BotProjectBindingGroup.tsx
//   src/renderer/src/components/bots/bot-home-agent-switch-confirm.tsx
//   src/renderer/src/components/settings/bots/BotGeneralSettings.tsx
//   src/renderer/src/components/settings/bots/use-bot-notification-toggles.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The settings of one bot, in place of its home in the right sidebar: who it is, what it runs on, its project, its
//! soul and memory, what it says on the desktop, and deleting it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Colorize as _;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerState};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    AGENTS, Bot, BotError, BotSettings, Bots, MASCOT_COLORS, MASCOT_SKY, OwnWork, Permissions,
    STALE_CHOICES, WorkChoices, Worn, effort_name, efforts, mascot_outfits, models,
};

use super::Workbench;
use super::bot_page::{BotPage, PageView};
use super::bots::said;
use super::confirm::{Choice, Confirmation, Line};
use super::settings::switch;
use super::side::Side;
use super::sidebar::{avatar, small};
use crate::i18n::{tr, trf};

/// What a switch of the notifications reads and sets.
type Toggle = (
    &'static str,
    &'static str,
    fn(&mut BotSettings) -> &mut bool,
);

const NOTIFICATIONS: [Toggle; 4] = [
    ("bot-mute", "Mute notifications", |s| &mut s.muted),
    ("bot-needs-permission", "Needs permission", |s| {
        &mut s.notifications.needs_permission
    }),
    ("bot-task-complete", "Task complete", |s| {
        &mut s.notifications.task_complete
    }),
    ("bot-could-not-finish", "Couldn’t finish", |s| {
        &mut s.notifications.could_not_finish
    }),
];

const MUTE_NOTE: &str = "Stop sending system notifications. Unread indicators still appear.";

/// What Orca says of a choice, for the agent it is made for.
fn permission_detail(permissions: Option<Permissions>, agent: &str) -> &'static str {
    let Some(permissions) = permissions else {
        return "From Settings → Agents";
    };
    match permissions {
        Permissions::Own => "Terminals and chats follow the agent’s own permission settings.",
        Permissions::Ask if agent == "claude" => {
            "Asks before edits and commands your settings don't allow"
        }
        Permissions::Ask => "Asks before edits or commands it isn't already allowed to make",
        Permissions::AcceptEdits => "Approves file edits and file commands; asks for the rest",
        Permissions::Auto => "Reviews approval requests for you",
        Permissions::FullAccess => match agent {
            "claude" => "Never asks; in chats, not even for your ask rules and hooks",
            "codex" => "Never asks; can edit any file and use the network",
            _ => "Never asks before edits or commands",
        },
    }
}

/// The name of a choice, as Orca writes it.
pub(super) fn permission_label(permissions: Permissions, agent: Option<&str>) -> String {
    match permissions {
        Permissions::Own => agent.map_or_else(
            || tr("Agents' own settings").to_owned(),
            |agent| trf("Use {}'s own settings", &[agent]),
        ),
        Permissions::Ask => tr("Ask for approval").to_owned(),
        Permissions::AcceptEdits => tr("Accept edits").to_owned(),
        Permissions::Auto => tr("Approve for me").to_owned(),
        Permissions::FullAccess => tr("Full access").to_owned(),
    }
}

fn permissions_name(permissions: Option<Permissions>) -> String {
    permissions.map_or_else(
        || tr("Default").to_owned(),
        |permissions| permission_label(permissions, None),
    )
}

/// Following the settings, and the choices that the agent of a bot has: each with where it stands among all.
pub(super) fn permission_choices(
    agent: &str,
) -> impl Iterator<Item = (usize, Option<Permissions>, &'static str)> + '_ {
    let known = AGENTS.iter().find(|one| one.id == agent);
    std::iter::once(None)
        .chain(Permissions::ALL.map(Some))
        .enumerate()
        .filter(move |(_, level)| {
            level.is_none_or(|level| known.is_none_or(|known| known.offers(level)))
        })
        .map(move |(at, level)| (at, level, permission_detail(level, agent)))
}

pub(super) fn group(title: Option<&'static str>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div().flex().flex_col().children(title.map(|title| {
        div()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .child(tr(title))
    }))
}

/// A row of the settings; `value` is what it is set to.
pub(super) fn row(
    id: impl Into<SharedString>,
    title: impl IntoElement,
    value: Option<String>,
    cx: &App,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(30.))
        .px_2()
        .rounded_md()
        .cursor_pointer()
        .hover(|row| row.bg(cx.theme().sidebar_accent))
        .child(div().flex_1().min_w_0().child(title))
        .children(value.map(|value| {
            div()
                .max_w(px(180.))
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(value)
        }))
}

/// A choice of one of a list, with a check at the chosen one.
/// A row of how the bot works: its selector, that of its reset, its title, the bot's own answer, what holds, and how
/// to answer.
type WorkRow = (
    &'static str,
    &'static str,
    &'static str,
    Option<bool>,
    bool,
    fn(&mut OwnWork, Option<bool>),
);

fn choice(
    id: (&'static str, usize),
    title: impl IntoElement,
    detail: Option<&'static str>,
    chosen: bool,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || format!("{}-{}", id.0, id.1))
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .hover(|row| row.bg(cx.theme().sidebar_accent))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .children(detail.map(|detail| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr(detail))
                })),
        )
        .children(chosen.then(|| Icon::new(IconName::Check).size_4()))
}

impl Workbench {
    /// Show the settings of a bot: its home, with them at the right.
    pub(super) fn open_bot_settings(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self
            .bots
            .store
            .as_ref()
            .and_then(|store| store.get(folder).ok())
        else {
            return;
        };
        if self.workspace().path.as_ref() != Some(&bot.home) {
            self.enter_workspace(Some(bot.home));
            self.focus_active(window, cx);
        }
        self.side = Some(Side::BotHome);
        self.overlay = None;
        self.refresh_side(window, cx);
        self.show_page(PageView::Settings, window, cx);
    }

    /// Show this of the page of the bot.
    pub(super) fn show_page(
        &mut self,
        view: PageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.bot_here().map(|bot| bot.name.clone()) else {
            return;
        };
        self.leave_page(window, cx);
        let Some(page) = self.page_mut() else {
            return;
        };
        page.view = view;
        page.problem = None;
        if view == PageView::Settings {
            page.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
        self.read_bot_page(cx);
        if view == PageView::Settings {
            self.read_bot_google();
        }
        if view == PageView::Soul {
            self.open_soul(window, cx);
        }
    }

    /// Take what became of a change to the bot that is shown.
    fn bot_changed<T>(
        &mut self,
        changed: Result<T, orcxide_core::BotError>,
        cx: &mut Context<Self>,
    ) {
        let problem = changed.err().map(|error| said(&error));
        self.read_bots();
        if let Some(page) = self.page_mut() {
            page.problem = problem;
        }
        self.read_bot_page(cx);
        cx.notify();
    }

    /// Change what the bot that is shown is set to.
    pub(super) fn set_of_bot(
        &mut self,
        set: impl FnOnce(&mut BotSettings),
        cx: &mut Context<Self>,
    ) {
        let Some((store, folder)) = self
            .bots
            .store
            .clone()
            .zip(self.bot_here().map(|bot| bot.folder.clone()))
        else {
            return;
        };
        let changed = store.get(&folder).and_then(|bot| {
            let mut settings = bot.settings;
            set(&mut settings);
            store.change(&folder, "", settings)
        });
        self.bot_changed(changed, cx);
    }

    /// Return in the field of the name.
    pub(super) fn rename_from_settings(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some((store, bot)) = self.bots.store.clone().zip(self.bot_here().cloned()) else {
            return;
        };
        let Some(name) = self
            .page_here()
            .map(|(_, page)| page.name.read(cx).value().to_string())
        else {
            return;
        };
        let changed = store.change(&bot.folder, &name, bot.settings);
        self.bot_changed(changed, cx);
    }

    /// Choose another agent, or another model of the same. Another agent is asked about first.
    fn choose_agent(
        &mut self,
        agent: &str,
        label: &str,
        model: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self.bot_here() else {
            return;
        };
        if bot.settings.agent == agent {
            self.set_of_bot(
                |settings| {
                    settings.model = model.map(str::to_owned);
                    // A level that the model does not have goes with the change.
                    let levels = efforts(&settings.agent, model.unwrap_or_default());
                    if (settings.effort.as_deref()).is_some_and(|kept| !levels.contains(&kept)) {
                        settings.effort = None;
                    }
                },
                cx,
            );
            return;
        }
        let title = trf("Switch {} to {}?", &[&bot.name, label]);
        let lines = vec![Line::Text(trf(
            "New chats and automations will use {}. Open chats won’t change.",
            &[label],
        ))];
        let agent = agent.to_owned();
        let switch = Choice::new("switch-agent", "Switch", false, move |this, _, cx| {
            let agent = agent.clone();
            this.set_of_bot(
                |settings| {
                    settings.agent = agent;
                    settings.model = model.map(str::to_owned);
                    settings.effort = None;
                },
                cx,
            );
        });
        if !self.prefs.confirmations.bot_agent_switch {
            switch.run_unasked(self, window, cx);
            return;
        }
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![switch], ticket, cx)
            .skippable("confirmations.bot_agent_switch");
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Ask the desktop for a picture of the bot.
    fn upload_picture(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Upload").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.picture_picked(path, window, cx);
                    }
                }
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    if let Some(page) = this.page_mut() {
                        page.problem = Some(error.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Take the chosen picture; the one that is there is only replaced once agreed.
    pub(super) fn picture_picked(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_picture(
            move |store, folder| store.set_picture(folder, &path),
            window,
            cx,
        );
    }

    fn ask_picture_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let title = trf("Remove the picture of {}?", &[&bot.name]);
        let lines = vec![Line::Warning(
            tr("The picture it has now is deleted.").to_owned(),
        )];
        let remove = Choice::new("remove-picture", "Remove", true, move |this, _, cx| {
            if let Some(store) = this.bots.store.clone() {
                let changed = store.remove_picture(&bot.folder);
                this.bot_changed(changed, cx);
            }
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The line above the settings: back, and where one is.
    pub(super) fn crumb(bot: &Bot, page: Option<&'static str>, cx: &Context<Self>) -> Div {
        let back = if page.is_some() {
            "Back to Settings"
        } else {
            "Back to Home"
        };
        let to = if page.is_some() {
            PageView::Settings
        } else {
            PageView::Home
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                small("bot-back", IconName::ChevronLeft)
                    .debug_selector(|| "bot-back".to_owned())
                    .tooltip(move |window, cx| Tooltip::new(tr(back)).build(window, cx))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.show_page(to, window, cx)),
                    ),
            )
            .child(div().min_w_0().truncate().child(bot.name.clone()))
            .child("/")
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(page.unwrap_or("Settings"))),
            )
    }

    pub(super) fn bot_settings_panel(
        &self,
        bot: &Bot,
        page: &BotPage,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let content = match page.view {
            PageView::Agent => self.agent_page(bot, cx),
            PageView::Permissions => Self::permissions_page(bot, cx),
            PageView::Upkeep => self.upkeep_page(bot, page, cx),
            PageView::Soul => Self::soul_page(bot, page, cx),
            PageView::GitHub => Self::github_page(bot, page, cx),
            PageView::Share => Self::share_page(bot, page, cx),
            _ => self.settings_root(bot, page, cx),
        };
        div()
            .id("bot-settings")
            .size_full()
            .overflow_y_scroll()
            .child(content.children(page.problem.clone().map(|problem| {
                div()
                    .debug_selector(|| "bot-problem".to_owned())
                    .text_color(cx.theme().danger)
                    .child(problem)
            })))
    }

    /// Where else than here it can be asked.
    pub(super) fn places_group(cx: &Context<Self>) -> Div {
        group(Some("Places to ask it"), cx).child(
            row("bot-settings-github", "GitHub", None, cx).on_click(cx.listener(
                |this, _, window, cx| {
                    // The page of GitHub is in the panel of the bot.
                    this.side = Some(Side::BotHome);
                    this.show_page(PageView::GitHub, window, cx);
                },
            )),
        )
    }

    /// What it may use of the accounts here.
    pub(super) fn bot_connectors_group(
        &self,
        bot: &Bot,
        page: &BotPage,
        cx: &Context<Self>,
    ) -> Div {
        let watching = self
            .bots
            .store
            .as_ref()
            .and_then(|store| store.github().get(&bot.folder).ok())
            .filter(|record| record.on);
        let askers = watching.map_or_default(|record| record.people);
        Self::connectors_group(page.google.as_ref(), &askers, &bot.name, cx)
    }

    /// Giving it to someone.
    fn copy_group(cx: &Context<Self>) -> Div {
        group(Some("Sharing"), cx).child(
            row("bot-settings-share", tr("Send a copy…"), None, cx).on_click(cx.listener(
                |this, _, window, cx| {
                    this.show_page(PageView::Share, window, cx);
                },
            )),
        )
    }

    /// After how long its untouched items are stale.
    fn items_group(bot: &Bot, cx: &Context<Self>) -> Div {
        let chosen = bot.settings.items_stale.unwrap_or(orcxide_core::STALE_DAYS);
        let choices = STALE_CHOICES.into_iter().enumerate().map(|(at, days)| {
            let words = if days == 0 {
                tr("Never").to_owned()
            } else {
                trf("{} days", &[&days.to_string()])
            };
            choice(("bot-stale", at), words, None, chosen == days, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.set_of_bot(|settings| settings.items_stale = Some(days), cx);
                },
            ))
        });
        group(Some("Mark items stale after"), cx).children(choices)
    }

    /// The pages of its soul and its memory.
    fn soul_group(cx: &Context<Self>) -> Div {
        group(Some("Soul and memory"), cx)
            .child(
                row("bot-settings-soul", tr("Soul"), None, cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.show_page(PageView::Soul, window, cx);
                    },
                )),
            )
            .child(
                row("bot-settings-memory", tr("Memory"), None, cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.show_page(PageView::Memory, window, cx);
                    },
                )),
            )
            .child(
                row("bot-settings-upkeep", tr("Memory upkeep"), None, cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.show_page(PageView::Upkeep, window, cx);
                    },
                )),
            )
    }

    fn settings_root(&self, bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let card = Self::picture_card(bot, page, cx);
        let card = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(card)
            .children(
                page.mascots
                    .then(|| Self::mascot_picker(bot, &page.mascot_color, cx)),
            )
            .children(
                page.mascots
                    .then(|| self.generate_row(bot, &page.description_of_look, cx))
                    .flatten(),
            );
        let agent = group(Some("Agent"), cx)
            .child(
                row(
                    "bot-agent",
                    tr("Agent and model"),
                    Some(page.agent.clone()),
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_page(PageView::Agent, window, cx);
                })),
            )
            .child(
                row(
                    "bot-permissions",
                    tr("Permissions"),
                    Some(permissions_name(bot.settings.permissions)),
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_page(PageView::Permissions, window, cx);
                })),
            )
            .children(Self::work_rows(bot, self.work_defaults(), cx))
            .child(
                row("bot-active", tr("Active"), None, cx)
                    .child(switch(!bot.settings.paused, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_of_bot(|settings| settings.paused = !settings.paused, cx);
                    })),
            )
            .child(self.bot_project_row(bot, cx))
            .children(self.secret_rows(bot, cx));
        let notifications =
            group(Some("Notifications"), cx).children(NOTIFICATIONS.iter().enumerate().map(
                |(at, &(id, title, of))| {
                    let mut now = bot.settings.clone();
                    let on = *of(&mut now);
                    let title = div().child(tr(title)).when(at == 0, |title| {
                        title.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(tr(MUTE_NOTE)),
                        )
                    });
                    row(id, title, None, cx)
                        .child(switch(on, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_of_bot(
                                |settings| {
                                    let value = of(settings);
                                    *value = !*value;
                                },
                                cx,
                            );
                        }))
                },
            ));
        let folder = bot.folder.clone();
        let delete = row("bot-delete", tr("Delete bot…"), None, cx)
            .text_color(cx.theme().danger)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ask_bot_deletion(&folder, window, cx);
            }));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .px_3()
            .pt_2()
            .pb_4()
            .child(Self::crumb(bot, None, cx))
            .child(card)
            .child(agent)
            .child(Self::soul_group(cx))
            .child(Self::places_group(cx))
            .child(self.bot_connectors_group(bot, page, cx))
            .child(Self::copy_group(cx))
            .child(Self::tools_and_apps(bot, page, cx))
            .child(self.bot_skills_group(bot, page, cx))
            .child(notifications)
            .child(self.look_group(bot, page, cx))
            .child(Self::items_group(bot, cx))
            .child(delete)
    }

    /// The picture and the name of the bot.
    fn picture_card(bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let workbench = cx.weak_entity();
        let has_picture = bot.picture.is_some();
        let edit = gpui_kit::component::button::Button::new("bot-picture")
            .debug_selector(|| "bot-picture".to_owned())
            .icon(IconName::Pencil)
            .xsmall()
            .compact()
            .tooltip(tr("Change picture"))
            .dropdown_menu(move |menu, _, _| {
                let upload = workbench.clone();
                let menu = menu.item(PopupMenuItem::new(tr("Upload picture")).on_click(
                    move |_, window, cx| {
                        let _ = upload.update(cx, |_, cx| Self::upload_picture(window, cx));
                    },
                ));
                let paste = workbench.clone();
                let menu = menu.item(PopupMenuItem::new(tr("Paste picture")).on_click(
                    move |_, window, cx| {
                        let _ = paste.update(cx, |this, cx| this.paste_picture(window, cx));
                    },
                ));
                let mascots = workbench.clone();
                let menu = menu.item(PopupMenuItem::new(tr("Choose a mascot")).on_click(
                    move |_, _, cx| {
                        let _ = mascots.update(cx, Self::toggle_mascots);
                    },
                ));
                let remove = workbench.clone();
                menu.item(
                    PopupMenuItem::new(tr("Remove picture"))
                        .disabled(!has_picture)
                        .on_click(move |_, window, cx| {
                            let _ =
                                remove.update(cx, |this, cx| this.ask_picture_removal(window, cx));
                        }),
                )
            });
        div()
            .flex()
            .items_center()
            .gap_2()
            .p_2()
            .rounded_lg()
            .bg(cx.theme().secondary)
            .child(avatar(bot).size_9().text_size(px(16.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| "bot-name".to_owned())
                    .child(Input::new(&page.name).small()),
            )
            .child(edit)
    }

    /// The mascots to take as the picture, and the colors behind one.
    fn mascot_picker(bot: &Bot, any: &Entity<ColorPickerState>, cx: &Context<Self>) -> Div {
        let shown = bot.picture.as_deref().and_then(orcxide_core::mascot_of);
        let color = shown
            .as_ref()
            .map_or(MASCOT_SKY, |shown| shown.color.as_str())
            .to_owned();
        let outfit = shown.as_ref().and_then(|shown| shown.outfit);
        let border = cx.theme().primary;
        let tiles = orcxide_core::pickable_mascots().map(|id| {
            let chosen = shown.as_ref().is_some_and(|shown| shown.id == id);
            let svg = orcxide_core::outfitted_svg(id, &color, outfit).unwrap_or_default();
            let image = Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
            let color = color.clone();
            div()
                .id(id)
                .debug_selector(move || format!("mascot-{id}"))
                .size_10()
                .rounded_md()
                .overflow_hidden()
                .border_2()
                .border_color(transparent_black())
                .when(chosen, |tile| tile.border_color(border))
                .cursor_pointer()
                .child(img(image).size_full())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_mascot(id, &color, outfit, window, cx);
                }))
        });
        let swatches = shown.as_ref().map(|shown| {
            let (id, color) = (shown.id, shown.color.as_str());
            let swatches = MASCOT_COLORS
                .into_iter()
                .enumerate()
                .map(|(at, (hex, name))| {
                    let value = u32::from_str_radix(&hex[1..], 16).unwrap_or_default();
                    div()
                        .id(("mascot-color", at))
                        .debug_selector(move || format!("mascot-color-{at}"))
                        .size_5()
                        .rounded_full()
                        .border_2()
                        .border_color(cx.theme().border)
                        .when(color == hex, |swatch| swatch.border_color(border))
                        .bg(rgb(value))
                        .cursor_pointer()
                        .tooltip(move |window, cx| Tooltip::new(tr(name)).build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_mascot(id, hex, outfit, window, cx);
                        }))
                });
            let any = div()
                .debug_selector(|| "mascot-color-any".to_owned())
                .child(ColorPicker::new(any).small());
            let row = div().flex().flex_wrap().items_center().gap_1();
            row.children(swatches).child(any)
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().flex_wrap().gap_1().children(tiles))
            .children(swatches)
            .children(shown.as_ref().map(|shown| Self::outfit_picker(shown, cx)))
    }

    /// What the mascot wears: nothing, then each outfit, shown on the mascot itself.
    fn outfit_picker(shown: &Worn, cx: &Context<Self>) -> Div {
        let border = cx.theme().primary;
        let (id, chosen) = (shown.id, shown.outfit);
        let outfits = std::iter::once(None).chain(mascot_outfits().map(Some));
        let tiles = outfits.enumerate().map(|(at, outfit)| {
            let (outfit, name) = outfit.map_or((None, "No outfit"), |(id, name)| (Some(id), name));
            let color = shown.color.clone();
            let svg = orcxide_core::outfitted_svg(id, &color, outfit).unwrap_or_default();
            let image = Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
            div()
                .id(("mascot-outfit", at))
                .debug_selector(move || format!("mascot-outfit-{}", outfit.unwrap_or("none")))
                .size_10()
                .rounded_md()
                .overflow_hidden()
                .border_2()
                .border_color(transparent_black())
                .when(chosen == outfit, |tile| tile.border_color(border))
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tr(name)).build(window, cx))
                .child(img(image).size_full())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_mascot(id, &color, outfit, window, cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().child(tr("Outfit")))
            .child(div().flex().flex_wrap().gap_1().children(tiles))
    }

    pub(super) fn toggle_mascots(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.page_mut() {
            page.mascots = !page.mascots;
            let shown = page.mascots;
            cx.notify();
            if shown {
                self.check_generation(cx);
            }
        }
    }

    /// Take a mascot; a picture that was brought is only replaced once agreed, as its copy is deleted.
    fn pick_mascot(
        &mut self,
        id: &'static str,
        color: &str,
        outfit: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let color = color.to_owned();
        self.replace_picture(
            move |store, folder| store.set_mascot(folder, id, &color, outfit),
            window,
            cx,
        );
    }

    /// Put `color` behind the mascot that is the picture.
    pub(super) fn color_mascot(
        &mut self,
        color: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.bot_here().and_then(|bot| bot.picture.as_deref());
        let Some(shown) = shown.and_then(orcxide_core::mascot_of) else {
            return;
        };
        // Without the digits of the transparency, which a tile has not.
        let color: String = color.to_hex().chars().take(7).collect();
        self.pick_mascot(shown.id, &color.to_lowercase(), shown.outfit, window, cx);
    }

    /// Take the picture that the clipboard holds.
    pub(super) fn paste_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pasted = cx.read_from_clipboard().and_then(|item| {
            item.into_entries().find_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some(image),
                _ => None,
            })
        });
        let pasted = pasted.and_then(|image| match image.format {
            ImageFormat::Png => Some(("png", image.bytes)),
            ImageFormat::Jpeg => Some(("jpg", image.bytes)),
            _ => None,
        });
        let Some((kind, bytes)) = pasted else {
            if let Some(page) = self.page_mut() {
                page.problem = Some(tr("The clipboard holds no PNG or JPEG picture").to_owned());
                cx.notify();
            }
            return;
        };
        self.replace_picture(
            move |store, folder| store.set_picture_bytes(folder, kind, &bytes),
            window,
            cx,
        );
    }

    fn replace_picture(
        &mut self,
        change: impl FnOnce(&Bots, &str) -> Result<Bot, BotError> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_picture_then(change, |_| {}, window, cx);
    }

    /// Change the picture as `change` does, after a confirmation when that deletes a picture that was brought;
    /// `then` runs once it was done.
    pub(super) fn replace_picture_then(
        &mut self,
        change: impl FnOnce(&Bots, &str) -> Result<Bot, BotError> + 'static,
        then: impl FnOnce(&mut Self) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let brought = bot
            .picture
            .as_deref()
            .is_some_and(|picture| orcxide_core::mascot_of(picture).is_none());
        let folder = bot.folder.clone();
        let apply = move |this: &mut Self, cx: &mut Context<Self>| {
            if let Some(store) = this.bots.store.clone() {
                let changed = change(&store, &folder);
                if changed.is_ok() {
                    then(this);
                }
                this.bot_changed(changed, cx);
            }
        };
        if !brought {
            apply(self, cx);
            return;
        }
        let title = trf("Replace the picture of {}?", &[&bot.name]);
        let lines = vec![Line::Warning(
            tr("The picture it has now is deleted.").to_owned(),
        )];
        let apply = std::cell::Cell::new(Some(apply));
        let replace = Choice::new("replace-picture", "Replace", true, move |this, _, cx| {
            if let Some(apply) = apply.take() {
                apply(this, cx);
            }
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![replace], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// A switch for each secret of the bound project.
    fn secret_rows(&self, bot: &Bot, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let bound = bot.settings.project.as_deref();
        let projects = self.sidebar.projects.iter();
        let secrets = projects
            .map(|project| &project.repository)
            .find(|repository| Some(repository.path.as_path()) == bound)
            .map_or_default(|repository| repository.settings.secrets.as_slice());
        secrets
            .iter()
            .enumerate()
            .map(|(at, secret)| {
                let name = secret.name.clone();
                let granted = bot.settings.secret_grants.contains(&name);
                let title = div().child(name.clone()).child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr(
                            "Allow this bot to use this project secret during owner-approved runs.",
                        )),
                );
                div()
                    .id(("bot-secret", at))
                    .debug_selector(move || format!("bot-secret-{at}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .cursor_pointer()
                    .child(div().flex_1().min_w_0().child(title))
                    .child(switch(granted, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let name = name.clone();
                        this.set_of_bot(
                            |settings| {
                                if granted {
                                    settings.secret_grants.retain(|one| *one != name);
                                } else {
                                    settings.secret_grants.push(name);
                                }
                            },
                            cx,
                        );
                    }))
            })
            .collect()
    }

    /// The project the bot takes as its repository: one of the list, or none.
    fn bot_project_row(&self, bot: &Bot, cx: &Context<Self>) -> Div {
        let workbench = cx.weak_entity();
        let bound = bot.settings.project.clone();
        let projects: Vec<PathBuf> = self
            .picker_projects(bound.as_deref())
            .map(|project| project.repository.path.clone())
            .collect();
        let named = |path: &Path| {
            path.file_name()
                .map_or_default(|name| name.to_string_lossy().into_owned())
        };
        let shown = bound
            .as_deref()
            .map_or_else(|| tr("None (standalone)").to_owned(), named);
        let choose = gpui_kit::component::button::Button::new("bot-project")
            .debug_selector(|| "bot-project".to_owned())
            .label(shown)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let none = std::iter::once(None);
                let all = none.chain(projects.iter().cloned().map(Some));
                all.fold(menu, |menu, project| {
                    let workbench = workbench.clone();
                    let label = project
                        .as_deref()
                        .map_or_else(|| tr("None (standalone)").to_owned(), named);
                    let item = PopupMenuItem::new(label).checked(project == bound);
                    menu.item(item.on_click(move |_, _, cx| {
                        let project = project.clone();
                        let _ = workbench.update(cx, |this, cx| {
                            this.set_of_bot(
                                |settings| {
                                    // Secrets never carry over to another project.
                                    if settings.project != project {
                                        settings.secret_grants.clear();
                                    }
                                    settings.project = project;
                                },
                                cx,
                            );
                        });
                    }))
                })
            });
        div()
            .flex()
            .items_center()
            .justify_between()
            .min_h(px(30.))
            .px_2()
            .child(tr("Project"))
            .child(choose)
    }

    fn work_defaults(&self) -> WorkChoices {
        self.bots.shown().map_or_default(Bots::work_choices)
    }

    /// The bot's own answers to how bots work, each with a way back to the answer for all of them.
    fn work_rows(bot: &Bot, defaults: WorkChoices, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let work = bot.settings.work.over(defaults);
        let rows: [WorkRow; 2] = [
            (
                "bot-use-workers",
                "bot-use-workers-reset",
                "Use worker agents",
                bot.settings.work.use_workers,
                work.use_workers,
                |own, value| own.use_workers = value,
            ),
            (
                "bot-track-tasks",
                "bot-track-tasks-reset",
                "Track tasks and questions",
                bot.settings.work.track_tasks,
                work.track_tasks,
                |own, value| own.track_tasks = value,
            ),
        ];
        rows.into_iter()
            .map(|(id, reset_id, title, own, on, set)| {
                let reset = own.map(|_| {
                    div()
                        .id(reset_id)
                        .debug_selector(move || reset_id.to_owned())
                        .text_xs()
                        .underline()
                        .child(tr("Reset to default"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_of_bot(|settings| set(&mut settings.work, None), cx);
                        }))
                });
                let default = own.is_none().then(|| tr("Default").to_owned());
                row(id, tr(title), default, cx)
                    .debug_selector(move || id.to_owned())
                    .children(reset)
                    .child(switch(on, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_of_bot(|settings| set(&mut settings.work, Some(!on)), cx);
                    }))
            })
            .collect()
    }

    fn agent_page(&self, bot: &Bot, cx: &Context<Self>) -> Div {
        let mut at = 0;
        let agents =
            self.bot_launches().into_iter().flat_map(|launch| {
                let key = launch.key.clone().unwrap_or_default();
                let chosen = key == bot.settings.agent || launch.name == bot.settings.agent;
                // The models of the chosen one are offered under it.
                let offered = launch.id.filter(|_| chosen).map_or_default(models);
                let own = (!offered.is_empty()).then_some((None, tr("Default model")));
                let offered = own
                    .into_iter()
                    .chain(offered.iter().map(|m| (Some(m.id), m.name)));
                let name = launch.name.clone();
                let mut rows = Vec::new();
                let pick = |key: String, label: String, model: Option<&'static str>| {
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.choose_agent(&key, &label, model, window, cx);
                    })
                };
                let model = bot.settings.model.as_deref().filter(|_| chosen);
                rows.push(
                    choice(("bot-agent-choice", at), name.clone(), None, chosen, cx)
                        .on_click(pick(key.clone(), name.clone(), None)),
                );
                at += 1;
                rows.extend(offered.enumerate().map(|(index, (id, label))| {
                    choice(("bot-model", index), label, None, model == id, cx)
                        .ml_4()
                        .on_click(pick(key.clone(), name.clone(), id))
                }));
                let levels = (launch.id.filter(|_| chosen))
                    .map_or_default(|id| efforts(id, model.unwrap_or_default()));
                if !levels.is_empty() {
                    let kept = bot.settings.effort.as_deref();
                    let heading = div().ml_4().px_2().pt_1().text_xs();
                    rows.push(
                        heading
                            .id("bot-effort-heading")
                            .text_color(cx.theme().muted_foreground)
                            .child(tr("Effort")),
                    );
                    let own = std::iter::once((None, tr("Default")));
                    let levels = levels
                        .iter()
                        .map(|&level| (Some(level), effort_name(level)));
                    rows.extend(own.chain(levels).enumerate().map(|(at, (level, label))| {
                        choice(("bot-effort", at), label, None, kept == level, cx)
                            .ml_4()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_of_bot(
                                    |settings| settings.effort = level.map(str::to_owned),
                                    cx,
                                );
                            }))
                    }));
                }
                rows
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pt_2()
            .child(Self::crumb(bot, Some("Agent and model"), cx))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Applies to new chats and automations.")),
            )
            .child(div().flex().flex_col().children(agents.collect::<Vec<_>>()))
    }

    fn permissions_page(bot: &Bot, cx: &Context<Self>) -> Div {
        let choices = permission_choices(&bot.settings.agent).map(|(at, level, detail)| {
            let chosen = bot.settings.permissions == level;
            let name = permissions_name(level);
            choice(("bot-permission", at), name, Some(detail), chosen, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.set_of_bot(|settings| settings.permissions = level, cx);
                },
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pt_2()
            .child(Self::crumb(bot, Some("Permissions"), cx))
            .child(div().flex().flex_col().children(choices))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Applies to new chats and automations.")),
            )
    }
}
