// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/settings/repository/source-control/RepositorySourceControlAiSection.tsx
//   src/renderer/src/components/settings/repository/source-control/RepositorySourceControlAiEnablement.tsx
//   src/renderer/src/components/settings/repository/source-control/RepositorySourceControlAiCustomCommand.tsx
//   src/renderer/src/components/settings/repository/source-control/RepositorySourceControlAiActionRows.tsx
//   src/renderer/src/components/settings/repository/source-control/RepositorySourceControlAiHostedReviewDefaults.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Source control AI" of the settings of one project. Each choice is kept as soon as it is made.

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::Input;
use gpui_kit::*;
use orcxide_core::source_ai::ActionId;

use crate::config::{ReviewOverrides, SourceControlConfig};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::quick::chip;

/// What creating a pull request can be given of its own.
#[derive(Clone, Copy)]
struct Default {
    key: &'static str,
    label: &'static str,
    own: fn(&ReviewOverrides) -> Option<bool>,
    general: fn(&SourceControlConfig) -> bool,
}

const DEFAULTS: [Default; 4] = [
    Default {
        key: "draft",
        label: "Draft by default",
        own: |own| own.draft,
        general: |general| general.draft,
    },
    Default {
        key: "use_template",
        label: "Use review template when available",
        own: |own| own.use_template,
        general: |general| general.use_template,
    },
    Default {
        key: "generate_on_open",
        label: "Generate details when opening Create PR",
        own: |own| own.generate_on_open,
        general: |general| general.generate_on_open,
    },
    Default {
        key: "open_after_create",
        label: "Open hosted review after creation",
        own: |own| own.open_after_create,
        general: |general| general.open_after_create,
    },
];

/// The key of the configuration for what `repository` has of its own.
fn at(repository: &Path, parts: &[&str]) -> Vec<String> {
    let path = repository.display().to_string();
    let mut key = vec!["source_control_ai", "repositories", &path];
    key.extend_from_slice(parts);
    key.into_iter().map(str::to_owned).collect()
}

/// Three chips of which one is chosen.
fn tri(
    id: &'static str,
    now: Option<bool>,
    said: [&'static str; 2],
    cx: &Context<Workbench>,
    picked: impl Fn(&mut Workbench, Option<bool>, &mut Window, &mut Context<Workbench>)
    + Clone
    + 'static,
) -> Div {
    let choices = [
        ("inherit", "Use global", None),
        ("on", said[0], Some(true)),
        ("off", said[1], Some(false)),
    ];
    div()
        .flex()
        .gap_1()
        .children(
            choices
                .into_iter()
                .enumerate()
                .map(|(at, (name, label, value))| {
                    let picked = picked.clone();
                    chip((id, at), tr(label).into(), now == value, cx)
                        .debug_selector(move || format!("{id}-{name}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            picked(this, value, window, cx);
                        }))
                }),
        )
}

impl Workbench {
    /// The defaults of a pull request that is created in the repository that holds `directory`.
    pub(in crate::workbench) fn review_defaults(
        &self,
        directory: Option<&Path>,
    ) -> SourceControlConfig {
        let repository = directory.and_then(|directory| self.sidebar.repository_holding(directory));
        self.ai
            .config
            .review_defaults(&self.prefs.source_control, repository.as_deref())
    }

    fn keep_own(
        &mut self,
        key: Vec<String>,
        value: Option<toml_edit::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.write_settings_at(vec![(key, value)], window, cx);
        cx.notify();
    }

