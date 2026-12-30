// What is said when git or the GitHub CLI is missing or signed out, when it is asked, and until when a dismissal holds
// follow Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/onboarding/landing/landing-preflight-{issues,runtime,dismissal}.ts
//   src/renderer/src/components/onboarding/landing/Landing.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The card at the foot of the sidebar while no workspace is shown: git is needed, and the GitHub CLI where a project
//! is on GitHub.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;
use orcxide_core::find_command;

use super::Workbench;
use super::dialog::button;
use super::sidebar::small;
use crate::i18n::{tr, trf};
use crate::integrations::{self, Client};

/// How often it is asked again while something is missing.
const AGAIN: Duration = Duration::from_secs(30);

/// Dismissed issues, and the GitHub projects there were when each was dismissed.
type Dismissed = BTreeMap<String, BTreeSet<String>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Issue {
    Git,
    Gh,
    GhAuth,
}

impl Issue {
    const fn id(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Gh => "gh",
            Self::GhAuth => "gh-auth",
        }
    }

    /// Git is needed whatever the projects are; the nudges about GitHub can be put away.
    const fn dismissible(self) -> bool {
        !matches!(self, Self::Git)
    }

    /// The title, what it means, and the words and address of what fixes it.
    fn words(self) -> (&'static str, String, &'static str, &'static str) {
        match self {
            Self::Git => (
                tr("Git is not installed"),
                tr("Git is required for Git projects, source control, and workspace management.")
                    .to_owned(),
                tr("Install Git"),
                "https://git-scm.com/downloads",
            ),
            Self::Gh => (
                tr("GitHub CLI is not installed"),
                tr("orcxide uses the GitHub CLI (gh) to show pull requests, issues, and checks.")
                    .to_owned(),
                tr("Install GitHub CLI"),
                "https://cli.github.com",
            ),
            Self::GhAuth => (
                tr("GitHub CLI is not authenticated"),
                trf(
                    "Run {} in a terminal to connect your GitHub account.",
                    &["\"gh auth login\""],
                ),
                tr("Learn more"),
                "https://cli.github.com/manual/gh_auth_login",
            ),
        }
    }
}

