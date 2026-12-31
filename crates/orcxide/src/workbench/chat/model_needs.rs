// The models that the installed command line is too old for, at the top of the list of models, are ported from Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/main/agent-cli-update/agent-cli-model-requirements.json
//   src/main/agent-cli-update/agent-cli-model-requirements.ts
//   src/shared/native-chat/input/session-options/native-chat-model-cli-update.ts
//   src/renderer/src/components/native-chat/session/options/controls/NativeChatModelCliUpdatePrompt.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Requires Claude 2.1.290+" over the models that an update of the command line would bring.

use std::cmp::Ordering;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::Fold;

use super::model_picker::{Model, matching};
use crate::agent_updates::{compare, product};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// The agent, the id, the name and the first version of its command line that runs the model.
const NEEDS: [(&str, &str, &str, &str); 7] = [
    ("claude", "claude-fable-5-2", "Fable 5.2", "2.1.290"),
    ("claude", "claude-opus-5-5", "Opus 5.5", "2.1.280"),
    ("codex", "gpt-6.3-astra", "GPT-6.3 Astra", "0.177.0"),
    ("codex", "gpt-6.2-sol", "GPT-6.2-Sol", "0.166.0"),
    ("codex", "gpt-6.2-astra", "GPT-6.2-Astra", "0.166.0"),
    ("codex", "gpt-6.1-terra", "GPT-6.1 Terra", "0.153.0"),
    ("codex", "gpt-6-luna", "GPT-6-Luna", "0.155.0"),
];

/// The models of `agent` that the version `installed` cannot run and `latest` can, which are not among `listed`
/// and match `query`; with them the version that runs all of them.
fn needed(
    agent: &str,
    (installed, latest): (&str, &str),
    listed: &[&str],
    query: &str,
) -> Option<(&'static str, Vec<&'static str>)> {
    let reachable: Vec<_> = NEEDS
        .iter()
        .filter(|(of, id, _, from)| {
            *of == agent
                && compare(installed, from) == Ordering::Less
                && compare(latest, from) != Ordering::Less
                && !listed.contains(id)
        })
        .collect();
    let models: Vec<Model> = reachable
        .iter()
        .map(|(_, id, name, _)| Model {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            about: None,
            fold: Fold::No,
        })
        .collect();
    let found: Vec<_> = matching(&models, query)
        .into_iter()
        .map(|at| reachable[at])
        .collect();
    let version = found.iter().map(|need| need.3);
    let version = version.max_by(|a, b| compare(a, b))?;
    Some((version, found.iter().map(|need| need.2).collect()))
}

/// Whether the command was copied, and what remembers that it was.
pub(super) type Copying = (bool, Rc<dyn Fn(&mut App)>);

/// What the list says about the command line of `agent`, when one of its models needs a newer one.
pub(super) fn section(
    agent: &'static str,
    workbench: &WeakEntity<Workbench>,
    (listed, query): (&[&str], &str),
    (copied, on_copy): Copying,
    cx: &App,
) -> Option<Div> {
    let (update, running, failed) = workbench.upgrade()?.read(cx).cli_behind(agent)?;
    let versions = (update.installed.as_str(), update.latest.as_str());
    let (version, names) = needed(agent, versions, listed, query)?;
    let heading = trf("Requires {} {}+", &[product(agent), version]);
    let action = |label: &'static str| {
        Button::new("model-cli-action")
            .debug_selector(|| "model-cli-action".to_owned())
            .outline()
            .xsmall()
            .label(tr(label))
    };
    let button = if update.runnable {
        let label = if failed {
            "Retry"
        } else if running {
            "Updating…"
        } else {
            "Update"
        };
        let workbench = workbench.clone();
        Some(action(label).disabled(running).on_click(move |_, _, cx| {
            let _ = workbench.update(cx, |this, cx| {
                this.update_agent_tools(&[agent], cx);
            });
        }))
    } else if update.is_address() {
        let address = update.command.clone();
        Some(action("Open").on_click(move |_, _, cx| cx.open_url(&address)))
    } else if update.message.is_none() {
        let command = update.command.clone();
        let label = if copied { "Copied" } else { "Copy" };
        Some(action(label).on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
            on_copy(cx);
        }))
    } else {
        None
    };
    let muted = cx.theme().muted_foreground;
    let message = update.message.clone().filter(|_| !update.runnable);
    Some(
        div()
            .debug_selector(move || format!("model-cli-{agent}"))
            .flex()
            .flex_col()
            .pb_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .min_h_7()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(div().flex_1().min_w_0().truncate().child(heading))
                    .children(button),
            )
            .children(
                message.map(|message| div().px_2().text_xs().text_color(muted).child(message)),
            )
            .children(names.into_iter().map(|name| {
                div()
                    .flex()
                    .items_center()
                    .h_8()
                    .px_2()
                    .text_sm()
                    .text_color(muted.opacity(0.65))
                    .child(name)
            })),
    )
}

#[cfg(test)]
mod tests {
    use super::needed;

    #[test]
    fn a_model_is_named_while_an_update_would_bring_it() {
        let listed = ["fable", "gpt-6-luna"];
        let claude = |versions, query| needed("claude", versions, &listed, query);
        assert_eq!(
            claude(("2.1.279", "2.1.300"), ""),
            Some(("2.1.290", vec!["Fable 5.2", "Opus 5.5"]))
        );
        assert_eq!(
            claude(("2.1.279", "2.1.285"), ""),
            Some(("2.1.280", vec!["Opus 5.5"]))
        );
        assert_eq!(
            claude(("2.1.279", "2.1.300"), "fable"),
            Some(("2.1.290", vec!["Fable 5.2"]))
        );
        assert_eq!(claude(("2.1.290", "2.1.300"), ""), None);
        // One that the agent lists needs no update.
        let codex = needed("codex", ("0.150.0", "0.156.0"), &listed, "");
        assert_eq!(codex, Some(("0.153.0", vec!["GPT-6.1 Terra"])));
    }
}
