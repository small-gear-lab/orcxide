// The pages of the bot templates and what a new bot shows it comes with follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/templates/BotTemplatesDialog.tsx
//   src/renderer/src/components/bots/templates/BotTemplatesToolbar.tsx
//   src/renderer/src/components/bots/templates/BotTemplateRow.tsx
//   src/renderer/src/components/bots/templates/BotTemplateDetail.tsx
//   src/renderer/src/components/bots/templates/BotTemplateComesWith.tsx
//   src/renderer/src/components/bots/templates/BotTemplatesEmpty.tsx
//   src/renderer/src/components/bots/NewBotTemplateParts.tsx
//   src/shared/bots/bot-template-view.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The bot templates to look through: a search, the kinds, and what each comes with.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    TEMPLATE_CATEGORIES, TEMPLATES, Template, TemplateMatch, connector_name, skill_line,
};

use super::Workbench;
use super::dialog::button;
use crate::i18n::{tr, trf};

/// The picture that a bot from `template` starts with.
pub(super) fn mascot(template: &Template) -> Img {
    let sky = orcxide_core::MASCOT_SKY;
    let svg = orcxide_core::outfitted_svg(template.mascot, sky, None).unwrap_or_default();
    img(Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        svg.into_bytes(),
    )))
}

/// The list of templates that is open.
pub(super) struct Browser {
    search: Entity<InputState>,
    /// The kind that is shown alone.
    category: Option<&'static str>,
    picked: Option<&'static str>,
    scroll: ScrollHandle,
}

fn category_label(category: &str) -> &'static str {
    match category {
        "coding" => tr("Coding"),
        "releases" => tr("Releases & CI"),
        "support" => tr("Support & triage"),
        "planning" => tr("Planning & docs"),
        "ops" => tr("Ops"),
        _ => tr("Personal assistant"),
    }
}

fn category_icon(category: Option<&str>) -> IconName {
    match category {
        None => IconName::LayoutGrid,
        Some("coding") => IconName::CodeXml,
        Some("releases") => IconName::Rocket,
        Some("support") => IconName::MessagesSquare,
        Some("planning") => IconName::FileText,
        Some("ops") => IconName::Wrench,
        Some(_) => IconName::UserRoundCheck,
    }
}

/// The templates that a search for `query` keeps, kind by kind.
fn found(query: &str, category: Option<&str>) -> Vec<(&'static Template, TemplateMatch)> {
    TEMPLATE_CATEGORIES
        .into_iter()
        .filter(|kind| category.is_none_or(|one| one == *kind))
        .flat_map(|kind| TEMPLATES.iter().filter(move |t| t.category == kind))
        .filter_map(|template| {
            let label = category_label(template.category);
            let shown = |text: &str| tr_text(text).to_owned();
            Some((template, template.matching(query, label, shown)?))
        })
        .collect()
}

/// A word of a template in the language of the window: the English words of the catalog are the keys.
pub(super) fn tr_text(text: &str) -> &str {
    crate::i18n::translated(text)
}

/// One thing a template comes with, as a row of its page.
fn part(
    icon: IconName,
    title: String,
    line: Option<&str>,
    state: Option<&'static str>,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .gap_2()
        .py_1p5()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(Icon::new(icon).size_3p5().text_color(muted))
        .child(
            div().flex_1().min_w_0().child(title).children(
                line.map(|line| div().text_xs().text_color(muted).child(line.to_owned())),
            ),
        )
        .children(state.map(|state| div().text_xs().text_color(muted).child(state)))
}

