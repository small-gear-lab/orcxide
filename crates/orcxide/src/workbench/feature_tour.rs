// The tour is ported from Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/shared/feature-education/explore/feature-wall-workflows.ts, workbench-steps.ts, review-steps.ts,
//   agents-orchestration-steps.ts
//   src/renderer/src/components/feature-wall/FeatureWallModal.tsx, FeatureWallTourSurface.tsx,
//   tour/FeatureWallBody.tsx, tour/FeatureWallRail.tsx, tour/KeepAwakeCard.tsx,
//   completion/feature-wall-completion-progress.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Explore Orcxide": a tour of the workflows, each with a way to the screen it is about. Orca draws animated
//! pictures of them; here the screens of orcxide itself are opened in their place.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::dialog::button;
use super::settings::Section;
use super::{Overlay, Workbench};
use crate::config::KeepAwake;
use crate::i18n::tr;
use crate::integrations::Client;
use crate::layout::Direction;

/// A page of the tour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    Workspaces,
    Tasks,
    Statuses,
    Orchestration,
    Usage,
    Terminal,
    Editor,
    Browser,
    Notes,
    PrView,
    Ship,
}

/// The workflows of the rail: the id, the name, what it is for, and its pages.
const FLOWS: [(&str, &str, &str, &[Page]); 5] = [
    (
        "workspaces",
        "Workspaces",
        "Orcxide splits each task into an isolated workspace so agents can run in parallel.",
        &[Page::Workspaces],
    ),
    (
        "tasks",
        "Tasks",
        "Start work directly from GitHub or Linear.",
        &[Page::Tasks],
    ),
    (
        "agents-orchestration",
        "Agents",
        "Run several agents at once, track their progress, and let automation drive Orcxide when it helps.",
        &[Page::Statuses, Page::Orchestration, Page::Usage],
    ),
    (
        "workbench",
        "Workbench",
        "Bring your terminal setup into Orcxide, then split panes to keep servers, tests, logs, and agents running side by side.",
        &[Page::Terminal, Page::Editor, Page::Browser],
    ),
    (
        "review",
        "Code Review",
        "Review what changed, leave focused feedback, and send it back to the agent.",
        &[Page::Notes, Page::PrView, Page::Ship],
    ),
];

impl Page {
    fn all() -> impl Iterator<Item = Self> {
        FLOWS.iter().flat_map(|flow| flow.3.iter().copied())
    }

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Workspaces => "workspaces",
            Self::Tasks => "tasks",
            Self::Statuses => "statuses",
            Self::Orchestration => "orchestration",
            Self::Usage => "usage",
            Self::Terminal => "terminal",
            Self::Editor => "editor",
            Self::Browser => "browser",
            Self::Notes => "notes",
            Self::PrView => "pr-view",
            Self::Ship => "ship",
        }
    }

    fn flow(self) -> usize {
        FLOWS
            .iter()
            .position(|flow| flow.3.contains(&self))
            .unwrap_or(0)
    }

    /// The name in the rail, the heading and the sentence under it, for a page of a workflow with several.
    const fn step(self) -> Option<(&'static str, &'static str, &'static str)> {
        match self {
            Self::Workspaces | Self::Tasks => None,
            Self::Statuses => Some((
                "Visibility",
                "Agent Visibility",
                "Know which agents are working, waiting, live, or blocked.",
            )),
            Self::Orchestration => Some((
                "Orchestration",
                "Orchestration",
                "Enable agents to manage and coordinate Orcxide workspaces to execute larger tasks.",
            )),
            Self::Usage => Some((
                "Usage",
                "Usage",
                "Watch your usage and rate limits across every connected account, so you know when to switch.",
            )),
            Self::Terminal => Some((
                "Terminal",
                "Terminal",
                "Keep your agents, tests, and dev logs visible at once.",
            )),
            Self::Editor => Some((
                "Editor",
                "Editor",
                "Use our Notion-style markdown editor to write notes without leaving Orcxide.",
            )),
            Self::Browser => Some((
                "Browser",
                "Browser",
                "Run your app in Orcxide's browser, send selected UI elements to agents, and let your agents interact with your webpage.",
            )),
            Self::Notes => Some((
                "Notes",
                "Notes & diffs",
                "Send focused review notes to an agent.",
            )),
            Self::PrView => Some((
                "PR checks",
                "PR checks & comments",
                "See PR status in the Checks tab.",
            )),
            Self::Ship => Some((
                "Ship with AI",
                "Ship with AI",
                "Let AI prepare commit and PR drafts for you.",
            )),
        }
    }
}

