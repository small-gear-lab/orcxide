// The list of the places of worktrees, the form that adds one and their words follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/sidebar/workspace-visibility/sources/WorktreeVisibilitySourceList.tsx
//   src/renderer/src/components/sidebar/workspace-visibility/sources/WorktreeVisibilitySourceAddForm.tsx
//   src/renderer/src/components/sidebar/workspace-visibility/sources/worktree-visibility-source-rows.ts
//   src/renderer/src/components/settings/general/GlobalWorktreeVisibilitySourcesSetting.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The places whose worktrees are shown or hidden as one: for a project, or for all of them in the settings.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{BUILT_IN_PLACES, OutsideWorktrees, added_place, is_place_shown};

use super::super::Workbench;
use super::super::confirm::{Choice, Confirmation, Line};
use crate::i18n::{tr, trf};

struct Place {
    /// None for what is under none of the others.
    key: Option<String>,
    name: String,
    under: String,
    shown: bool,
    /// The folder, where it can be taken off the list here.
    removed: Option<PathBuf>,
}

fn key_of(root: &Path) -> String {
    root.display().to_string()
}

impl Workbench {
    /// The places as `project` sees them, or as the settings say for every project.
    fn places(&self, project: Option<&Path>) -> Vec<Place> {
        let (general, shown) = self.listed_places();
        let said = project
            .and_then(|p| self.project_at(p))
            .map(|p| &p.repository.settings.outside);
        let is_shown = |key: &str| {
            said.map_or_else(
                || shown.iter().any(|shown| shown == key),
                |said| is_place_shown(key, said, shown),
            )
        };
        let mut places: Vec<Place> = BUILT_IN_PLACES
            .iter()
            .map(|(key, name, folder)| Place {
                key: Some((*key).to_owned()),
                name: tr(name).to_owned(),
                under: format!("{folder}/*"),
                shown: is_shown(key),
                removed: None,
            })
            .collect();
        let own: &[PathBuf] = said.map_or(&[], |said| &said.custom);
        let others = general.iter().filter(|root| !own.contains(root));
        let roots = own.iter().map(|root| (root, true));
        let roots = roots.chain(others.map(|root| (root, said.is_none())));
        places.extend(roots.map(|(root, here)| {
            let name = root.file_name().map_or_else(
                || tr("Custom location").to_owned(),
                |name| name.to_string_lossy().into_owned(),
            );
            Place {
                key: Some(key_of(root)),
                name,
                under: format!("{}/*", root.display()),
                shown: is_shown(&key_of(root)),
                removed: here.then(|| root.clone()),
            }
        }));
        places.push(Place {
            key: None,
            name: tr("Other locations").to_owned(),
            under: tr("Outside listed sources").to_owned(),
            shown: project.map_or_else(
                || self.external_places().is_some_and(|(hide, _)| !hide),
                |project| self.shows_outside(project),
            ),
            removed: None,
        });
        places
    }

    fn turn_place(
        &mut self,
        project: Option<&Path>,
        key: Option<String>,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (project, key) {
            (Some(project), Some(key)) => {
                let say = |said: &mut OutsideWorktrees| {
                    said.sources.insert(key, show);
                };
                self.say_outside(project, say, window, cx);
            }
            (Some(project), None) => {
                self.say_outside(project, |said| said.show = Some(show), window, cx);
            }
            (None, Some(key)) => {
                let (_, shown) = self.listed_places();
                let mut shown: Vec<String> = shown.to_vec();
                shown.retain(|held| *held != key);
                shown.extend(show.then_some(key));
                let shown: toml_edit::Array = shown.iter().map(String::as_str).collect();
                self.put_setting("workspaces.shown_places", Some(shown.into()), window, cx);
            }
            (None, None) => {
                let hide = Some((!show).into());
                self.put_setting("workspaces.hide_external", hide, window, cx);
            }
        }
    }

    /// Add the folder that was typed.
    fn add_place(&mut self, project: Option<&Path>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.sidebar.outside.adding else {
            return;
        };
        let typed = input.read(cx).value().to_string();
        let general = self.listed_places().0.to_vec();
        let own = project
            .and_then(|p| self.project_at(p))
            .map_or_default(|p| p.repository.settings.outside.custom.clone());
        match added_place(&typed, general.iter().chain(&own)) {
            Err(problem) => {
                if let Some(adding) = &mut self.sidebar.outside.adding {
                    adding.1 = Some(problem);
                }
                cx.notify();
            }
            Ok(root) => {
                self.sidebar.outside.adding = None;
                if let Some(project) = project {
                    self.say_outside(project, |said| said.custom.push(root), window, cx);
                } else {
                    self.put_places(&general, Some(&root), None, window, cx);
                }
            }
        }
    }