    /// Ask before what the repository has of its own, named by `lost`, is removed for that of all.
    fn use_global(
        &mut self,
        repository: PathBuf,
        lost: String,
        key: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.keep_own(key.clone(), None, window, cx);
            let fields = this.recipe_fields(Some(&repository), window, cx);
            this.keep_recipe_fields(fields);
        };
        let choice = Choice::new("use-global", "Use global", true, run);
        let ticket = self.next_id();
        let title = tr("Use global").to_owned();
        let asked = Confirmation::new(title, vec![Line::Text(lost)], vec![choice], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    pub(super) fn source_control_ai_card(&self, repository: &Path, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let own = self.ai.config.repositories.get(repository);
        let titled = |title: SharedString, said: SharedString| {
            div()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().text_xs().text_color(muted).child(said))
        };
        let state = |on: bool| tr(if on { "On" } else { "Off" });
        let path = repository.to_path_buf();
        let enabled = tri(
            "source-ai",
            own.and_then(|own| own.enabled),
            ["Show", "Hide"],
            cx,
            move |this, value, window, cx| {
                this.keep_own(at(&path, &["enabled"]), value.map(Into::into), window, cx);
            },
        );
        let global = tr(if self.ai.config.enabled {
            "Show"
        } else {
            "Hide"
        });
        let defaults = DEFAULTS.map(|one| {
            let now = own.and_then(|own| (one.own)(&own.hosted_review));
            let path = repository.to_path_buf();
            let inherited = state((one.general)(&self.prefs.source_control));
            let chips = tri(
                one.key,
                now,
                ["On", "Off"],
                cx,
                move |this, value, window, cx| {
                    let key = at(&path, &["hosted_review", one.key]);
                    this.keep_own(key, value.map(Into::into), window, cx);
                },
            );
            titled(
                tr(one.label).into(),
                trf("Global default is {}.", &[inherited]).into(),
            )
            .child(chips)
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Source control AI")),
            )
            .child(
                titled(
                    tr("Show Source Control AI actions").into(),
                    trf(
                        "Show AI buttons for this repository. Other features use their own settings. Global default is {}.",
                        &[global],
                    )
                    .into(),
                )
                .child(enabled),
            )
            .child(self.own_command_rows(repository, cx))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Action recipes")),
            )
            .children(self.own_recipe_rows(repository, cx))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Hosted-review creation defaults")),
            )
            .children(defaults)
    }

    fn own_command_rows(&self, repository: &Path, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let own = self.ai.config.repositories.get(repository);
        let command = own.and_then(|own| own.custom_command.clone());
        let has = command.is_some();
        let path = repository.to_path_buf();
        let global = chip(
            ("own-command-inherit", 0),
            tr("Use global").into(),
            !has,
            cx,
        )
        .debug_selector(|| "own-command-inherit".to_owned())
        .on_click(cx.listener(move |this, _, window, cx| {
            let Some(command) = command.clone() else {
                return;
            };
            let lost = trf("The command of this project is removed: {}", &[&command]);
            let key = at(&path, &["custom_command"]);
            this.use_global(path.clone(), lost, key, window, cx);
        }));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Custom command")),
            )
            .child(div().text_xs().text_color(muted).child(tr(
                "Repo fallback for text actions that select Custom command.",
            )))
            .child(
                div().flex().gap_1().child(global).child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("Repository command")),
                ),
            )
            .children(self.custom_command_field().map(Input::new))
    }

    fn own_recipe_rows(&self, repository: &Path, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let rows = self.repository_recipes(cx).into_iter().enumerate();
        rows.map(|(row, (action, customized, fields))| {
            let saved = self
                .ai
                .config
                .repositories
                .get(repository)
                .is_some_and(|own| own.actions.contains_key(action.key()));
            let path = repository.to_path_buf();
            let global = chip(
                ("own-recipe-inherit", row),
                tr("Use global").into(),
                !customized,
                cx,
            )
            .debug_selector(move || format!("own-recipe-inherit-{row}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.leave_recipe(path.clone(), action, saved, window, cx);
            }));
            let own = chip(("own-recipe", row), tr("Customize").into(), customized, cx)
                .debug_selector(move || format!("own-recipe-{row}"))
                .on_click(cx.listener(move |this, _, _, cx| this.customize_recipe(action, cx)));
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div().child(tr(action.label())).child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(tr(action.description())),
                            ),
                        )
                        .child(div().flex().flex_none().gap_1().child(global).child(own)),
                )
                .children(fields)
                .into_any_element()
        })
        .collect()
    }

    /// "Use global" for one action: what was saved for the repository is asked about first.
    fn leave_recipe(
        &mut self,
        repository: PathBuf,
        action: ActionId,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if saved {
            let lost = trf(
                "The recipe that this project has for “{}” is removed.",
                &[tr(action.label())],
            );
            let key = at(&repository, &["actions", action.key()]);
            self.use_global(repository, lost, key, window, cx);
        } else {
            let fields = self.recipe_fields(Some(&repository), window, cx);
            self.keep_recipe_fields(fields);
            cx.notify();
        }
    }
}
