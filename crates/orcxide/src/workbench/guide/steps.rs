// What each step of the first start shows is ported from Orca (https://github.com/stablyai/orca), commit
// f1b33602821c: src/renderer/src/components/onboarding/AgentSurfaceStep.tsx, AgentStep.tsx,
// YoloPermissionsControl.tsx, ThemeModeControl.tsx, IntegrationsStep.tsx and NotificationStep.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What each step shows.

use crate::i18n::{tr, trf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{AGENTS, Agent, find_command};

use super::{GitHubState, Step};
use crate::config::{Surface, ThemeChoice};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;
use crate::workbench::settings::switch;

/// The agents that have a chat view.
pub(in crate::workbench) const CHAT_AGENTS: [&str; 2] = ["claude", "codex"];

/// Those offered first when none is installed, in the order of Orca.
const FEATURED: [&str; 6] = ["claude", "codex", "copilot", "opencode", "gemini", "cursor"];

const CAPABILITIES: [&str; 4] = [
    "Start a workspace from any GitHub issue or pull request, prefilled with its title and context",
    "Browse GitHub issues and pull requests in the Tasks view without leaving orcxide",
    "See issue state, review status, and CI checks on every worktree",
    "Read, comment on, and merge pull requests without leaving orcxide",
];

/// A choice that is shown as a card: its name, what it is, and whether it is chosen.
fn choice(
    id: impl Into<ElementId>,
    selector: String,
    (name, said): (String, Option<&'static str>),
    chosen: bool,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(if chosen {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .when(chosen, |card| card.bg(cx.theme().secondary))
        .cursor_pointer()
        .child(div().font_weight(FontWeight::MEDIUM).child(name))
        .children(said.map(|said| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr(said))
        }))
}

impl Workbench {
    pub(super) fn guide_body(&self, step: Step, cx: &Context<Self>) -> Div {
        match step {
            Step::Surface => self.surface_step(cx),
            Step::Agent => self.agent_step(cx),
            Step::Theme => self.theme_step(cx),
            Step::Integrations => self.integrations_step(cx),
            Step::Notifications => self.notifications_step(cx),
        }
    }

    fn surface_step(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let option = |surface: Surface, name: &str, said: &'static str| {
            let selector = format!("guide-surface-{surface:?}");
            choice(
                SharedString::from(selector.clone()),
                selector,
                (name.to_owned(), Some(said)),
                self.guide.surface == surface,
                cx,
            )
            .flex_1()
            .min_w_0()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.guide.surface = surface;
                cx.notify();
            }))
        };
        let chat = format!("{} ({})", tr("Chat UI"), tr("Recommended"));
        let detected = self.detected_agents();
        let none_chats =
            !detected.is_empty() && !detected.iter().any(|id| CHAT_AGENTS.contains(id));
        let search = self.search_path();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        option(
                            Surface::Chat,
                            &chat,
                            "Agents reply in a chat, with rendered messages and diffs.",
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("Agents without chat support fall back to a terminal.")),
                        )
                        .children(none_chats.then(|| {
                            div()
                                .text_xs()
                                .text_color(cx.theme().warning)
                                .child(tr("None of your detected agents work in Chat UI."))
                        })),
                    )
                    .child(option(
                        Surface::Terminal,
                        tr("Terminal"),
                        "Each agent's own CLI, exactly as it ships. Works with every CLI agent.",
                    )),
            )
            .child(div().text_xs().text_color(muted).child(tr(
                "Not a permanent choice. Switch any time in Settings → General.",
            )))
            // Nothing else works without it, so it is said at once.
            .children(find_command("git", &search).is_none().then(|| {
                div().text_color(cx.theme().warning).child(format!(
                    "git: {} — {}",
                    tr("not found"),
                    tr("needed for repositories and worktrees")
                ))
            }))
    }

    fn agent_tiles(&self, agents: &[&'static Agent], cx: &Context<Self>) -> Div {
        let chat = self.guide.surface == Surface::Chat;
        let tiles = agents.iter().map(|&agent| {
            let id = agent.id;
            let detail = (chat && !CHAT_AGENTS.contains(&id)).then_some("Opens in a terminal");
            choice(
                SharedString::from(format!("guide-agent-{id}")),
                format!("guide-agent-{id}"),
                (agent.name.to_owned(), detail),
                self.guide.agent.as_deref() == Some(id),
                cx,
            )
            .w(px(220.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.guide.agent = Some(id.to_owned());
                cx.notify();
            }))
        });
        div().flex().flex_wrap().gap_2().children(tiles)
    }

    fn agent_step(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let installed = self.detected_agents();
        let enabled = AGENTS.iter().filter(|agent| self.agents.enabled(agent.id));
        let (mut first, mut rest): (Vec<&Agent>, Vec<&Agent>) = enabled.partition(|agent| {
            if installed.is_empty() {
                FEATURED.contains(&agent.id)
            } else {
                installed.contains(&agent.id)
            }
        });
        // A saved choice that is not installed stays in sight.
        if let Some(chosen) = &self.guide.agent
            && let Some(at) = rest.iter().position(|agent| agent.id == chosen)
        {
            first.push(rest.remove(at));
        }
        let heading = |text: &'static str| {
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(tr(text))
        };
        let more = if self.guide.all_agents {
            tr("Hide agents").to_owned()
        } else {
            trf("Show {} more agents →", &[&rest.len().to_string()])
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .children(installed.is_empty().then(|| {
                div().text_color(muted).child(tr(
                    "No agents detected on your PATH. Pick one to install later, or continue with a blank terminal.",
                ))
            }))
            .child(heading(if installed.is_empty() {
                "Popular agents"
            } else {
                "Detected on your system"
            }))
            .child(self.agent_tiles(&first, cx))
            .child(
                div()
                    .id("guide-more-agents")
                    .text_xs()
                    .text_color(muted)
                    .cursor_pointer()
                    .child(more)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.guide.all_agents = !this.guide.all_agents;
                        cx.notify();
                    })),
            )
            .when(self.guide.all_agents, |body| {
                body.child(heading("Not installed"))
                    .child(self.agent_tiles(&rest, cx))
            })
            .child(self.yolo_row(cx))
    }

    fn yolo_row(&self, cx: &Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let on = self.guide.yolo.0;
        let note = if on {
            "Individual agent permissions can override this switch."
        } else {
            "Off uses each agent’s own settings. Individual agent permissions can override this switch."
        };
        div()
            .id("guide-yolo")
            .debug_selector(|| "guide-yolo".to_owned())
            .flex()
            .items_center()
            .gap_4()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .child(div().font_weight(FontWeight::MEDIUM).child(tr("Yolo mode")))
                    .child(div().text_xs().text_color(muted).child(tr(
                        "Agents run commands and edit files without asking, and some also bypass their sandbox. Use only in projects you trust.",
                    )))
                    .child(div().text_xs().text_color(muted).child(tr(note))),
            )
            .child(switch(on, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.guide.yolo = (!on, true);
                cx.notify();
            }))
    }

    fn theme_step(&self, cx: &Context<Self>) -> Div {
        let modes = [
            (ThemeChoice::System, "System", "Match OS"),
            (ThemeChoice::Dark, "Dark", "Easy on the eyes"),
            (ThemeChoice::Light, "Light", "Bright & crisp"),
        ];
        let cards = modes.map(|(theme, name, hint)| {
            let selector = format!("guide-theme-{name}");
            choice(
                SharedString::from(selector.clone()),
                selector,
                (tr(name).to_owned(), Some(hint)),
                self.guide.theme == theme,
                cx,
            )
            .flex_1()
            .min_w_0()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.choose_look(theme, window, cx);
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().flex().gap_3().children(cards))
            .children(self.ghostty_row(cx))
            .child(self.gallery(cx))
    }

    fn integrations_step(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let state = self.guide.github;
        let said = match state {
            GitHubState::Connected => "Connected",
            GitHubState::NotInstalled => "CLI not installed",
            GitHubState::SignInNeeded => "Sign in needed",
            GitHubState::Checking => "Checking…",
        };
        let act = |id: &'static str, label: &'static str| {
            button(id, label, false, cx).debug_selector(move || id.to_owned())
        };
        let install = (state == GitHubState::NotInstalled).then(|| {
            act("guide-install-gh", tr("Install gh"))
                .on_click(|_, _, cx| cx.open_url("https://cli.github.com"))
        });
        let signing = self.guide.sign_in.is_some();
        let sign_in = (state == GitHubState::SignInNeeded).then(|| {
            let label = if signing {
                tr("Signing in")
            } else {
                tr("Sign in")
            };
            act("guide-sign-in", label).on_click(cx.listener(|this, _, window, cx| {
                if this.guide.sign_in.is_none() {
                    this.sign_in_to_github(window, cx);
                }
            }))
        });
        let again = (state != GitHubState::Connected).then(|| {
            act("guide-recheck", tr("Re-check")).on_click(cx.listener(|this, _, window, cx| {
                this.guide.has_gh = this.guide.has_gh && this.gh().is_some();
                this.check_github(window, cx);
                cx.notify();
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("GitHub — {}", tr(said))),
                            )
                            .child(
                                div()
                                    .text_color(muted)
                                    .child(tr("Pull requests, issues, and check status.")),
                            ),
                    )
                    .children(install)
                    .children(sign_in)
                    .children(again),
            )
            .children(self.guide.sign_in.clone().map(|view| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child(tr(
                        "Press Enter to run GitHub CLI auth. Re-check GitHub after the browser or device flow finishes.",
                    )))
                    .child(div().h(px(220.)).child(view))
            }))
            .children(
                CAPABILITIES
                    .iter()
                    .map(|&line| div().text_color(muted).child(format!("✓ {}", tr(line)))),
            )
            .child(div().pt_2().font_weight(FontWeight::MEDIUM).child(tr("More task sources")))
            .child(div().text_color(muted).child(tr(
                "Linear, GitLab, Bitbucket, Azure DevOps, Gitea, and Jira live in Settings > Integrations.",
            )))
    }

    fn notifications_step(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let file = self.guide.sound.as_ref();
        let choose = if file.is_some() {
            tr("Change custom file")
        } else {
            tr("Choose custom file")
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Choose a sound")),
            )
            .child(div().text_color(muted).child(tr(
                "Pick the alert orcxide plays after a desktop notification is delivered.",
            )))
            .children(file.map(|path| div().child(path.display().to_string())))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("guide-sound", choose, false, cx)
                            .debug_selector(|| "guide-sound".to_owned())
                            .on_click(cx.listener(|_, _, window, cx| {
                                Self::choose_sound(window, cx);
                            })),
                    )
                    .child(
                        button("guide-test", tr("Send test notification"), false, cx)
                            .debug_selector(|| "guide-test".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.send_test_notification(window, cx);
                            })),
                    ),
            )
    }
}