fn comes_with(template: &'static Template, cx: &App) -> Vec<Div> {
    let skills = template.skills.iter().map(|&skill| {
        let line = skill_line(skill).map(tr_text);
        part(
            IconName::BookOpen,
            tr_text(skill).to_owned(),
            line,
            None,
            cx,
        )
    });
    let schedules = template.schedules.iter().map(|schedule| {
        let title = tr_text(schedule.when).to_owned();
        let line = Some(tr_text(schedule.what));
        part(IconName::Clock, title, line, Some(tr("Off")), cx)
    });
    let events = template.events.iter().map(|event| {
        let (trigger, action) = Template::event_parts(event.name);
        let action = action.map(capitalized);
        let line = action.as_deref().map(tr_text);
        let state = Some(tr("First chat"));
        part(IconName::Zap, tr_text(trigger).to_owned(), line, state, cx)
    });
    let apps = template.connectors.iter().map(|&kind| {
        let name = connector_name(kind).to_owned();
        part(IconName::Plug, name, None, Some(tr("Not connected")), cx)
    });
    skills.chain(schedules).chain(events).chain(apps).collect()
}

/// `text` with a capital first letter.
fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters
        .next()
        .map_or_default(|first| first.to_uppercase().chain(letters).collect())
}

/// A chip of what a new bot comes with; its menu lists the parts.
fn chip(
    id: &'static str,
    icon: IconName,
    label: String,
    items: impl Fn(PopupMenu) -> PopupMenu + 'static,
) -> impl IntoElement {
    Button::new(id)
        .debug_selector(move || id.to_owned())
        .outline()
        .xsmall()
        .icon(icon)
        .label(label)
        .dropdown_menu(move |menu, _, _| items(menu.scrollable(true).max_h(px(320.))))
}

/// "1 skill", "2 skills".
fn counted(count: usize, one: &'static str, many: &'static str) -> String {
    trf(if count == 1 { one } else { many }, &[&count.to_string()])
}

/// A menu that only lists.
fn listed(menu: PopupMenu, rows: &[String]) -> PopupMenu {
    rows.iter().fold(menu, |menu, row| menu.label(row.clone()))
}

