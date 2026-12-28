// The card that offers a setup script to a project without one, its review dialog and their words follow Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/sidebar/setup-script-prompts/SetupScriptPromptCard{,Shell,Views}.tsx
//   src/renderer/src/components/sidebar/setup-script-prompts/SetupScript{ReviewDialog,PromptToast}.tsx
//   src/renderer/src/components/sidebar/setup-script-prompts/setup-script-prompt-render-state.ts
//   src/renderer/src/runtime/repo-hooks/setup-script-prompt.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Add a setup script": shown at the foot of the sidebar once the project of the shown workspace has a second
//! worktree and nothing that would set one up. Nothing is saved before the user saw it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::*;
use orcxide_core::{Project, RepositoryConfig, SetupCandidate, setup_candidates};

use super::Workbench;
use super::dialog::button;
use super::sidebar::small;
use crate::backend::Change;
use crate::i18n::{tr, trf};

pub(super) enum Found {
    /// The `orca.yaml` could not be read.
    Unreadable,
    Offer(Option<SetupCandidate>),
}

#[derive(Default)]
pub(super) struct SetupPrompt {
    found: BTreeMap<PathBuf, Found>,
    /// The guessed command of each repository as the user may have changed it, and the guess.
    drafts: BTreeMap<PathBuf, (String, Entity<TextareaState>)>,
    /// Whose script the dialog shows.
    review: Option<(PathBuf, FocusHandle)>,
    /// Save was pressed on an empty command.
    attempted: bool,
    /// What was just saved, while that is said: whether it was the guess.
    saved: Option<(PathBuf, bool)>,
}

/// What to offer each project that could use a setup script. Reads the primary checkouts.
pub(super) fn inspect(projects: &[Project]) -> BTreeMap<PathBuf, Found> {
    projects
        .iter()
        .filter(|project| {
            let settings = &project.repository.settings;
            !project.repository.folder
                && settings.setup.is_none()
                && !settings.setup_prompt_dismissed
                && project.worktrees.len() > 1
        })
        .filter_map(|project| {
            let primary = &project.repository.path;
            let found = match RepositoryConfig::load(primary) {
                Ok(config) if config.setup.is_some() => return None,
                Ok(_) => Found::Offer(setup_candidates(primary).into_iter().next()),
                Err(_) => Found::Unreadable,
            };
            Some((primary.clone(), found))
        })
        .collect()
}

/// The files a script was found in, as the card names them.
fn provenance(candidate: &SetupCandidate) -> String {
    let lock = candidate.files.iter().find(|file| *file != "package.json");
    match (&candidate.files[..], lock) {
        (_, Some(lock)) if candidate.guessed => lock.clone(),
        ([only], _) => only.clone(),
        ([first, second], _) => trf("{} and {}", &[first, second]),
        ([first, rest @ ..], _) => trf("{} +{} more", &[first, &rest.len().to_string()]),
        ([], _) => String::new(),
    }
}

/// One script, all of it.
fn block(heading: &'static str, script: &str, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().font_weight(FontWeight::MEDIUM).child(heading))
        .child(
            div()
                .p_2()
                .rounded_md()
                .bg(cx.theme().secondary)
                .font_family(cx.theme().mono_font_family.clone())
                .text_xs()
                .children(script.lines().map(|line| div().child(line.to_owned()))),
        )
}

fn not_imported(fields: &[String], cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(tr("Not imported")),
        )
        .child(div().text_color(cx.theme().muted_foreground).child(tr(
            "These settings have no orcxide equivalent and won't be saved.",
        )))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(fields.iter().map(|field| {
                    div()
                        .px_1()
                        .rounded_sm()
                        .bg(cx.theme().secondary)
                        .child(field.clone())
                })),
        )
}

