//! What Settings > Orchestration says under its settings: the skill, which agents have it, and how it is used. The
//! panel of a skill stands in other sections too.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b:
//! `src/renderer/src/components/settings/orchestration/OrchestrationPane.tsx`,
//! `OrchestrationSkillAgentCoverage.tsx` and
//! `src/renderer/src/components/orchestration/setup/orchestration-usage-examples.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::SkillRoots;

use super::Workbench;
use super::dialog::button;
use crate::cli::bundled::BUNDLED;
use crate::i18n::{tr, trf};

/// The title, the summary and the prompt that is copied. Only the prompt is for the agent, so it is not translated.
const EXAMPLES: [(&str, &str, &str); 5] = [
    (
        "Hand off an active task",
        "Move ownership to another agent with enough context to continue.",
        "Use /orcxide-cli. If the skill is missing, run \"orcxide skills get orcxide-cli\". Hand off this billing \
         settings task to the idle Claude agent. Include the goal, current context, and next steps. Report delivery, \
         then stop.",
    ),
    (
        "Hand off to another worktree",
        "Move work to an agent that is already running in a different branch.",
        "Use /orcxide-cli. If the skill is missing, run \"orcxide skills get orcxide-cli\". Hand off the cleanup to \
         the agent in the settings-polish worktree. Send the goal, files, and expected result. Report delivery, then \
         stop.",
    ),
    (
        "Run a phased workflow",
        "Use child agents one after another when each phase depends on the last.",
        "Use /orchestration to run this auth refactor in phases: plan, backend, UI, then tests. Start each child \
         agent after the previous phase is done.",
    ),
    (
        "Run independent work in parallel",
        "Split non-overlapping investigation or implementation tasks across child agents.",
        "Use /orchestration to split this auth refactor across parallel child agents: API contract, backend call \
         sites, UI flow, and test gaps.",
    ),
    (
        "Split a large change into smaller PRs",
        "Give each child agent its own worktree so parallel implementation stays reviewable.",
        "Use /orchestration to split this onboarding update into smaller PRs, each in its own child worktree: setup \
         state, settings UI, copy, and tests.",
    ),
];

/// Whether an agent finds the orchestration skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Has {
    Ready,
    Missing,
    /// It is there but cannot be read.
    NeedsAttention,
}

impl Has {
    const fn words(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Missing => "Missing",
            Self::NeedsAttention => "Needs attention",
        }
    }
}

/// What the agent `agent` finds: Claude Code reads its own folder, Codex its own and the shared one, the others the
/// shared one.
fn found(roots: &SkillRoots, skill: &str, agent: &str) -> Has {
    let folders: &[&Path] = match agent {
        "claude" => &[&roots.claude],
        "codex" => &[&roots.shared, &roots.codex],
        _ => &[&roots.shared],
    };
    let mut has = Has::Missing;
    for folder in folders {
        let file = folder.join(skill).join("SKILL.md");
        if std::fs::read_to_string(&file).is_ok() {
            return Has::Ready;
        }
        if file.symlink_metadata().is_ok() {
            has = Has::NeedsAttention;
        }
    }
    has
}

fn summary(have: usize, total: usize) -> String {
    let count = |n: usize| n.to_string();
    if total == 0 {
        tr("No agent CLIs detected on PATH. Install agents in Settings → Agents, then re-check.")
            .to_owned()
    } else if have == total && total == 1 {
        tr("All 1 detected agent has the skill.").to_owned()
    } else if have == total {
        trf("All {} detected agents have the skill.", &[&count(total)])
    } else if have == 0 {
        tr("Install the skill above, then re-check.").to_owned()
    } else {
        trf(
            "{} of {} detected agents have the skill.",
            &[&count(have), &count(total)],
        )
    }
}