/// What the last look found.
#[derive(Default)]
struct Found {
    issues: Vec<Issue>,
    /// The origins on GitHub among the projects.
    github: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct Preflight {
    /// Where the dismissals are kept. Nothing is asked before it is set.
    file: Option<PathBuf>,
    dismissed: Dismissed,
    found: Found,
    /// The projects the last look was about.
    asked: Vec<PathBuf>,
    asking: Option<Task<()>>,
}

/// The `origin` of `project` when it is on GitHub.
fn github_origin(git: &Path, project: &Path) -> Option<String> {
    let done = Command::new(git)
        .arg("-C")
        .arg(project)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    let origin = String::from_utf8_lossy(&done.stdout).trim().to_owned();
    origin.contains("github.com").then_some(origin)
}

fn issues(git: bool, gh: Option<Client>) -> Vec<Issue> {
    let missing = (!git).then_some(Issue::Git);
    let gh = match gh {
        Some(Client::NotInstalled) => Some(Issue::Gh),
        Some(Client::NotAuthenticated) => Some(Issue::GhAuth),
        Some(Client::Connected) | None => None,
    };
    missing.into_iter().chain(gh).collect()
}

impl Workbench {
    /// Ask about git and the GitHub CLI from now on, keeping dismissals in `file`.
    pub fn set_preflight_file(
        &mut self,
        file: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kept = std::fs::read_to_string(&file).unwrap_or_default();
        self.sidebar.preflight.dismissed = serde_json::from_str(&kept).unwrap_or_default();
        self.sidebar.preflight.file = Some(file);
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.check_preflight(cx);
            }
        })
        .detach();
        self.check_preflight(cx);
    }

    pub(super) fn project_paths(&self) -> Vec<PathBuf> {
        let projects = self.sidebar.projects.iter();
        projects.map(|p| p.repository.path.clone()).collect()
    }

    /// Ask again when the projects are not the ones asked about.
    pub(super) fn check_preflight_of_new_projects(&mut self, cx: &mut Context<Self>) {
        if self.sidebar.preflight.asked != self.project_paths() {
            self.check_preflight(cx);
        }
    }

    pub(super) fn check_preflight(&mut self, cx: &mut Context<Self>) {
        if self.sidebar.preflight.file.is_none() {
            return;
        }
        let projects = self.project_paths();
        self.sidebar.preflight.asked.clone_from(&projects);
        let git = find_command("git", &self.search_path());
        let gh = self.gh_at(PathBuf::from("/"));
        let asking = cx.background_spawn(async move {
            let github: BTreeSet<String> = git.as_deref().map_or_else(BTreeSet::new, |git| {
                let origins = projects.iter().filter_map(|p| github_origin(git, p));
                origins.collect()
            });
            // Only a project on GitHub makes anything of its CLI.
            let gh = (!github.is_empty()).then(|| integrations::client(&gh));
            Found {
                issues: issues(git.is_some(), gh),
                github,
            }
        });
        self.sidebar.preflight.asking = Some(cx.spawn(async move |this, cx| {
            let found = asking.await;
            let missing = !found.issues.is_empty();
            let _ = this.update(cx, |this, cx| {
                this.sidebar.preflight.found = found;
                cx.notify();
            });
            if missing {
                cx.background_executor().timer(AGAIN).await;
                let _ = this.update(cx, Self::check_preflight);
            }
        }));
    }

    fn dismiss_issue(&mut self, issue: Issue, cx: &mut Context<Self>) {
        let preflight = &mut self.sidebar.preflight;
        preflight
            .dismissed
            .insert(issue.id().to_owned(), preflight.found.github.clone());
        if let Some(file) = &preflight.file
            && let Ok(kept) = serde_json::to_string(&preflight.dismissed)
        {
            // A dismissal that cannot be kept lasts until the window is closed.
            let _ = std::fs::write(file, kept);
        }
        cx.notify();
    }

    /// The card of the sidebar, which is shown while no project's workspace is.
    pub(super) fn preflight_card(&self, cx: &Context<Self>) -> Option<Div> {
        if self.workspace().path.is_some() {
            return None;
        }
        self.preflight_issues(cx)
    }

    /// What is missing that the person has not dismissed.
    pub(super) fn preflight_issues(&self, cx: &Context<Self>) -> Option<Div> {
        let preflight = &self.sidebar.preflight;
        // A dismissal holds until a GitHub project appears that was not there then.
        let shown: Vec<Issue> = preflight
            .found
            .issues
            .iter()
            .copied()
            .filter(|issue| {
                let then = preflight.dismissed.get(issue.id());
                then.is_none_or(|then| !preflight.found.github.is_subset(then))
            })
            .collect();
        if shown.is_empty() {
            return None;
        }
        let rows = shown.into_iter().map(|issue| {
            let (title, meaning, fix, address) = issue.words();
            let dismiss = issue.dismissible().then(|| {
                let id = format!("preflight-dismiss-{}", issue.id());
                small(SharedString::from(id.clone()), IconName::X)
                    .debug_selector(move || id)
                    .tooltip(|window, cx| Tooltip::new(tr("Dismiss")).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.dismiss_issue(issue, cx)))
            });
            div()
                .debug_selector(move || format!("preflight-{}", issue.id()))
                .flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().font_weight(FontWeight::MEDIUM).child(title))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(meaning),
                        )
                        .child(
                            div().flex().child(
                                button(
                                    SharedString::from(format!("preflight-fix-{}", issue.id())),
                                    fix,
                                    false,
                                    cx,
                                )
                                .on_click(move |_, _, cx| cx.open_url(address)),
                            ),
                        ),
                )
                .children(dismiss)
        });
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_3()
                .mx_2()
                .mb_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .text_sm()
                .children(rows),
        )
    }
}

#[cfg(test)]
mod tests;
