// The status bar's count of agent CLI updates, their list, the cards that announce them and what is said of a
// failed one follow Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/status-bar/updates/AgentCliUpdateList.tsx
//   src/renderer/src/components/agent-cli-update/AgentCliUpdateCard.tsx
//   src/renderer/src/components/agent-cli-update/agent-cli-update-card-offer.ts
//   src/renderer/src/components/agent-cli-update/AgentCliAutoUpdateCard.tsx
//   src/renderer/src/components/agent-cli-update/AgentCliUpdateFailedDialog.tsx
//   src/main/agent-cli-update/agent-cli-schedule.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Telling that an agent's command line tool has a newer release, and installing it.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::settings::Section;
use crate::agent_updates::{self as tools, Checked, Failure, Fetch, Host, Kept, Mode, Update};
use crate::i18n::{tr, trf};

/// Before the first look, and between two looks.
const FIRST: Duration = Duration::from_secs(15);
const EVERY: Duration = Duration::from_hours(1);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Run {
    Queued,
    Running,
    Failed(Failure),
}

#[derive(Default)]
pub(super) struct AgentUpdates {
    /// What the setting says; empty when nothing was chosen.
    chosen: String,
    kept: Kept,
    file: Option<PathBuf>,
    /// The way releases are asked for; nothing is looked for without it.
    fetch: Option<Fetch>,
    /// Where the tools are looked for in place of the user's home, in a test.
    home: Option<PathBuf>,
    found: BTreeMap<&'static str, Update>,
    runs: BTreeMap<&'static str, Run>,
    /// The hourly look.
    looking: Option<Task<()>>,
    /// The list that opens from the status bar.
    list: bool,
    /// The failure that is read.
    failure: Option<&'static str>,
}

impl AgentUpdates {
    fn keep(&self) {
        let (Some(file), Ok(text)) = (&self.file, serde_json::to_string(&self.kept)) else {
            return;
        };
        if let Err(error) = fs::write(file, text) {
            eprintln!("orcxide: {}: {error}", file.display());
        }
    }

    fn mode(&self) -> Mode {
        tools::mode(&self.chosen, self.kept.default_on(super::now()))
    }

    /// The releases that are offered, as one line each.
    fn offers(&self) -> Vec<String> {
        let line = |update: &Update| format!("{} {}", update.agent, update.latest);
        self.found.values().map(line).collect()
    }

    /// Auto-update is the mode without having been chosen, and this was not answered.
    fn announces(&self) -> bool {
        self.fetch.is_some()
            && self.chosen.is_empty()
            && !self.kept.announced
            && self.kept.default_on(super::now())
    }

    /// The agents with a row, in the order of the catalog of products.
    fn rows(&self) -> Vec<&'static str> {
        let listed = |id: &&str| self.found.contains_key(id) || self.runs.contains_key(id);
        tools::PRODUCTS.iter().copied().filter(listed).collect()
    }

    fn startable(&self, agent: &str) -> bool {
        let busy = matches!(self.runs.get(agent), Some(Run::Queued | Run::Running));
        self.found.get(agent).is_some_and(|update| update.runnable) && !busy
    }
}

impl Workbench {
    /// Look for newer releases of the agents' tools through `fetch`, keeping what was said in `file`.
    pub fn start_agent_updates(&mut self, fetch: Fetch, file: PathBuf, cx: &Context<Self>) {
        let kept = fs::read_to_string(&file).ok();
        let kept = kept.and_then(|text| serde_json::from_str(&text).ok());
        self.updates.agents.kept = kept.unwrap_or_default();
        self.updates.agents.kept.start(super::now());
        self.updates.agents.file = Some(file);
        self.updates.agents.keep();
        self.updates.agents.fetch = Some(fetch);
        self.look_at_times(cx);
    }

    /// Follow the setting "Agent CLI updates".
    pub fn set_agent_updates(&mut self, chosen: &str, cx: &mut Context<Self>) {
        if self.updates.agents.chosen == chosen {
            return;
        }
        chosen.clone_into(&mut self.updates.agents.chosen);
        self.look_at_times(cx);
        cx.notify();
    }