impl Workbench {
    pub(super) fn found_setups(
        &mut self,
        found: BTreeMap<PathBuf, Found>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = &mut self.sidebar.setup;
        for (repository, found) in &found {
            let Found::Offer(Some(candidate)) = found else {
                continue;
            };
            let same = prompt.drafts.get(repository);
            if candidate.guessed && same.is_none_or(|(guess, _)| *guess != candidate.setup) {
                let guess = candidate.setup.clone();
                let draft = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, 4)
                        .default_value(guess.clone())
                });
                prompt.drafts.insert(repository.clone(), (guess, draft));
            }
        }
        prompt.found = found;
    }

    fn dismiss_setup_prompt(&mut self, repository: &Path, window: &Window, cx: &mut Context<Self>) {
        self.sidebar.setup.found.remove(repository);
        let Some(project) = self.project_at(repository) else {
            return;
        };
        let mut settings = project.repository.settings.clone();
        settings.setup_prompt_dismissed = true;
        let change = Change::Configure {
            repository: repository.to_owned(),
            name: project.repository.name.clone(),
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    /// Keep what is offered for `repository` as its local setup script.
    fn save_setup(&mut self, repository: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Found::Offer(Some(candidate))) = self.sidebar.setup.found.get(repository) else {
            return;
        };
        let candidate = candidate.clone();
        let draft = self.sidebar.setup.drafts.get(repository);
        let setup = match draft.filter(|_| candidate.guessed) {
            Some((_, draft)) => draft.read(cx).value().trim().to_owned(),
            None => candidate.setup.clone(),
        };
        if setup.is_empty() {
            self.sidebar.setup.attempted = true;
            cx.notify();
            return;
        }
        let Some(project) = self.project_at(repository) else {
            return;
        };
        let mut settings = project.repository.settings.clone();
        settings.setup = Some(setup);
        settings.archive = candidate.archive.clone().or(settings.archive);
        let change = Change::Configure {
            repository: repository.to_owned(),
            name: project.repository.name.clone(),
            settings: Box::new(settings),
        };
        self.close_setup_review(window, cx);
        let repository = repository.to_owned();
        let guessed = candidate.guessed;
        self.change(change, window, cx, move |this, result, _, cx| {
            if result.is_err() {
                return;
            }
            this.sidebar.setup.found.remove(&repository);
            this.sidebar.setup.saved = Some((repository.clone(), guessed));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let _ = this.update(cx, |this, cx| {
                    let saved = &this.sidebar.setup.saved;
                    if saved.as_ref().is_some_and(|(of, _)| *of == repository) {
                        this.sidebar.setup.saved = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        });
    }

    fn close_setup_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.setup.review.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// The card, or the notice of what it saved.
    pub(super) fn setup_prompt_card(&self, cx: &Context<Self>) -> Option<Div> {
        let card = || {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .mx_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
        };
        if let Some((repository, guessed)) = &self.sidebar.setup.saved {
            let of = repository.clone();
            let said = if *guessed {
                tr("Runs when orcxide creates a new worktree.")
            } else {
                tr("Saved the setup command.")
            };
            let link = div()
                .id("setup-saved-settings")
                .flex_1()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .child(tr("Saved in this project's settings"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.sidebar.setup.saved = None;
                    this.open_project_settings(of.clone(), window, cx);
                }));
            let close =
                small("setup-saved-close", IconName::X).on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar.setup.saved = None;
                    cx.notify();
                }));
            return Some(
                card()
                    .child(div().flex().items_center().child(link).child(close))
                    .child(div().text_color(cx.theme().muted_foreground).child(said)),
            );
        }
        let repository = self.sidebar.repository_of(self.workspace().path.as_ref())?;
        let found = self.sidebar.setup.found.get(&repository)?;
        let name = self.project_at(&repository)?.repository.name.clone();
        let candidate = match found {
            Found::Offer(candidate) => candidate.as_ref(),
            Found::Unreadable => None,
        };
        let title = if candidate.is_some_and(|c| !c.guessed) {
            tr("Import setup script")
        } else {
            tr("Add a setup script")
        };
        let dismissed = repository.clone();
        let dismiss = small("setup-dismiss", IconName::X)
            .debug_selector(|| "setup-dismiss".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.dismiss_setup_prompt(&dismissed, window, cx);
            }));
        let body = match (found, candidate) {
            (Found::Unreadable, _) => {
                tr("Couldn't verify this repo's setup script right now.").to_owned()
            }
            (_, Some(c)) if c.guessed => {
                tr("Save the detected command to run it whenever orcxide creates a worktree.")
                    .to_owned()
            }
            (_, Some(c)) => trf("Found a setup script in {}.", &[&provenance(c)]),
            (_, None) => {
                tr("Add a setup command to run when orcxide creates new worktrees.").to_owned()
            }
        };
        let card = card()
            .debug_selector(|| "setup-prompt".to_owned())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().font_weight(FontWeight::BOLD).child(title))
                    .child(dismiss),
            )
            .child(div().font_weight(FontWeight::MEDIUM).truncate().child(name))
            .child(div().text_color(cx.theme().muted_foreground).child(body));
        Some(card.children(self.setup_actions(&repository, found, cx)))
    }

    fn setup_actions(
        &self,
        repository: &Path,
        found: &Found,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let settings = |id: &'static str, label: &'static str, cx: &Context<Self>| {
            let of = repository.to_owned();
            button(id, label, false, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_project_settings(of.clone(), window, cx);
                }))
                .into_any_element()
        };
        let of = repository.to_owned();
        match found {
            Found::Unreadable => vec![
                button("setup-retry", tr("Retry"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx)))
                    .into_any_element(),
                settings("setup-settings", tr("Settings"), cx),
            ],
            Found::Offer(Some(candidate)) if candidate.guessed => {
                let Some((_, draft)) = self.sidebar.setup.drafts.get(repository) else {
                    return Vec::new();
                };
                let empty = draft.read(cx).value().trim().is_empty();
                let mut shown = vec![
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Detected setup"))
                        .into_any_element(),
                    Textarea::new(draft).into_any_element(),
                ];
                if self.sidebar.setup.attempted && empty {
                    let problem = tr("Setup script cannot be empty");
                    let problem = div().text_color(cx.theme().danger).child(problem);
                    shown.push(problem.into_any_element());
                }
                let from = trf("Detected from {}", &[&provenance(candidate)]);
                let from = div().text_color(cx.theme().muted_foreground).child(from);
                shown.push(from.into_any_element());
                shown.push(
                    button("setup-save", tr("Save"), true, cx)
                        .debug_selector(|| "setup-save".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.save_setup(&of, window, cx);
                        }))
                        .into_any_element(),
                );
                shown.push(settings("setup-configure", tr("Configure manually"), cx));
                shown
            }
            Found::Offer(Some(_)) => vec![
                button("setup-review", tr("Review setup script"), true, cx)
                    .debug_selector(|| "setup-review".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let focus = cx.focus_handle();
                        focus.focus(window, cx);
                        this.sidebar.setup.review = Some((of.clone(), focus));
                        cx.notify();
                    }))
                    .into_any_element(),
            ],
            Found::Offer(None) => vec![settings("setup-configure", tr("Configure"), cx)],
        }
    }

    /// The whole of an imported script, which is saved as it is written.
    pub(super) fn setup_review_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (repository, focus) = self.sidebar.setup.review.as_ref()?;
        let Some(Found::Offer(Some(candidate))) = self.sidebar.setup.found.get(repository) else {
            return None;
        };
        let name = self.project_at(repository)?.repository.name.clone();
        let muted = cx.theme().muted_foreground;
        let skipped = (!candidate.skipped.is_empty()).then(|| not_imported(&candidate.skipped, cx));
        let of = repository.clone();
        let footer = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                button("setup-review-cancel", tr("Cancel"), false, cx)
                    .debug_selector(|| "setup-review-cancel".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_setup_review(window, cx);
                    })),
            )
            .child(
                button("setup-review-save", tr("Save local setup"), true, cx)
                    .debug_selector(|| "setup-review-save".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.save_setup(&of, window, cx);
                    })),
            );
        let from = trf(
            "From {}. Saving runs this whenever orcxide creates a worktree for {}.",
            &[&provenance(candidate), &name],
        );
        Some(
            div()
                .track_focus(focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_setup_review(window, cx);
                    }
                }))
                .flex()
                .flex_col()
                .min_h_0()
                .gap_3()
                .child(div().text_color(muted).child(from))
                .child(
                    div()
                        .id("setup-review-scripts")
                        .flex()
                        .flex_col()
                        .gap_3()
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .child(block(tr("Setup script"), &candidate.setup, cx))
                        .children(
                            candidate
                                .archive
                                .as_deref()
                                .map(|script| block(tr("Archive script"), script, cx)),
                        )
                        .children(skipped),
                )
                .child(footer)
                .into_any_element(),
        )
    }
}
