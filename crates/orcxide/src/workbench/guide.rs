// The first start is ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/onboarding/OnboardingFlow.tsx, OnboardingFooter.tsx, OnboardingStepper.tsx,
//   onboarding-step-copy.ts, use-onboarding-flow-actions.ts, onboarding-flow-state.ts, AgentSurfaceStep.tsx,
//   AgentStep.tsx, YoloPermissionsControl.tsx, ThemeModeControl.tsx, IntegrationsStep.tsx, NotificationStep.tsx,
//   OnboardingSkipConfirmationDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The first start: where agents open, the default agent, the look, GitHub and notifications, one step at a time.
//! Each choice is written to the settings; the guide can be left and opened again from the help menu.

mod looks;
mod steps;

use crate::i18n::{tr, trf};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{AGENTS, Permissions, find_command};

use super::dialog::button;
use super::{Overlay, Workbench};
use crate::config::{Config, Surface, ThemeChoice};
use crate::terminal_view::TerminalView;

/// The steps, in the order of Orca.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Surface,
    Agent,
    Theme,
    Integrations,
    Notifications,
}

impl Step {
    const ALL: [Self; 5] = [
        Self::Surface,
        Self::Agent,
        Self::Theme,
        Self::Integrations,
        Self::Notifications,
    ];

    fn at(self) -> usize {
        Self::ALL.iter().position(|&step| step == self).unwrap_or(0)
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Surface => "How do you want to work with agents?",
            Self::Agent => "Pick your default agent",
            Self::Theme => "Make it feel like home",
            Self::Integrations => "Set up GitHub tasks",
            Self::Notifications => "Set up notifications",
        }
    }

    const fn subtitle(self, surface: Surface) -> &'static str {
        match self {
            Self::Surface => "Pick where new agents open.",
            Self::Agent => match surface {
                Surface::Chat => "New agents start with this one. Change it any time in Settings.",
                Surface::Terminal => {
                    "orcxide works with every CLI agent. Choose the one you'll reach for most."
                }
            },
            Self::Theme => "Change any time in Settings.",
            Self::Integrations => "Install the GitHub CLI to:",
            Self::Notifications => "orcxide will notify you when agents are done or need help.",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Surface => "Chat or Terminal",
            Self::Agent => "Default Agent",
            Self::Theme => "Appearance",
            Self::Integrations => "Integrations",
            Self::Notifications => "Notifications",
        }
    }
}

/// What `gh` says of the sign-in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum GitHubState {
    #[default]
    Checking,
    NotInstalled,
    SignInNeeded,
    Connected,
}

/// What `file` keeps: nothing when the guide is closed, or the step it was left at.
fn left_at(file: &Path) -> Option<Step> {
    match fs::read_to_string(file) {
        Ok(text) => {
            let at = text.strip_prefix("step:")?.trim().parse::<usize>().ok()?;
            Step::ALL.get(at).copied()
        }
        Err(_) => Some(Step::Surface),
    }
}

fn keep(file: Option<&Path>, text: &str) {
    if let Some(file) = file {
        // Without the mark the guide is only shown once more.
        let _ = file
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(file, text));
    }
}

#[derive(Default)]
pub(super) struct Guide {
    /// Where it is kept how far the guide was taken.
    kept: Option<PathBuf>,
    step: Option<Step>,
    surface: Surface,
    agent: Option<String>,
    /// Whether agents never ask, as the switch shows it, and whether it was flipped.
    yolo: (bool, bool),
    theme: ThemeChoice,
    /// The look the theme step found, which "Set up later" gives back.
    theme_before: Option<ThemeChoice>,
    pub(super) looks: looks::Extras,
    sound: Option<PathBuf>,
    /// `gh` was there when the guide opened, so that its step is left out.
    has_gh: bool,
    github: GitHubState,
    /// The terminal in which `gh auth login` runs.
    sign_in: Option<Entity<TerminalView>>,
    /// The other agents are listed too.
    all_agents: bool,
    asks_to_skip: bool,
    /// What is remembered and shown of the setup guide.
    pub(super) setup: super::setup_guide::Guidance,
    pub(super) tours: super::tours::Tours,
    pub(super) tips: super::tips::Tips,
    /// The page "Explore Orcxide" is on.
    pub(super) tour_page: super::feature_tour::Page,
}