    fn put_places(
        &mut self,
        general: &[PathBuf],
        added: Option<&PathBuf>,
        removed: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kept = general
            .iter()
            .filter(|root| Some(root.as_path()) != removed);
        let places: toml_edit::Array = kept.chain(added).map(|root| key_of(root)).collect();
        self.put_setting("workspaces.places", Some(places.into()), window, cx);
    }

    /// Ask before a folder is taken off the list; nothing is done to what is in it.
    pub(in crate::workbench) fn ask_remove_place(
        &mut self,
        project: Option<&Path>,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = project.map(Path::to_owned);
        let said = trf("Remove {}", &[&root.display().to_string()]);
        let remove = Choice::new(
            "remove-place",
            "Remove custom location",
            true,
            move |this, window, cx| {
                if let Some(project) = &project {
                    let key = key_of(&root);
                    this.say_outside(
                        project,
                        |said| {
                            said.custom.retain(|held| *held != root);
                            said.sources.remove(&key);
                        },
                        window,
                        cx,
                    );
                } else {
                    let general = this.listed_places().0.to_vec();
                    this.turn_place(None, Some(key_of(&root)), false, window, cx);
                    this.put_places(&general, None, Some(&root), window, cx);
                }
            },
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(
            tr("Remove custom location").to_owned(),
            vec![Line::Text(said)],
            vec![remove],
            ticket,
            cx,
        );
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The places, each with its switch, and the way to add one.
    pub(in crate::workbench) fn place_rows(
        &self,
        project: Option<&Path>,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let rows = self
            .places(project)
            .into_iter()
            .enumerate()
            .map(|(at, place)| {
                let (of, key, shown) = (project.map(Path::to_owned), place.key, place.shown);
                let other = key.is_none();
                let remove = place.removed.map(|root| {
                    let of = of.clone();
                    Button::new(("place-remove", at))
                        .ghost()
                        .xsmall()
                        .label(tr("Remove"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.ask_remove_place(of.as_deref(), root.clone(), window, cx);
                        }))
                });
                let turn = div()
                    .id(("place", at))
                    .debug_selector(move || {
                        if other {
                            "outside-others".to_owned()
                        } else {
                            format!("place-{at}")
                        }
                    })
                    .cursor_pointer()
                    .child(super::super::settings::switch(shown, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.turn_place(of.as_deref(), key.clone(), !shown, window, cx);
                    }));
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(place.name))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(place.under),
                            ),
                    )
                    .children(remove.map(|remove| {
                        let remove = div().child(remove);
                        remove.debug_selector(move || format!("place-remove-{at}"))
                    }))
                    .child(turn)
            });
        let rows: Vec<_> = rows.collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("Sources")))
            .child(div().text_xs().text_color(muted).child(tr(
                "Shown sources include current and future worktrees in the sidebar.",
            )))
            .children(rows)
            .child(self.place_form(project, cx))
    }

    fn place_form(&self, project: Option<&Path>, cx: &Context<Self>) -> Div {
        let of = project.map(Path::to_owned);
        let Some((input, problem)) = &self.sidebar.outside.adding else {
            let open = Button::new("place-open")
                .outline()
                .xsmall()
                .label(tr("Add location"))
                .on_click(cx.listener(|this, _, window, cx| {
                    let input = cx.new(|cx| InputState::new(window, cx));
                    input.update(cx, |input, cx| input.focus(window, cx));
                    this.sidebar.outside.adding = Some((input, None));
                    cx.notify();
                }));
            return div()
                .flex()
                .child(div().debug_selector(|| "place-open".to_owned()).child(open));
        };
        let add = Button::new("place-add")
            .primary()
            .small()
            .label(tr("Add"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.add_place(of.as_deref(), window, cx);
            }));
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(tr("Worktree root"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "place-root".to_owned())
                            .flex_1()
                            .child(Input::new(input).small()),
                    )
                    .child(div().debug_selector(|| "place-add".to_owned()).child(add)),
            )
            .child(problem.map_or_else(
                || {
                    let said = tr("orcxide will recognize worktrees beneath this folder.");
                    div().text_xs().text_color(muted).child(said)
                },
                |problem| div().text_color(cx.theme().danger).child(tr(problem)),
            ))
    }
}
