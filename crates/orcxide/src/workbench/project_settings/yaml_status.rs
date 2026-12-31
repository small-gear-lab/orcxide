// The card that says why nothing is taken from `orca.yaml`, its words and the example follow Orca
// (https://github.com/stablyai/orca), commit 219953a35e:
//   src/renderer/src/components/settings/repository/hooks/RepositoryHooksYamlStatus.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is wrong with the `orca.yaml` of a project, with an example of one that is read.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{TOP_LEVEL_KEYS, YamlProblem};

use super::Workbench;
use crate::i18n::{tr, trf};

/// Orca's example, in a file of its own as it is not of the window's words.
const EXAMPLE: &str = include_str!("../../../resources/orca-yaml-example.yaml");

impl Workbench {
    pub(super) fn yaml_problem_card(problem: YamlProblem, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let said = match problem {
            YamlProblem::UnknownKeys => tr(
                "The file contains configuration keys that this version of orcxide does not recognize. You may need to update orcxide, or check the file for typos.",
            ),
            YamlProblem::Invalid => tr(
                "The core configuration file exists in the repo root, but orcxide could not parse the supported hook definitions yet.",
            ),
        };
        let fixes = (problem == YamlProblem::Invalid).then(|| {
            let keys: Vec<String> = TOP_LEVEL_KEYS.iter().map(|k| format!("`{k}`")).collect();
            let fixes = [
                tr("The file is present, but orcxide could not find valid `scripts` or `issueCommand` definitions.").to_owned(),
                tr("Check the indentation under `scripts:`. Hook keys should use two spaces, and command lines should use four.").to_owned(),
                trf("Supported top-level keys include {}. Put `setup` and `archive` under `scripts`.", &[&keys.join(", ")]),
                tr("Compare your file against the working template below and copy that shape if needed.").to_owned(),
            ];
            (div().flex().flex_col().gap_1().text_xs().text_color(muted))
                .children(fixes.map(|fix| div().child(fix)))
        });
        let copy = Button::new("copy-orca-yaml-template")
            .ghost()
            .xsmall()
            .label(tr("Copy"))
            .on_click(|_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(EXAMPLE.to_owned()));
            });
        let title = (div().flex().items_center().justify_between().gap_2())
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("Example orca.yaml template")),
            )
            .child(copy);
        div()
            .debug_selector(|| "orca-yaml-problem".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().warning)
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().warning)
                    .child(tr("`orca.yaml` could not be parsed")),
            )
            .child(div().text_xs().text_color(muted).child(said))
            .children(fixes)
            .child(title)
            .child(
                div()
                    .text_xs()
                    .font_family("monospace")
                    .text_color(muted)
                    .child(EXAMPLE),
            )
    }
}