impl Workbench {
    /// Show the guide, unless `kept` says that it was closed.
    pub fn welcome(&mut self, kept: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let step = left_at(&kept);
        let first = !kept.exists();
        self.guide.kept = Some(kept);
        self.offer_tours_to(first);
        if let Some(step) = step {
            self.open_guide(step, window, cx);
        }
    }

    /// The guide again, as the help menu opens it.
    pub(super) fn show_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_guide(Step::Surface, window, cx);
    }

    fn open_guide(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let config = self
            .settings_files()
            .and_then(|files| Config::load_from(Some(&files.user), &files.managed).ok())
            .unwrap_or_default();
        let detected = self.detected_agents();
        let agent = match config.agents.default.as_str() {
            "blank" => None,
            "" => detected.first().map(|&id| id.to_owned()),
            id => Some(id.to_owned()),
        };
        // Chat is what Orca recommends, until the step was once left.
        let surface = if self
            .guide
            .kept
            .as_deref()
            .is_some_and(|kept| !kept.exists())
        {
            Surface::Chat
        } else {
            config.agents.default_surface
        };
        self.guide = Guide {
            kept: self.guide.kept.take(),
            setup: std::mem::take(&mut self.guide.setup),
            tours: std::mem::take(&mut self.guide.tours),
            tips: std::mem::take(&mut self.guide.tips),
            step: Some(step),
            surface,
            agent,
            yolo: (
                matches!(
                    config.agents.permissions,
                    Permissions::Auto | Permissions::FullAccess
                ),
                false,
            ),
            theme: config.theme,
            looks: looks::Extras::found(&config),
            sound: config.notifications.sound,
            has_gh: self.gh().is_some(),
            ..Guide::default()
        };
        self.overlay = Some(Overlay::Guide);
        self.check_github(window, cx);
        self.enter_step(step, window, cx);
    }

    pub(super) fn search_path(&self) -> std::ffi::OsString {
        self.agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default()
    }

    fn gh(&self) -> Option<PathBuf> {
        find_command("gh", &self.search_path())
    }

    pub(super) fn detected_agents(&self) -> Vec<&'static str> {
        let search = self.search_path();
        AGENTS
            .iter()
            .filter(|agent| agent.installed(&search).is_some() && self.agents.enabled(agent.id))
            .map(|agent| agent.id)
            .collect()
    }

    /// Ask `gh`, away from the window, whether there is a sign-in.
    fn check_github(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(gh) = self.gh() else {
            self.guide.github = GitHubState::NotInstalled;
            return;
        };
        self.guide.github = GitHubState::Checking;
        let asked = cx.background_spawn(async move {
            Command::new(gh)
                .args(["auth", "status"])
                .stdin(Stdio::null())
                .output()
                .is_ok_and(|output| output.status.success())
        });
        cx.spawn_in(window, async move |this, cx| {
            let connected = asked.await;
            let _ = this.update(cx, |this, cx| {
                this.guide.github = if connected {
                    GitHubState::Connected
                } else {
                    GitHubState::SignInNeeded
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The steps that are gone through: the one of GitHub is left out where `gh` is installed.
    fn reachable(&self) -> Vec<Step> {
        Step::ALL
            .into_iter()
            .filter(|&step| !(self.guide.has_gh && step == Step::Integrations))
            .collect()
    }

    fn enter_step(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let reachable = self.reachable();
        // A step that is left out is passed forward.
        let step = reachable
            .iter()
            .copied()
            .find(|other| other.at() >= step.at())
            .unwrap_or(Step::Notifications);
        if step == Step::Theme {
            self.guide.theme_before.get_or_insert(self.guide.theme);
            let chosen = &self.guide.looks.chosen;
            self.guide
                .looks
                .before
                .get_or_insert_with(|| chosen.clone());
        } else {
            self.guide.theme_before = None;
            self.guide.looks.before = None;
        }
        self.guide.step = Some(step);
        self.guide.sign_in = None;
        self.guide.asks_to_skip = false;
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    /// Write what the visible step chose.
    fn keep_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = self.guide.step.unwrap_or(Step::Surface);
        if !matches!(step, Step::Surface | Step::Agent) {
            return;
        }
        let surface = match self.guide.surface {
            Surface::Chat => "chat",
            Surface::Terminal => "terminal",
        };
        self.put_setting("agents.default_surface", Some(surface.into()), window, cx);
        if step == Step::Agent {
            let agent = self.guide.agent.clone().unwrap_or_else(|| "blank".into());
            self.put_setting("agents.default", Some(agent.into()), window, cx);
            let (yolo, flipped) = self.guide.yolo;
            if flipped {
                let permissions = if yolo { "full-access" } else { "own" };
                self.put_setting("agents.permissions", Some(permissions.into()), window, cx);
            }
        }
        self.overlay_focus.focus(window, cx);
    }

    /// Continue: save the step and go on; after the last one the guide is done.
    pub(super) fn guide_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.guide.step else {
            return;
        };
        self.keep_choices(window, cx);
        let next = self.reachable().into_iter().find(|s| s.at() > step.at());
        if let Some(next) = next {
            keep(self.guide.kept.as_deref(), &format!("step:{}", next.at()));
            self.enter_step(next, window, cx);
        } else {
            let first = self.sidebar.projects.is_empty();
            self.close_guide(window, cx);
            if first {
                self.ask_repository(window, cx);
            }
        }
    }

    fn guide_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.guide.step else {
            return;
        };
        let before = self.reachable().into_iter().rfind(|s| s.at() < step.at());
        if let Some(before) = before {
            self.enter_step(before, window, cx);
        }
    }

    /// "Set up later": the rest is left as it is. A look that was only tried is given back.
    pub(super) fn set_up_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(before) = self.guide.theme_before
            && before != self.guide.theme
        {
            self.choose_look(before, window, cx);
        }
        if let Some(before) = self.guide.looks.before.clone() {
            self.wear_again(&before, window, cx);
        }
        self.keep_choices(window, cx);
        self.close_guide(window, cx);
    }

    fn close_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        keep(self.guide.kept.as_deref(), "");
        self.guide.step = None;
        self.guide.sign_in = None;
        self.overlay = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    fn choose_look(&mut self, theme: ThemeChoice, window: &mut Window, cx: &mut Context<Self>) {
        let name = match theme {
            ThemeChoice::System => "system",
            ThemeChoice::Dark => "dark",
            ThemeChoice::Light => "light",
        };
        self.guide.theme = theme;
        self.put_setting("theme", Some(name.into()), window, cx);
        self.overlay_focus.focus(window, cx);
    }

    fn choose_sound(window: &Window, cx: &Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let text = path.to_string_lossy().into_owned();
                this.guide.sound = Some(path);
                this.put_setting("notifications.sound", Some(text.into()), window, cx);
                this.change_setting("notifications.sound_id", Some("custom"), window, cx);
                this.overlay_focus.focus(window, cx);
            });
        })
        .detach();
    }

    /// Run `gh auth login` in a terminal of the guide.
    fn sign_in_to_github(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gh) = self.gh() else {
            return;
        };
        let options = orcxide_terminal::SpawnOptions {
            command: Some((
                gh.to_string_lossy().into_owned(),
                vec!["auth".into(), "login".into()],
            )),
            ..orcxide_terminal::SpawnOptions::default()
        };
        let (opened, _) = crate::backend::Backend::Local(None).spawn(options, None);
        let font = self.font.clone();
        let terminal = self.terminal.clone();
        self.guide.sign_in = Some(cx.new(|cx| {
            let mut view = TerminalView::new(opened, font.clone(), window, cx);
            view.configure(font, terminal, cx);
            view
        }));
        cx.notify();
    }

    fn guide_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The keys of the sign-in are its own.
        if !self.overlay_focus.is_focused(window) {
            return;
        }
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" => self.guide.asks_to_skip = !self.guide.asks_to_skip,
            "enter" if key.modifiers.control && !self.guide.asks_to_skip => {
                self.guide_continue(window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The progress: a bar for each step, which leads to it, and where one is.
    fn guide_progress(&self, step: Step, cx: &Context<Self>) -> Div {
        let reachable = self.reachable();
        let at = reachable.iter().position(|&s| s == step).unwrap_or(0);
        let total = reachable.len().to_string();
        let bars = reachable.into_iter().map(|other| {
            let color = if other == step {
                cx.theme().foreground
            } else if other.at() < step.at() {
                cx.theme().muted_foreground
            } else {
                cx.theme().border
            };
            div()
                .id(("guide-step", other.at()))
                .debug_selector(move || format!("guide-step-{}", other.at()))
                .py_2()
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tr(other.label())).build(window, cx)
                })
                .child(
                    div()
                        .h_1()
                        .w(px(if other == step { 40. } else { 24. }))
                        .rounded_full()
                        .bg(color),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.enter_step(other, window, cx);
                }))
        });
        div().flex().items_center().gap_2().children(bars).child(
            div()
                .ml_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(trf("{} of {}", &[&(at + 1).to_string(), &total])),
        )
    }

    fn guide_footer(&self, step: Step, cx: &Context<Self>) -> Div {
        let last = step == Step::Notifications;
        let primary = if last && self.sidebar.projects.is_empty() {
            tr("Add your first project")
        } else {
            tr("Continue")
        };
        let later = (!last).then(|| {
            button("guide-later", tr("Set up later"), false, cx)
                .debug_selector(|| "guide-later".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.set_up_later(window, cx)))
        });
        let back = (step != Step::Surface).then(|| {
            button("guide-back", tr("Back"), false, cx)
                .debug_selector(|| "guide-back".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.guide_back(window, cx)))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .pt_4()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().children(later))
            .child(
                div().flex().gap_2().children(back).child(
                    button("guide-next", primary, true, cx)
                        .debug_selector(|| "guide-next".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.guide_continue(window, cx);
                        })),
                ),
            )
    }

    fn skip_question(cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Skip onboarding?")),
            )
            .child(tr("It won't take long!"))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("guide-skip", tr("Skip"), false, cx)
                            .debug_selector(|| "guide-skip".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_guide(window, cx);
                            })),
                    )
                    .child(
                        button("guide-keep-going", tr("No, keep going"), true, cx)
                            .debug_selector(|| "guide-keep-going".to_owned())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.guide.asks_to_skip = false;
                                cx.notify();
                            })),
                    ),
            )
    }

    /// The guide, over the whole window.
    pub(super) fn guide_view(&self, cx: &Context<Self>) -> Div {
        let step = self.guide.step.unwrap_or(Step::Surface);
        let theme = cx.theme();
        let card = div()
            .id("guide")
            .debug_selector(|| "guide".to_owned())
            .track_focus(&self.overlay_focus)
            .on_key_down(cx.listener(Self::guide_key))
            .w_full()
            .max_w(px(760.))
            .h_full()
            .max_h(px(720.))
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
            // A click in the card is not one beside it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().child(self.guide_progress(step, cx)))
                    .child(Self::language_button(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_1()
                    .children((step == Step::Surface).then(|| {
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(tr("Welcome to orcxide"))
                    }))
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr(step.title())),
                    )
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(tr(step.subtitle(self.guide.surface))),
                    ),
            )
            .child(
                div()
                    .id("guide-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.guide_body(step, cx)),
            )
            .children(self.guide.asks_to_skip.then(|| Self::skip_question(cx)))
            .child(self.guide_footer(step, cx));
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
            .bg(hsla(0., 0., 0., 0.5))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.guide.asks_to_skip = true;
                    cx.notify();
                }),
            )
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::{Step, left_at};

    #[test]
    fn what_is_kept_says_where_the_guide_goes_on() {
        let file = std::env::temp_dir().join(format!("orcxide-left-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        assert_eq!(left_at(&file), Some(Step::Surface));
        std::fs::write(&file, "step:2").expect("write");
        assert_eq!(left_at(&file), Some(Step::Theme));
        // An empty mark, also that of earlier versions, is a guide that was closed.
        std::fs::write(&file, "").expect("write");
        assert_eq!(left_at(&file), None);
        let _ = std::fs::remove_file(&file);
    }
}