/// Which agent has the skill and which does not.
fn coverage(has: &[(&str, String, Has)], cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let chips = has.iter().map(|(id, name, has)| {
        let (id, words) = ((*id).to_owned(), has.words());
        div()
            .debug_selector(move || format!("coverage-{id}-{words}"))
            .flex()
            .gap_1()
            .px_2()
            .rounded_full()
            .border_1()
            .border_color(cx.theme().border)
            .text_xs()
            .child(name.clone())
            .child(
                div()
                    .text_color(if *has == Has::Ready {
                        cx.theme().success
                    } else {
                        muted
                    })
                    .child(tr(words)),
            )
    });
    div().flex().flex_wrap().gap_2().children(chips)
}

fn copies(id: String, label: &'static str, text: String, cx: &App) -> Stateful<Div> {
    button(SharedString::from(id.clone()), tr(label), false, cx)
        .text_xs()
        .debug_selector(move || id)
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

impl Workbench {
    /// The skill and its coverage, and how to use it.
    pub(super) fn orchestration_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        vec![
            self.skill_panel(
                "orchestration",
                "orchestration",
                "Orchestration skill",
                "Enables agents to hand off context and coordinate work through orcxide.",
                cx,
            )
            .into_any_element(),
            Self::orchestration_examples(cx).into_any_element(),
        ]
    }

    /// A bundled skill: install it, and which agents have it. `key` names its buttons.
    pub(super) fn skill_panel(
        &self,
        key: &'static str,
        skill: &'static str,
        title: &'static str,
        said: &'static str,
        cx: &Context<Self>,
    ) -> Div {
        let install = format!("orcxide skills install --skill {skill}");
        let muted = cx.theme().muted_foreground;
        // The agents that are installed, each once, whatever its accounts.
        let agents: BTreeMap<&'static str, String> = self
            .launches()
            .into_iter()
            .filter_map(|launch| Some((launch.id?, launch.name)))
            .collect();
        let has: Vec<(&str, String, Has)> = self.skill_roots.as_ref().map_or_default(|roots| {
            agents
                .into_iter()
                .map(|(id, name)| (id, name, found(roots, skill, id)))
                .collect()
        });
        let ready = has.iter().filter(|(.., has)| *has == Has::Ready).count();
        let all_ready = !has.is_empty() && ready == has.len();
        let chips = (!all_ready).then(|| coverage(&has, cx));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .px_4()
            .py_3()
            .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
            .child(div().text_color(muted).child(tr(said)))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button(
                            SharedString::from(format!("{key}-install")),
                            tr("Install"),
                            true,
                            cx,
                        )
                        .text_xs()
                        .debug_selector(move || format!("{key}-install"))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                let skill: Vec<_> =
                                    BUNDLED.iter().filter(|s| s.name == skill).collect();
                                this.install_skills(&skill, window, cx);
                            },
                        )),
                    )
                    .child(copies(
                        format!("{key}-copy-command"),
                        "Copy install command",
                        install.clone(),
                        cx,
                    ))
                    // The files and the agents are read again each time this is drawn.
                    .child(
                        button(
                            SharedString::from(format!("{key}-recheck")),
                            tr("Re-check"),
                            false,
                            cx,
                        )
                        .text_xs()
                        .debug_selector(move || format!("{key}-recheck"))
                        .on_click(cx.listener(|_, _, _, cx| cx.notify())),
                    ),
            )
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .child(install),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Agent coverage")),
            )
            .child(div().text_color(muted).child(summary(ready, has.len())))
            .children(chips)
    }

    fn orchestration_examples(cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let examples = EXAMPLES
            .iter()
            .enumerate()
            .map(|(at, (title, said, prompt))| {
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
                            .child(div().text_color(muted).child(tr(said))),
                    )
                    .child(copies(
                        format!("orchestration-example-{at}"),
                        "Copy prompt",
                        (*prompt).to_owned(),
                        cx,
                    ))
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("How to use it")))
            .child(div().text_color(muted).child(tr(
                "Ask a coordinator to hand off worktrees or assign agents in sequence or in parallel.",
            )))
            .children(examples)
    }
}