impl Workbench {
    /// Show the templates, with the search ready.
    pub(super) fn browse_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.field = None;
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search templates")));
        cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
            InputEvent::Change => {
                if let Some(browser) = &mut this.bots.browser {
                    browser.picked = None;
                    browser.scroll.set_offset(Point::default());
                    cx.notify();
                }
            }
            // Not while the dialog of a new bot is over the list.
            InputEvent::PressEnter { .. } if this.sidebar.field.is_none() => {
                if let Some(template) = this.picked_template(cx) {
                    this.use_template(template, window, cx);
                }
            }
            _ => {}
        })
        .detach();
        search.update(cx, |input, cx| input.focus(window, cx));
        self.bots.browser = Some(Browser {
            search,
            category: None,
            picked: None,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    pub(super) fn close_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bots.browser = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The search takes the keys again once the dialog of a new bot over it is gone.
    pub(super) fn focus_templates(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(browser) = &self.bots.browser else {
            return false;
        };
        browser
            .search
            .update(cx, |input, cx| input.focus(window, cx));
        true
    }

    fn template_query(&self, cx: &App) -> String {
        let typed = self.bots.browser.as_ref();
        typed.map_or_default(|browser| browser.search.read(cx).value().to_string())
    }

    fn templates_found(&self, cx: &App) -> Vec<(&'static Template, TemplateMatch)> {
        let category = self
            .bots
            .browser
            .as_ref()
            .and_then(|browser| browser.category);
        found(&self.template_query(cx), category)
    }

    /// The template whose page is shown.
    fn picked_template(&self, cx: &App) -> Option<&'static Template> {
        let picked = self.bots.browser.as_ref()?.picked;
        let shown = self.templates_found(cx);
        let chosen = shown.iter().find(|(t, _)| Some(t.id) == picked);
        chosen
            .or_else(|| shown.first())
            .map(|(template, _)| *template)
    }

    pub(super) fn pick_template(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Some(browser) = &mut self.bots.browser {
            browser.picked = Some(id);
            cx.notify();
        }
    }

    /// Go to the template above or below the one that is picked.
    fn step_template(&mut self, down: bool, cx: &mut Context<Self>) {
        let shown = self.templates_found(cx);
        let Some(picked) = self.picked_template(cx) else {
            return;
        };
        let at = shown
            .iter()
            .position(|(t, _)| t.id == picked.id)
            .unwrap_or(0);
        let next = if down { at + 1 } else { at.saturating_sub(1) };
        let next = next.min(shown.len() - 1);
        // The headings of the kinds are children of the list too.
        let mut kinds: Vec<&str> = shown[..=next].iter().map(|(t, _)| t.category).collect();
        kinds.dedup();
        let child = next + kinds.len();
        self.pick_template(shown[next].0.id, cx);
        if let Some(browser) = &self.bots.browser {
            browser.scroll.scroll_to_item(child);
        }
    }

    /// The dialog of a new bot, filled with what `template` proposes, over the list.
    pub(super) fn use_template(
        &mut self,
        template: &'static Template,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pick_template(template.id, cx);
        self.ask_new_bot(window, cx);
        self.choose_template(Some(template), window, cx);
    }

    /// A blank bot from the list; what was searched for is what it is for.
    fn blank_bot(&mut self, purpose: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_new_bot(window, cx);
        if let Some(input) = self.bots.purpose.clone() {
            input.update(cx, |input, cx| {
                input.set_value(purpose.to_owned(), window, cx);
            });
        }
    }

    fn template_row(
        template: &'static Template,
        kept: &TemplateMatch,
        current: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let id = template.id;
        let schedule = kept.schedule.map(|s| {
            let text = format!("{} · {}", tr_text(s.when), tr_text(s.what));
            div().text_xs().child(text)
        });
        let apps = kept.apps.then(|| {
            let names: Vec<&str> = template
                .connectors
                .iter()
                .map(|k| connector_name(k))
                .collect();
            div().text_xs().child(names.join(" · "))
        });
        div()
            .id(id)
            .debug_selector(move || format!("template-{id}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(current, |row| row.bg(cx.theme().secondary))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.pick_template(id, cx);
                if event.click_count() >= 2 {
                    this.use_template(template, window, cx);
                }
            }))
            .child(mascot(template).size_6().rounded_md().flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(tr(template.name)),
                            )
                            .children(template.needs_setup.map(|_| {
                                div().text_xs().text_color(muted).child(tr("Needs setup"))
                            })),
                    )
                    .child(div().text_xs().text_color(muted).child(tr(template.line)))
                    .children(schedule)
                    .children(apps),
            )
            .when(current, |row| {
                row.child(
                    button("template-use", tr("Use"), false, cx)
                        .debug_selector(|| "template-use".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.use_template(template, window, cx);
                        })),
                )
            })
            .into_any_element()
    }

    fn template_list(&self, picked: Option<&str>, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let shown = self.templates_found(cx);
        if shown.is_empty() {
            return self.no_template(cx);
        }
        let mut rows = Vec::new();
        let mut kind = "";
        for (template, kept) in &shown {
            if kind != template.category {
                kind = template.category;
                let heading = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .pt_2()
                    .text_xs()
                    .text_color(muted)
                    .child(Icon::new(category_icon(Some(kind))).size_3())
                    .child(category_label(kind));
                rows.push(heading.into_any_element());
            }
            let current = picked == Some(template.id);
            rows.push(Self::template_row(template, kept, current, cx));
        }
        let scroll = self.bots.browser.as_ref().map(|b| b.scroll.clone());
        div()
            .id("template-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .when_some(scroll, |list, scroll| list.track_scroll(&scroll))
            .children(rows)
            .into_any_element()
    }

    fn no_template(&self, cx: &Context<Self>) -> AnyElement {
        let typed = self.template_query(cx).trim().to_owned();
        let purpose = typed.clone();
        div()
            .debug_selector(|| "templates-none".to_owned())
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt_12()
            .child(trf("No templates match “{}”", &[&typed]))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr(
                        "Start a blank bot and tell it what it’s for in its first chat.",
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("blank-for", trf("Blank bot for “{}”", &[&typed]), false, cx)
                            .debug_selector(|| "blank-for".to_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.blank_bot(&purpose, window, cx);
                            })),
                    )
                    .child(
                        button("clear-template-search", tr("Clear search"), false, cx).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.clear_template_search(window, cx);
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn clear_template_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(browser) = &self.bots.browser else {
            return;
        };
        browser.search.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn category_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let chosen = self.bots.browser.as_ref().and_then(|b| b.category);
        let label = chosen.map_or_else(|| tr("All"), category_label);
        Button::new("template-category")
            .debug_selector(|| "template-category".to_owned())
            .outline()
            .small()
            .icon(category_icon(chosen))
            .label(label)
            .tooltip(tr("Filter by category"))
            .dropdown_menu(move |menu, _, _| {
                let all = std::iter::once(None).chain(TEMPLATE_CATEGORIES.map(Some));
                all.fold(menu, |menu, kind| {
                    let workbench = workbench.clone();
                    let label = kind.map_or_else(|| tr("All"), category_label);
                    let item = PopupMenuItem::new(label)
                        .icon(category_icon(kind))
                        .checked(kind == chosen)
                        .on_click(move |_, _, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                if let Some(browser) = &mut this.bots.browser {
                                    browser.category = kind;
                                    browser.picked = None;
                                    cx.notify();
                                }
                            });
                        });
                    menu.item(item)
                })
            })
    }

    fn template_page(template: &'static Template, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let title = |text: &'static str| {
            div()
                .pt_3()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(text)
        };
        let page = div()
            .flex()
            .flex_col()
            .child(mascot(template).size_12().rounded_lg())
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(template.name)),
            )
            .child(div().text_xs().text_color(muted).child(format!(
                "{} · {}",
                category_label(template.category),
                tr("by orcxide")
            )))
            .child(div().pt_2().child(tr(template.line)))
            .children(template.needs_setup.map(|need| {
                div()
                    .flex()
                    .flex_col()
                    .child(title(tr("Needs setup")))
                    .child(div().text_color(muted).child(tr_text(need)))
            }))
            .child(
                div()
                    .mt_3()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{} {}", tr(template.name), tr("in its chat"))),
                    )
                    .children(
                        template
                            .example
                            .map(|line| div().pt_1().child(tr_text(line))),
                    ),
            )
            .child(title(tr("What it does first")))
            .child(tr_text(template.first_chat))
            .child(title(tr("Comes with")))
            .child(div().text_xs().text_color(muted).child(tr(
                "Schedules start turned off. Automations and connectors are set up in its first chat, once you pick the repo or channel.",
            )))
            .children(comes_with(template, cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                div()
                    .id(("template-page", template.id.len()))
                    .debug_selector(move || format!("page-{}", template.id))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(page),
            )
            .child(
                button("use-template", tr("Use template…"), true, cx)
                    .debug_selector(|| "use-template".to_owned())
                    .flex()
                    .justify_center()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.use_template(template, window, cx);
                    })),
            )
    }

    fn templates_heading(cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Bot templates")),
            )
            .child(
                button("blank-bot", tr("Blank bot"), false, cx)
                    .debug_selector(|| "blank-bot".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.blank_bot("", window, cx))),
            )
            .child(
                Button::new("close-templates")
                    .debug_selector(|| "close-templates".to_owned())
                    .icon(IconName::X)
                    .ghost()
                    .small()
                    .tooltip(tr("Close"))
                    .on_click(cx.listener(|this, _, window, cx| this.close_templates(window, cx))),
            )
    }

    /// The templates over the window.
    pub(super) fn templates_view(&self, cx: &Context<Self>) -> Option<Div> {
        let browser = self.bots.browser.as_ref()?;
        let theme = cx.theme();
        let picked = self.picked_template(cx);
        let list = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div().flex_1().child(
                            Input::new(&browser.search)
                                .small()
                                .cleanable(true)
                                .prefix(Icon::new(IconName::Search).size_3p5()),
                        ),
                    )
                    .child(self.category_menu(cx)),
            )
            .child(self.template_list(picked.map(|t| t.id), cx));
        let page = picked.map(|template| {
            div()
                .flex()
                .flex_col()
                .w(relative(0.45))
                .min_h_0()
                .pl_4()
                .border_l_1()
                .border_color(theme.border)
                .child(Self::template_page(template, cx))
        });
        let card = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .w(px(960.))
            .max_w_full()
            .h(px(640.))
            .max_h_full()
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_lg()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    // The search goes first, then the list.
                    if this.template_query(cx).is_empty() {
                        this.close_templates(window, cx);
                    } else {
                        this.clear_template_search(window, cx);
                    }
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step_template(true, cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step_template(false, cx)))
            .child(Self::templates_heading(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_4()
                    .child(list)
                    .children(page),
            );
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .occlude()
                .bg(hsla(0., 0., 0., 0.4))
                .child(card),
        )
    }

    /// What the bot that is asked for comes with: a chip for each kind of part; skills can be left out there.
    pub(super) fn template_parts(&self, cx: &Context<Self>) -> Option<Div> {
        let template = self.bots.template?;
        let off = self.bots.skills_off.clone();
        let kept = template.skills.iter().filter(|s| !off.contains(s)).count();
        let count = template.skills.len();
        let skills = (count > 0).then(|| {
            let label = if kept < count {
                let shown = [kept.to_string(), count.to_string()];
                let key = if count == 1 {
                    "{}/{} skill"
                } else {
                    "{}/{} skills"
                };
                trf(key, &[&shown[0], &shown[1]])
            } else {
                counted(count, "{} skill", "{} skills")
            };
            let workbench = cx.weak_entity();
            chip("parts-skills", IconName::BookOpen, label, move |menu| {
                template.skills.iter().fold(menu, |menu, &skill| {
                    let workbench = workbench.clone();
                    let item = PopupMenuItem::new(tr_text(skill).to_owned())
                        .checked(!off.contains(&skill))
                        .on_click(move |_, _, cx| {
                            let _ = workbench.update(cx, |this, cx| this.keep_skill(skill, cx));
                        });
                    menu.item(item)
                })
            })
        });
        let events = (!template.events.is_empty()).then(|| {
            let rows: Vec<String> = template
                .events
                .iter()
                .map(|e| tr_text(Template::event_parts(e.name).0).to_owned())
                .collect();
            let label = counted(rows.len(), "{} automation", "{} automations");
            chip("parts-events", IconName::Zap, label, move |menu| {
                listed(menu, &rows)
            })
        });
        let schedules = (!template.schedules.is_empty()).then(|| {
            let rows: Vec<String> = template
                .schedules
                .iter()
                .map(|s| format!("{} — {}", tr_text(s.when), tr_text(s.what)))
                .collect();
            let count = counted(rows.len(), "{} schedule", "{} schedules");
            let label = format!("{} · {count}", tr("Off"));
            chip("parts-schedules", IconName::Clock, label, move |menu| {
                listed(menu, &rows)
            })
        });
        let apps = (!template.connectors.is_empty()).then(|| {
            let rows: Vec<String> = template
                .connectors
                .iter()
                .map(|kind| format!("{} — {}", connector_name(kind), tr("Set up in first chat")))
                .collect();
            let label = match template.connectors {
                [one] => trf("Needs {}", &[connector_name(one)]),
                many => trf("Needs {} apps", &[&many.len().to_string()]),
            };
            chip("parts-apps", IconName::Plug, label, move |menu| {
                listed(menu, &rows)
            })
        });
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(skills)
                .children(events)
                .children(schedules)
                .children(apps),
        )
    }

    /// Leave a skill of the template out of the new bot, or take it in again.
    pub(super) fn keep_skill(&mut self, skill: &'static str, cx: &mut Context<Self>) {
        let off = &mut self.bots.skills_off;
        if off.contains(&skill) {
            off.retain(|one| *one != skill);
        } else {
            off.push(skill);
        }
        cx.notify();
    }
}