    fn look_at_times(&mut self, cx: &Context<Self>) {
        if self.updates.agents.fetch.is_none() {
            return;
        }
        if self.updates.agents.chosen == "off" {
            let updates = &mut self.updates.agents;
            updates.looking = None;
            updates.found.clear();
            updates
                .runs
                .retain(|_, run| matches!(run, Run::Running | Run::Queued));
            updates.list = false;
            updates.failure = None;
            return;
        }
        self.updates.agents.looking = Some(cx.spawn(async move |this, cx| {
            let mut wait = FIRST;
            loop {
                cx.background_executor().timer(wait).await;
                wait = EVERY;
                let Ok(look) = this.update(cx, Self::look_for_agent_updates) else {
                    break;
                };
                look.await;
            }
        }));
    }

    fn tools_host(&self) -> Option<Host> {
        let fetch = self.updates.agents.fetch.clone()?;
        let home = self.updates.agents.home.clone();
        let home = home.or_else(|| std::env::var_os("HOME").map(PathBuf::from))?;
        Some(Host {
            search: self.agent_search_path(),
            home,
            fetch,
        })
    }

    /// Ask for each agent that is turned on and has no command of the user's own, which may be a wrapper.
    pub(super) fn look_for_agent_updates(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some(host) = self.tools_host() else {
            return Task::ready(());
        };
        if self.updates.agents.mode() == Mode::Off {
            return Task::ready(());
        }
        let agents: Vec<&'static str> = tools::PRODUCTS
            .iter()
            .copied()
            .filter(|id| {
                let own = self.agents.settings.get(*id);
                self.agents.enabled(id) && own.is_none_or(|own| own.command.is_none())
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let looks: Vec<_> = agents
                .iter()
                .map(|&agent| {
                    let host = host.clone();
                    cx.background_spawn(async move { (agent, tools::check(agent, &host)) })
                })
                .collect();
            let mut checked = Vec::new();
            for look in looks {
                checked.push(look.await);
            }
            let _ = this.update(cx, |this, cx| this.take_agent_checks(&agents, checked, cx));
        })
    }

