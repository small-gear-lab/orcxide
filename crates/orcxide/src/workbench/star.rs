// The star follows Orca (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/main/github/client/fetch/orca-star.ts
//   src/renderer/src/components/settings/general/GeneralSupportSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Star" beside the updates in the settings: a star for the repository of orcxide, given through `gh`.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use crate::i18n::tr;

const REPOSITORY: &str = "small-gear-lab/orcxide";
const PAGE: &str = "https://github.com/small-gear-lab/orcxide";
/// How long an answer is believed, and how long one is not asked again after none came.
const KEPT: Duration = Duration::from_mins(10);
const KEPT_FAILED: Duration = Duration::from_mins(1);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nothing is shown until `gh` has answered.
    #[default]
    Loading,
    NotStarred,
    /// It was given before: nothing is shown of it.
    AlreadyStarred,
    Starred,
    Starring,
    /// `gh` cannot tell: the button opens the page instead.
    Web,
}

#[derive(Default)]
pub(super) struct Star {
    state: State,
    asked: Option<Instant>,
    /// The `gh` of a test; a test asks no other.
    #[cfg(test)]
    pub(super) with: Option<Vec<String>>,
}

/// Run `gh` away from the user's terminal; whether it succeeded, and all it said.
fn run(program: &[String], args: &[&str]) -> (bool, String) {
    let Some((program, before)) = program.split_first() else {
        return (false, String::new());
    };
    let output = Command::new("timeout")
        .arg("15")
        .arg(program)
        .args(before)
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .output();
    output.map_or_else(
        |_| (false, String::new()),
        |output| {
            let said = [output.stdout, output.stderr].concat();
            (
                output.status.success(),
                String::from_utf8_lossy(&said).into_owned(),
            )
        },
    )
}

/// Whether the star is there; none when it cannot be told.
fn starred(program: &[String]) -> Option<bool> {
    let path = format!("user/starred/{REPOSITORY}");
    let (done, said) = run(
        program,
        &["api", "--include", "--hostname", "github.com", &path],
    );
    if done {
        return Some(true);
    }
    // Only a 404 says that the user has not starred it.
    said.contains("HTTP 404").then_some(false)
}

fn give(program: &[String]) -> bool {
    let path = format!("user/starred/{REPOSITORY}");
    run(
        program,
        &["api", "-X", "PUT", "--hostname", "github.com", &path],
    )
    .0
}

impl Workbench {
    /// The `gh` that is asked; in a test, none but the one it gave.
    fn star_program(&self) -> Vec<String> {
        #[cfg(test)]
        return self.updates.star.with.clone().unwrap_or_default();
        #[cfg(not(test))]
        return self.gh_program.clone();
    }

    /// Ask whether the star is there, unless that was done a short while ago.
    pub(super) fn check_star(&mut self, cx: &Context<Self>) {
        let kept = if self.updates.star.state == State::Web {
            KEPT_FAILED
        } else {
            KEPT
        };
        if self.updates.star.state == State::Starring
            || self
                .updates
                .star
                .asked
                .is_some_and(|at| at.elapsed() < kept)
        {
            return;
        }
        let program = self.star_program();
        self.updates.star.asked = Some(Instant::now());
        let asking = cx.background_spawn(async move { starred(&program) });
        cx.spawn(async move |this, cx| {
            let answer = asking.await;
            // Fails only when the window is gone.
            let _ = this.update(cx, |this, cx| {
                // What a click did since is newer.
                if !matches!(this.updates.star.state, State::Starring | State::Starred) {
                    this.updates.star.state = match answer {
                        Some(true) => State::AlreadyStarred,
                        Some(false) => State::NotStarred,
                        None => State::Web,
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn give_star(&mut self, cx: &mut Context<Self>) {
        match self.updates.star.state {
            State::Web => cx.open_url(PAGE),
            State::NotStarred => {
                let program = self.star_program();
                self.updates.star.state = State::Starring;
                let giving = cx.background_spawn(async move { give(&program) });
                cx.spawn(async move |this, cx| {
                    let given = giving.await;
                    let _ = this.update(cx, |this, cx| {
                        this.updates.star.state = if given { State::Starred } else { State::Web };
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            }
            State::Loading | State::AlreadyStarred | State::Starred | State::Starring => {}
        }
    }

    /// What stands beside the updates: the button, or that the star was given.
    pub(super) fn star_action(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let icon = match self.updates.star.state {
            State::Loading | State::AlreadyStarred => return None,
            State::Starred => {
                return Some(
                    div()
                        .debug_selector(|| "starred".to_owned())
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(cx.theme().warning)
                        .child(Icon::new(IconName::Star).xsmall())
                        .child(tr("Starred"))
                        .into_any_element(),
                );
            }
            State::NotStarred => IconName::Star,
            State::Starring => IconName::LoaderCircle,
            State::Web => IconName::ExternalLink,
        };
        Some(
            div()
                .debug_selector(|| "star".to_owned())
                .child(
                    Button::new("star")
                        .ghost()
                        .xsmall()
                        .icon(icon)
                        .label(tr("Star"))
                        .tooltip(tr("Star orcxide on GitHub"))
                        .disabled(self.updates.star.state == State::Starring)
                        .on_click(cx.listener(|this, _, _, cx| this.give_star(cx))),
                )
                .into_any_element(),
        )
    }
}