impl Workbench {
    /// Open the tour, at its beginning.
    pub(super) fn show_feature_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guide.tour_page = Page::Workspaces;
        self.visit_page(Page::Workspaces);
        self.look_for_skills();
        self.check_integrations(window, cx);
        self.overlay = Some(Overlay::FeatureTour);
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    fn close_feature_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == Some(Overlay::FeatureTour) {
            self.overlay = None;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    fn visit_page(&mut self, page: Page) {
        self.remember_guidance(|kept| {
            kept.feature_tour.insert(page.id().to_owned());
        });
    }

    fn show_tour_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.guide.tour_page = page;
        self.visit_page(page);
        cx.notify();
    }

    /// The next page, or the end of the tour after the last.
    fn continue_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.guide.tour_page;
        match Page::all().skip_while(|&page| page != now).nth(1) {
            Some(next) => self.show_tour_page(next, cx),
            None => self.close_feature_tour(window, cx),
        }
    }

    /// Whether a page was seen and what it asks to set up is set up, as Orca ticks it off.
    pub(super) fn page_done(&self, page: Page) -> bool {
        let seen = self.guide.setup.kept.feature_tour.contains(page.id());
        seen && match page {
            Page::Tasks => self.task_source_connected() == Some(true),
            Page::Orchestration | Page::Browser => self.guide.setup.skills,
            Page::PrView => self.settings.integrations.github == Some(Client::Connected),
            Page::Ship => self.ai.config.enabled,
            _ => true,
        }
    }

    fn tour_mark(label: String, done: bool, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size_5()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().border)
            .text_xs()
            .when(done, |mark| {
                mark.bg(cx.theme().foreground)
                    .text_color(cx.theme().background)
            })
            .child(if done { "✓".to_owned() } else { label })
    }

    fn tour_rail(&self, cx: &Context<Self>) -> Stateful<Div> {
        let shown = self.guide.tour_page;
        let row = |id: SharedString, mark: Div, name: &'static str, on: bool, to: Page| {
            let selector = id.to_string();
            div()
                .id(id)
                .debug_selector(move || selector)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .when(on, |row| row.bg(cx.theme().accent))
                .child(mark)
                .child(div().min_w_0().truncate().child(tr(name)))
                .on_click(cx.listener(move |this, _, _, cx| this.show_tour_page(to, cx)))
        };
        let mut rows = Vec::new();
        for (at, &(id, name, _, pages)) in FLOWS.iter().enumerate() {
            let selected = shown.flow() == at;
            let done = pages.iter().all(|&page| self.page_done(page));
            let mark = Self::tour_mark((at + 1).to_string(), done, cx);
            let first = pages[0];
            rows.push(row(
                format!("tour-flow-{id}").into(),
                mark,
                name,
                selected && pages.len() == 1,
                first,
            ));
            if !selected {
                continue;
            }
            for (letter, &page) in ('a'..).zip(pages) {
                let Some((name, _, _)) = page.step() else {
                    continue;
                };
                let mark = Self::tour_mark(format!("{letter}."), self.page_done(page), cx);
                let id = format!("tour-page-{}", page.id()).into();
                rows.push(row(id, mark, name, page == shown, page).ml_6());
            }
        }
        div()
            .id("feature-tour-rail")
            .w(px(240.))
            .flex_none()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1()
            .overflow_y_scroll()
            .children(rows)
    }

    /// The button that leaves the tour for the screen a page is about.
    fn tour_try(page: Page, label: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        button("tour-try", tr(label), false, cx)
            .debug_selector(|| "tour-try".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_feature_tour(window, cx);
                this.try_page(page, window, cx);
            }))
    }

    fn try_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        match page {
            Page::Workspaces if self.sidebar.projects.is_empty() => {
                self.ask_repository(window, cx);
            }
            Page::Workspaces => self.new_worktree(window, cx),
            Page::Tasks => self.toggle_tasks(window, cx),
            Page::Terminal => self.split(Direction::Right, window, cx),
            Page::Editor => self.add_markdown(None, window, cx),
            Page::Browser => self.toggle_browser(window, cx),
            _ => {}
        }
    }

    /// The buttons of a page: what it asks to set up, and the way to the screen it is about.
    fn page_actions(&self, page: Page, cx: &Context<Self>) -> Div {
        let act = |id: &'static str, label: &'static str| {
            button(id, tr(label), false, cx).debug_selector(move || id.to_owned())
        };
        let settings = |id, label, section: Section| {
            act(id, label).on_click(cx.listener(move |this, _, window, cx| {
                this.open_settings_at(section, window, cx);
                if section == Section::Integrations {
                    this.check_integrations(window, cx);
                }
            }))
        };
        let skills = || {
            let label = if self.guide.setup.skills {
                "Installed"
            } else {
                "Install skills"
            };
            act("tour-skills", label).on_click(cx.listener(|this, _, window, cx| {
                this.install_bundled(window, cx);
                this.overlay_focus.focus(window, cx);
            }))
        };
        let actions = match page {
            Page::Workspaces => {
                let any = !self.sidebar.projects.is_empty();
                let label = if any { "Try it out" } else { "Add project" };
                vec![Self::tour_try(page, label, cx)]
            }
            Page::Tasks => vec![
                settings(
                    "tour-integrations",
                    "Connect integrations",
                    Section::Integrations,
                ),
                Self::tour_try(page, "Try it out", cx),
            ],
            Page::Statuses => {
                let on = self.notifications.keep_awake != KeepAwake::Off;
                let label = if on {
                    "Keep computer awake: on"
                } else {
                    "Keep computer awake: off"
                };
                vec![
                    act("tour-awake", label).on_click(cx.listener(move |this, _, window, cx| {
                        let value = if on { "off" } else { "auto" };
                        this.put_setting(
                            "notifications.keep_awake",
                            Some(value.into()),
                            window,
                            cx,
                        );
                        this.overlay_focus.focus(window, cx);
                    })),
                ]
            }
            Page::Orchestration => vec![skills()],
            Page::Usage => vec![settings(
                "tour-accounts",
                "View in settings",
                Section::Accounts,
            )],
            Page::Terminal | Page::Editor => vec![Self::tour_try(page, "Try it out", cx)],
            Page::Browser => vec![skills(), Self::tour_try(page, "Try it out", cx)],
            Page::Notes => Vec::new(),
            Page::PrView => vec![settings(
                "tour-integrations",
                "Connect integrations",
                Section::Integrations,
            )],
            Page::Ship => vec![settings(
                "tour-source-ai",
                "View in settings",
                Section::SourceControl,
            )],
        };
        div().flex().flex_wrap().gap_2().children(actions)
    }

    fn tour_page_view(&self, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let page = self.guide.tour_page;
        let (_, name, lede, _) = FLOWS[page.flow()];
        let heading = |text: &'static str| {
            div()
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr(text))
        };
        let step = page.step().map(|(_, subtitle, description)| {
            let optional = (page == Page::Usage).then(|| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(tr("Optional"))
            });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(subtitle)))
                        .children(optional),
                )
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(tr(description)),
                )
        });
        div()
            .id("feature-tour-page")
            .debug_selector(move || format!("feature-tour-page-{}", page.id()))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .pl_6()
            .border_l_1()
            .border_color(theme.border)
            .overflow_y_scroll()
            .child(heading(name))
            .child(div().text_color(theme.muted_foreground).child(tr(lede)))
            .children(step)
            .child(div().pt_3().child(self.page_actions(page, cx)))
    }

    fn tour_foot(&self, cx: &Context<Self>) -> Div {
        let last = Page::all().last() == Some(self.guide.tour_page);
        let label = if last { "Done" } else { "Continue" };
        let next = button("feature-tour-continue", tr(label), true, cx)
            .debug_selector(|| "feature-tour-continue".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.continue_tour(window, cx)));
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Reopen any time from Help > Explore Orcxide.")),
            )
            .child(next)
    }

    /// The tour, over the whole window.
    pub(super) fn feature_tour_view(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let close = button("feature-tour-close", tr("Close"), false, cx)
            .debug_selector(|| "feature-tour-close".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.close_feature_tour(window, cx)));
        let card = div()
            .id("feature-tour")
            .debug_selector(|| "feature-tour".to_owned())
            .track_focus(&self.overlay_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let flow = this.guide.tour_page.flow();
                let to = match key {
                    "escape" => {
                        cx.stop_propagation();
                        this.close_feature_tour(window, cx);
                        return;
                    }
                    "enter" if event.keystroke.modifiers.secondary(cx) => {
                        cx.stop_propagation();
                        this.continue_tour(window, cx);
                        return;
                    }
                    "up" => flow.checked_sub(1),
                    "down" => Some(flow + 1),
                    _ => return,
                };
                if let Some(&(_, _, _, pages)) = to.and_then(|at| FLOWS.get(at)) {
                    cx.stop_propagation();
                    this.show_tour_page(pages[0], cx);
                }
            }))
            .w_full()
            .max_w(px(960.))
            .h_full()
            .max_h(px(640.))
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Get to know Orcxide")),
                    )
                    .child(close),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(self.tour_rail(cx))
                    .child(self.tour_page_view(cx)),
            )
            .child(self.tour_foot(cx));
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
            .child(card)
    }
}