    fn take_agent_checks(
        &mut self,
        asked: &[&'static str],
        checked: Vec<(&'static str, Checked)>,
        cx: &mut Context<Self>,
    ) {
        // The setting may have been turned off while the look was out.
        if self.updates.agents.mode() == Mode::Off {
            return;
        }
        let updates = &mut self.updates.agents;
        updates.found.retain(|agent, _| asked.contains(agent));
        for (agent, checked) in checked {
            match checked {
                Checked::Behind(update) => {
                    updates.found.insert(agent, update);
                }
                Checked::Current => {
                    updates.found.remove(agent);
                    // A failure from before is settled: the tool was fixed or updated elsewhere.
                    if matches!(updates.runs.get(agent), Some(Run::Failed(_))) {
                        updates.runs.remove(agent);
                    }
                }
                Checked::Unknown => {}
            }
        }
        self.update_agents_by_themselves(cx);
        cx.notify();
    }

    /// Whether an agent of this kind is open, so that its tool is not replaced under it.
    fn agent_is_open(&self, agent: &str) -> bool {
        let is = |named: Option<&str>| named.is_some_and(|n| n.split(':').next() == Some(agent));
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.into_iter().any(|tab| is(tab.agent.as_deref()))
            || self.panes.values().any(|pane| is(pane.recognised))
    }

    fn update_agents_by_themselves(&mut self, cx: &mut Context<Self>) {
        if self.updates.agents.mode() != Mode::Auto {
            return;
        }
        let Some(host) = self.tools_host() else {
            return;
        };
        let chosen = self.updates.agents.chosen == "auto";
        let due: Vec<&'static str> = self
            .updates
            .agents
            .found
            .values()
            .filter(|update| {
                let agent = update.agent;
                let own = self.agents.settings.get(agent);
                let variable = |name: &str| {
                    let own = own.and_then(|own| own.env.get(name).cloned());
                    own.or_else(|| std::env::var(name).ok())
                };
                self.updates.agents.startable(agent)
                    // One that failed is left for the user to retry.
                    && !self.updates.agents.runs.contains_key(agent)
                    && !self.agent_is_open(agent)
                    && tools::may_update_by_itself(update, &host, chosen, &variable)
            })
            .map(|update| update.agent)
            .collect();
        self.update_agent_tools(&due, cx);
    }

    /// Run the updates of `agents`, [`tools::AT_ONCE`] at a time.
    /// What is known of a newer command line of `agent`, with whether its update runs or has failed.
    pub(super) fn cli_behind(&self, agent: &str) -> Option<(&Update, bool, bool)> {
        let updates = &self.updates.agents;
        let run = updates.runs.get(agent);
        let running = matches!(run, Some(Run::Queued | Run::Running));
        let failed = matches!(run, Some(Run::Failed(_)));
        Some((updates.found.get(agent)?, running, failed))
    }

    pub(super) fn update_agent_tools(&mut self, agents: &[&'static str], cx: &mut Context<Self>) {
        for &agent in agents {
            if self.updates.agents.startable(agent) {
                self.updates.agents.runs.insert(agent, Run::Queued);
            }
        }
        self.start_queued_updates(cx);
        cx.notify();
    }

    fn start_queued_updates(&mut self, cx: &Context<Self>) {
        let Some(host) = self.tools_host() else {
            return;
        };
        let running =
            |runs: &BTreeMap<&str, Run>| runs.values().filter(|run| **run == Run::Running).count();
        while running(&self.updates.agents.runs) < tools::AT_ONCE {
            let queued = |(_, run): &(&&'static str, &Run)| **run == Run::Queued;
            let Some(agent) = self
                .updates
                .agents
                .runs
                .iter()
                .find(queued)
                .map(|(a, _)| *a)
            else {
                break;
            };
            self.updates.agents.runs.insert(agent, Run::Running);
            let host = host.clone();
            cx.spawn(async move |this, cx| {
                let outcome = cx
                    .background_spawn(async move { tools::update(agent, &host) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    match outcome {
                        Ok(()) => {
                            this.updates.agents.runs.remove(agent);
                            this.updates.agents.found.remove(agent);
                        }
                        Err(failure) => {
                            this.updates.agents.runs.insert(agent, Run::Failed(failure));
                        }
                    }
                    this.start_queued_updates(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn update_all_agent_tools(&mut self, cx: &mut Context<Self>) {
        let all = self.updates.agents.rows();
        self.update_agent_tools(&all, cx);
    }

    fn answer_auto_update(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.updates.agents.kept.announced = true;
        self.updates.agents.keep();
        let mode = if keep { "auto" } else { "remind" };
        self.put_setting("agents.cli_updates", Some(mode.into()), window, cx);
        // Without a settings file, as in a test, the window still does as answered.
        self.set_agent_updates(mode, cx);
        cx.notify();
    }

    fn close_updates_card(&mut self, cx: &mut Context<Self>) {
        let offers = self.updates.agents.offers();
        self.updates.agents.kept.close(offers, super::now());
        self.updates.agents.keep();
        cx.notify();
    }

    /// "N CLI updates" in the status bar, while there is something to say.
    pub(super) fn agent_updates_segment(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let updates = &self.updates.agents;
        let rows = updates.rows();
        if rows.is_empty() {
            return None;
        }
        let running = updates
            .runs
            .values()
            .any(|run| matches!(run, Run::Running | Run::Queued));
        let count = rows.len().to_string();
        let said = if running {
            tr("Updating CLIs").to_owned()
        } else {
            trf("{} CLI updates", &[&count])
        };
        let failed = updates
            .runs
            .values()
            .any(|run| matches!(run, Run::Failed(_)));
        Some(
            div()
                .id("status-cli-updates")
                .debug_selector(|| "status-cli-updates".to_owned())
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .when(failed, |d| d.text_color(cx.theme().danger))
                .child(Icon::new(IconName::Download).size_3())
                .child(said)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.updates.agents.list = !this.updates.agents.list;
                    cx.notify();
                })),
        )
    }

    fn update_line(&self, agent: &'static str, cx: &Context<Self>) -> Div {
        let updates = &self.updates.agents;
        let update = updates.found.get(agent);
        let run = updates.runs.get(agent);
        let at = tools::PRODUCTS.iter().position(|id| *id == agent);
        let at = at.unwrap_or_default();
        let marked = |name: &'static str, button: Button| {
            div()
                .debug_selector(move || format!("cli-{name}-{agent}"))
                .child(button)
        };
        let update_button = |label: &'static str| {
            let button = Button::new(("cli-update", at))
                .xsmall()
                .outline()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update_agent_tools(&[agent], cx);
                }));
            marked("update", button)
        };
        let version = update.map(|update| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{} → {}", update.installed, update.latest))
        });
        let mut line = div().flex().items_center().gap_2().child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(tools::product(agent)),
        );
        match run {
            Some(Run::Queued) => line = line.child(tr("Queued")),
            Some(Run::Running) => line = line.child(tr("Updating…")),
            Some(Run::Failed(_)) => {
                let failed = Button::new(("cli-failed", at))
                    .xsmall()
                    .danger()
                    .label(tr("Failed"))
                    .tooltip(tr("Show error details"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.updates.agents.failure = Some(agent);
                        cx.notify();
                    }));
                line = line.children(version).child(marked("failed", failed));
                if update.is_some_and(|u| u.message.is_none()) {
                    line = line.child(update_button(tr("Retry")));
                }
            }
            None => {
                line = line.children(version);
                match update {
                    Some(update) if update.runnable => {
                        line = line.child(update_button(tr("Update")));
                    }
                    Some(update) if update.is_address() => {
                        let address = update.command.clone();
                        let open = Button::new(("cli-open", at))
                            .xsmall()
                            .outline()
                            .label(tr("Open"))
                            .tooltip(tr("Open update instructions"))
                            .on_click(move |_, _, cx| cx.open_url(&address));
                        line = line.child(marked("open", open));
                    }
                    Some(update) if update.message.is_none() => {
                        let command = update.command.clone();
                        let copy = Button::new(("cli-copy", at))
                            .xsmall()
                            .outline()
                            .label(tr("Copy"))
                            .tooltip(command.clone())
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                            });
                        line = line.child(marked("copy", copy));
                    }
                    _ => {}
                }
            }
        }
        let message = update.and_then(|update| update.message.clone());
        div()
            .debug_selector(move || format!("cli-row-{agent}"))
            .flex()
            .flex_col()
            .py_1()
            .child(line)
            .children(
                message.map(|message| div().text_color(cx.theme().muted_foreground).child(message)),
            )
    }

    /// Every row and the button that starts all of them.
    fn update_lines(&self, cx: &Context<Self>) -> Div {
        let updates = &self.updates.agents;
        let rows = updates.rows();
        let startable = rows.iter().filter(|a| updates.startable(a)).count();
        let failed = rows
            .iter()
            .filter(|a| matches!(updates.runs.get(*a), Some(Run::Failed(_))))
            .count();
        let all = (startable > 1 || (failed > 0 && startable > 0)).then(|| {
            let label = if failed > 0 {
                trf("Retry failed ({})", &[&failed.to_string()])
            } else {
                trf("Update all ({})", &[&startable.to_string()])
            };
            let button = Button::new("cli-update-all")
                .xsmall()
                .primary()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if failed > 0 {
                        let failed: Vec<_> = this
                            .updates
                            .agents
                            .runs
                            .iter()
                            .filter(|(_, run)| matches!(run, Run::Failed(_)))
                            .map(|(agent, _)| *agent)
                            .collect();
                        this.update_agent_tools(&failed, cx);
                    } else {
                        this.update_all_agent_tools(cx);
                    }
                }));
            div()
                .flex()
                .justify_end()
                .debug_selector(|| "cli-update-all".to_owned())
                .child(button)
        });
        div()
            .flex()
            .flex_col()
            .children(rows.iter().map(|agent| self.update_line(agent, cx)))
            .children(all)
    }

    fn update_panel(name: &'static str, cx: &Context<Self>) -> Div {
        div()
            .debug_selector(move || name.to_owned())
            .absolute()
            .w(px(384.))
            .occlude()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .shadow_md()
    }

    fn updates_title(title: String, id: &'static str, close: Button) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().font_weight(FontWeight::BOLD).child(title))
            .child(div().debug_selector(move || id.to_owned()).child(close))
    }

    fn close_button(id: &'static str) -> Button {
        Button::new(id)
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .tooltip(tr("Close"))
    }

    /// The list that opens from the status bar, and the failure that is read.
    pub(super) fn agent_updates_popups(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut shown = Vec::new();
        let updates = &self.updates.agents;
        if updates.list && !updates.rows().is_empty() {
            let close =
                Self::close_button("cli-list-close").on_click(cx.listener(|this, _, _, cx| {
                    this.updates.agents.list = false;
                    cx.notify();
                }));
            let panel = Self::update_panel("cli-list", cx)
                .right_2()
                .bottom_7()
                .child(Self::updates_title(
                    tr("CLI updates").to_owned(),
                    "cli-list-close",
                    close,
                ))
                .child(self.update_lines(cx));
            shown.push(deferred(panel).with_priority(1).into_any_element());
        }
        let failed = updates
            .failure
            .and_then(|agent| match updates.runs.get(agent) {
                Some(Run::Failed(failure)) => Some((agent, failure.clone())),
                _ => None,
            });
        if let Some((agent, failure)) = failed {
            shown.push(self.failure_panel(agent, failure, cx).into_any_element());
        }
        shown
    }

    fn failure_panel(&self, agent: &'static str, failure: Failure, cx: &Context<Self>) -> Deferred {
        let product = tools::product(agent);
        let update = self.updates.agents.found.get(agent);
        let host = tr("This computer");
        let described = match (&failure.command, update) {
            (Some(command), Some(update)) => trf(
                "orcxide ran {} on {} to update your {} from {} to {}, and it failed.",
                &[command, host, product, &update.installed, &update.latest],
            ),
            _ => trf("orcxide couldn't update your {} on {}.", &[product, host]),
        };
        let output = if failure.output.is_empty() {
            tr("The command printed nothing.").to_owned()
        } else {
            failure.output
        };
        let shut = cx.listener(|this, _, _, cx| {
            this.updates.agents.failure = None;
            cx.notify();
        });
        let copied = output.clone();
        let copy = Button::new("cli-failure-copy")
            .small()
            .outline()
            .label(tr("Copy"))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            });
        let again = Button::new("cli-failure-retry")
            .small()
            .primary()
            .label(tr("Try again"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.updates.agents.failure = None;
                this.update_agent_tools(&[agent], cx);
            }));
        let panel = Self::update_panel("cli-failure", cx)
            .left(relative(0.5))
            .top(relative(0.15))
            .ml(px(-192.))
            .child(Self::updates_title(
                trf("Couldn't update {}", &[product]),
                "cli-failure-close",
                Self::close_button("cli-failure-close").on_click(shut),
            ))
            .child(described)
            .child(
                div()
                    .id("cli-failure-output")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .text_xs()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(output),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "cli-failure-copy".to_owned())
                            .child(copy),
                    )
                    .child(
                        div()
                            .debug_selector(|| "cli-failure-retry".to_owned())
                            .child(again),
                    ),
            );
        deferred(panel).with_priority(2)
    }

    /// The card that says that updates now install themselves, until it is answered; else the card that offers
    /// the releases it did not list before.
    pub(super) fn agent_update_card(&self, above: usize, cx: &Context<Self>) -> Option<Div> {
        let updates = &self.updates.agents;
        let bottom = px([40., 200., 360., 520.][above.min(3)]);
        if updates.announces() {
            let answer = |id: &'static str, label: &'static str, keep: bool| {
                let button = Button::new(id).small().label(label).on_click(cx.listener(
                    move |this, _, window, cx| this.answer_auto_update(keep, window, cx),
                ));
                div().debug_selector(move || id.to_owned()).child(button)
            };
            let close = Self::close_button("cli-auto-close").on_click(
                cx.listener(|this, _, window, cx| this.answer_auto_update(true, window, cx)),
            );
            let card = Self::update_panel("cli-auto-card", cx)
                .right_4()
                .bottom(bottom)
                .w(px(320.))
                .child(Self::updates_title(
                    tr("Get the latest models sooner").to_owned(),
                    "cli-auto-close",
                    close,
                ))
                .child(tr(
                    "orcxide installs agent updates where it can, or reminds you.",
                ))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(answer("cli-auto-keep", tr("Got it"), true))
                        .child(answer("cli-auto-off", tr("Turn off auto-update"), false)),
                );
            return Some(card);
        }
        if updates.list || !updates.kept.offers(&updates.offers(), super::now()) {
            return None;
        }
        let close = Self::close_button("cli-card-close")
            .on_click(cx.listener(|this, _, _, cx| this.close_updates_card(cx)));
        let settings = Button::new("cli-card-settings")
            .xsmall()
            .ghost()
            .label(tr("Settings"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_settings_at(Section::Agents, window, cx);
            }));
        Some(
            Self::update_panel("cli-card", cx)
                .right_4()
                .bottom(bottom)
                .child(Self::updates_title(
                    tr("Agent CLI updates").to_owned(),
                    "cli-card-close",
                    close,
                ))
                .child(self.update_lines(cx))
                .child(div().flex().child(settings)),
        )
    }

    /// Look in `home` with `fetch`, keeping nothing.
    #[cfg(test)]
    pub(in crate::workbench) fn look_for_updates_in(&mut self, home: PathBuf, fetch: Fetch) {
        self.agent_path = Some(home.join("bin").into_os_string());
        self.updates.agents.home = Some(home);
        self.updates.agents.fetch = Some(fetch);
    }
}
