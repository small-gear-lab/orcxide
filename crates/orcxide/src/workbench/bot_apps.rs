// Ported from `src/renderer/src/components/bots/apps/BotAppsCatalog.tsx`, `BotAppsList.tsx`,
// `BotAppUrlStep.tsx` and `BotAppUrlVariableForm.tsx` of Orca (https://github.com/stablyai/orca), commit ff0a65441.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.

//! "Add apps" in the settings of a bot: its categories, a search, and the site or host of an app that has several.

use std::collections::BTreeMap;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::Bot;

use super::Workbench;
use super::bot_page::BotPage;
use crate::bot_apps::{APPS, App, CATEGORIES, Variable, host_of};
use crate::i18n::{tr, trf};
use crate::mcp::McpServer;
use crate::{bot_tool_paste, bot_tools};

/// The list of apps while it is open.
pub(super) struct Catalog {
    search: Entity<InputState>,
    /// The address of a self-managed instance.
    host: Entity<InputState>,
    /// The category that alone is shown.
    category: Option<&'static str>,
    /// The site that was picked for an app.
    sites: BTreeMap<&'static str, &'static str>,
    _typed: Subscription,
}

impl Workbench {
    fn toggle_apps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search apps")));
        let host = cx.new(|cx| InputState::new(window, cx).placeholder("gitlab.example.com"));
        let typed = cx.observe(&search, |_, _, cx| cx.notify());
        let Some(page) = self.page_mut() else {
            return;
        };
        page.extras.apps = match page.extras.apps {
            Some(_) => None,
            None => Some(Catalog {
                search,
                host,
                category: None,
                sites: BTreeMap::new(),
                _typed: typed,
            }),
        };
        cx.notify();
    }

    /// Give the bot the tool of `app`, at the site or host that was chosen.
    fn add_app(&mut self, app: &'static App, window: &Window, cx: &mut Context<Self>) {
        let Some((bot, page)) = self.page_here() else {
            return;
        };
        let bot = bot.clone();
        let Some(catalog) = &page.extras.apps else {
            return;
        };
        let value = match app.variable {
            Variable::None => Some(String::new()),
            Variable::Sites { .. } => Some(
                catalog
                    .sites
                    .get(app.id)
                    .map_or_default(|site| (*site).to_owned()),
            ),
            Variable::Host { .. } => host_of(&catalog.host.read(cx).value()),
        };
        let Some(value) = value else {
            let said = trf("Enter a host name, like {}.", &["gitlab.example.com"]);
            if let Some(page) = self.page_mut() {
                page.extras.said = Some(said);
            }
            cx.notify();
            return;
        };
        let taken = self.codex_taken();
        let added = bot_tool_paste::add(&bot.home, &app.url_at(&value), Some(app.id), &taken, true);
        let said = added.as_ref().err().cloned();
        let worked = added.is_ok();
        self.after_extras(&bot, added.map(|_| ()), cx);
        if worked && app.sign_in {
            self.find_sign_in(&bot, app.id, window, cx);
        }
        if let Some(page) = self.page_mut() {
            // Beside the list, where it is seen.
            if page.problem == said {
                page.problem = None;
            }
            page.extras.said = said;
        }
    }

    /// The tools of the bot, and what can be added to them.
    pub(super) fn tools_and_apps(bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Self::bot_tools_group(bot, page, cx))
            .child(Self::bot_apps_group(bot, page, cx))
    }

    /// The button that opens the list, and the list.
    fn bot_apps_group(bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let open = Button::new("add-apps")
            .label(trf("Add apps to {}", &[&bot.name]))
            .xsmall()
            .ghost()
            .debug_selector(|| "add-apps".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.toggle_apps(window, cx)));
        let group = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().child(open));
        let Some(catalog) = &page.extras.apps else {
            return group;
        };
        let chips = std::iter::once((None, "All"))
            .chain(
                CATEGORIES
                    .into_iter()
                    .filter(|(id, _)| APPS.iter().any(|app| app.category == *id))
                    .map(|(id, name)| (Some(id), name)),
            )
            .map(|(id, name)| {
                Button::new(SharedString::from(format!("apps-{}", id.unwrap_or("all"))))
                    .label(tr(name))
                    .xsmall()
                    .ghost()
                    .selected(catalog.category == id)
                    .debug_selector(move || format!("apps-{}", id.unwrap_or("all")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let apps = this.page_mut().and_then(|p| p.extras.apps.as_mut());
                        if let Some(apps) = apps {
                            apps.category = id;
                            cx.notify();
                        }
                    }))
            });
        let query = catalog.search.read(cx).value().to_string();
        let tools = bot_tools::read(&bot.home).unwrap_or_default();
        let rows: Vec<Div> = CATEGORIES
            .into_iter()
            .flat_map(|(id, _)| APPS.iter().filter(move |app| app.category == id))
            .filter(|app| {
                catalog.category.is_none_or(|id| id == app.category)
                    && app.matches(&query, tr(app.line))
            })
            .map(|app| {
                let tool = tools.iter().find(|tool| tool.name == app.id);
                Self::app_row(app, tool, catalog, cx)
            })
            .collect();
        let none = rows.is_empty().then(|| {
            let words = catalog.category.map_or_else(
                || trf("No app matches “{}”.", &[&query]),
                |id| {
                    let name = CATEGORIES.iter().find(|(other, _)| *other == id);
                    let name = name.map_or("", |(_, name)| tr(name));
                    trf("Nothing in {} matches “{}”.", &[name, &query])
                },
            );
            div().px_2().child(words)
        });
        let by_url = Button::new("add-by-url")
            .label(tr("Add by URL"))
            .xsmall()
            .ghost()
            .debug_selector(|| "add-by-url".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(page) = this.page_mut() {
                    let input = page.tool_input.clone();
                    input.update(cx, |input, cx| input.focus(window, cx));
                }
            }));
        group
            .child(Input::new(&catalog.search).small())
            .child(div().flex().flex_wrap().gap_1().children(chips))
            .children(rows)
            .children(none)
            .child(div().flex().child(by_url))
    }

    /// One app: what it does, its site or host when it has several, and the button that adds it. `tool` is the URL
    /// of the tool of the bot that has its name already.
    fn app_row(
        app: &'static App,
        tool: Option<&McpServer>,
        catalog: &Catalog,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let tag = tool
            .and_then(|tool| tool.url.as_deref())
            .and_then(|url| app.elsewhere(url));
        let title = tag.map_or_else(
            || app.name.to_owned(),
            |tag| format!("{} · {tag}", app.name),
        );
        let action = if tool.is_some() {
            div().text_xs().text_color(muted).child(tr("Added"))
        } else {
            div().child(
                Button::new(app.id)
                    .label(tr("Add"))
                    .xsmall()
                    .debug_selector(move || format!("app-add-{}", app.id))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.add_app(app, window, cx)),
                    ),
            )
        };
        let blank = match &app.variable {
            _ if tool.is_some() => None,
            Variable::None => None,
            Variable::Sites { label, sites } => {
                let picked = catalog.sites.get(app.id).copied();
                let choices = sites.iter().enumerate().map(|(at, &(name, place, value))| {
                    Button::new((app.id, at))
                        .label(format!("{name} · {}", tr(place)))
                        .xsmall()
                        .ghost()
                        .selected(picked.map_or(at == 0, |picked| picked == value))
                        .debug_selector(move || format!("app-site-{}-{name}", app.id))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let apps = this.page_mut().and_then(|p| p.extras.apps.as_mut());
                            if let Some(apps) = apps {
                                apps.sites.insert(app.id, value);
                                cx.notify();
                            }
                        }))
                });
                let choices = div().flex().flex_wrap().gap_1().children(choices);
                Some(div().child(div().text_xs().child(tr(label))).child(choices))
            }
            Variable::Host { label, hint, .. } => Some(
                div()
                    .child(div().text_xs().child(tr(label)))
                    .child(Input::new(&catalog.host).small())
                    .child(div().text_xs().text_color(muted).child(tr(hint))),
            ),
        };
        div()
            .flex()
            .flex_col()
            .px_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(title))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .child(tr(app.line)),
                            ),
                    )
                    .child(action),
            )
            .children(blank)
    }
}
