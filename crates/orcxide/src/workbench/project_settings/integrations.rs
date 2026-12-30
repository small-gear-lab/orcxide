// The settings and their words follow Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/settings/repository/RepositoryJiraProjectSection.tsx
//   src/renderer/src/components/settings/repository/source-control/RepositoryGitHubAccountSection.tsx
//   src/renderer/src/components/settings/repository/hooks/RepositoryIssueCommandSetting.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a project says of the services it works with: its Jira project, its login of GitHub and the command of its
//! issues.

use std::path::Path;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{GithubAccount, JiraDefault, RepositorySettings};

use super::super::Workbench;
use super::super::dialog::button;
use super::Form;
use crate::backend::Change;
use crate::github::{accounts, jira_search};
use crate::i18n::{tr, trf};

/// The logins of `gh` as the settings have read them.
#[derive(Default)]
pub(super) struct Logins {
    found: Vec<accounts::Login>,
    reading: bool,
    /// What went wrong with reading them or with the one chosen.
    said: Option<String>,
}

fn named(account: &GithubAccount) -> String {
    format!("{} @ {}", account.user, account.host)
}

impl Workbench {
    /// Change one thing of the settings of a project and keep it at once.
    fn keep_project_setting(
        &mut self,
        repository: &Path,
        window: &Window,
        cx: &mut Context<Self>,
        set: impl FnOnce(&mut RepositorySettings),
    ) {
        let Some(project) = self.project_at(repository) else {
            return;
        };
        let name = project.repository.name.clone();
        let mut settings = project.repository.settings.clone();
        set(&mut settings);
        let change = Change::Configure {
            repository: repository.to_owned(),
            name,
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    fn form_of(&mut self, repository: &Path) -> Option<&mut Form> {
        let form = self.project_form.as_mut();
        form.filter(|form| form.repository == repository)
    }

    /// Read what the services offer for the project whose settings are opened.
    pub(super) fn read_project_services(&mut self, window: &Window, cx: &Context<Self>) {
        self.read_logins(window, cx);
        if !self.review.jira.projects.is_empty() || !self.jira_listed() {
            return;
        }
        let env = self.tracker_variables();
        let asking = cx.background_spawn(async move { jira_search::projects(&env) });
        cx.spawn(async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(projects) => this.review.jira.projects = projects,
                    Err(error) => this.sidebar.report(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn read_logins(&mut self, window: &Window, cx: &Context<Self>) {
        let program = self.gh_program.clone();
        let Some(form) = &mut self.project_form else {
            return;
        };
        form.logins.reading = true;
        let repository = form.repository.clone();
        let asking = cx.background_spawn(async move { accounts::list(&program) });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = this.form_of(&repository) {
                    form.logins.reading = false;
                    match found {
                        Ok(found) => form.logins.found = found,
                        Err(error) => form.logins.said = Some(error),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Bind the project to `account`, once a token of it is to be had; none returns to the login `gh` has active.
    pub(in crate::workbench) fn choose_github_account(
        &self,
        repository: &Path,
        account: Option<GithubAccount>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let program = self.gh_program.clone();
        let repository = repository.to_owned();
        let wanted = account.clone();
        let checking = cx.background_spawn(async move {
            wanted.map_or(Ok(()), |a| accounts::token(&program, &a).map(drop))
        });
        cx.spawn_in(window, async move |this, cx| {
            let checked = checking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let said = checked.err();
                if said.is_none() {
                    let kept = account.clone();
                    this.keep_project_setting(&repository, window, cx, |settings| {
                        settings.github_account = kept;
                    });
                }
                if let Some(form) = this.form_of(&repository) {
                    if said.is_none() {
                        form.github = account;
                    }
                    form.logins.said = said;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::workbench) fn choose_default_jira_project(
        &mut self,
        repository: &Path,
        project: Option<JiraDefault>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.form_of(repository) {
            form.jira.clone_from(&project);
        }
        self.keep_project_setting(repository, window, cx, |settings| {
            settings.jira_project = project;
        });
    }

    /// The profile of the browser and the accounts of the services the project is bound to; that of `gh` only for
    /// a git project.
    pub(super) fn service_sections(&self, form: &Form, git: bool, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.browser_profile_section(form, cx))
            .children(git.then(|| Self::github_account_section(form, cx)))
            .child(self.jira_project_section(form, cx))
    }

    fn jira_project_section(&self, form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let picked = form.jira.clone();
        let shown = picked.as_ref().map_or_else(
            || tr("No default project").to_owned(),
            |p| format!("{} {}", p.key, p.name),
        );
        // The one kept is offered though Jira does not list it now.
        let projects = self.review.jira.projects.iter();
        let projects: Vec<JiraDefault> = projects
            .map(|(id, key, name)| JiraDefault {
                id: id.clone(),
                key: key.clone(),
                name: name.clone(),
            })
            .collect();
        let workbench = cx.weak_entity();
        let repository = form.repository.clone();
        let choose = Button::new("project-jira")
            .label(shown)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let none = (tr("No default project").to_owned(), None);
                let all = std::iter::once(none).chain(
                    projects
                        .iter()
                        .map(|p| (format!("{} {}", p.key, p.name), Some(p.clone()))),
                );
                let menu = menu.scrollable(true).max_h(px(320.));
                all.fold(menu, |menu, (name, project)| {
                    let (workbench, repository) = (workbench.clone(), repository.clone());
                    let checked = project == picked;
                    menu.item(PopupMenuItem::new(name).checked(checked).on_click(
                        move |_, window, cx| {
                            let project = project.clone();
                            let _ = workbench.update(cx, |this, cx| {
                                this.choose_default_jira_project(&repository, project, window, cx);
                            });
                        },
                    ))
                })
            });
        let unconnected = !self.jira_listed();
        div()
            .debug_selector(|| "project-jira-section".to_owned())
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Default Jira project")),
            )
            .child(div().text_color(muted).child(tr(
                "Default Jira project for Tasks and issue selection. Override per worktree.",
            )))
            .child(choose)
            .children(unconnected.then(|| {
                div()
                    .text_color(muted)
                    .child(tr("Connect Jira in Integrations to choose a project."))
            }))
    }

    fn github_account_section(form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let ambient = tr("Default (ambient gh login)");
        let picked = form.github.clone();
        let logins = form.logins.found.clone();
        let listed = |a: &GithubAccount| logins.iter().any(|login| login.account == *a);
        let shown = match &picked {
            None => ambient.to_owned(),
            Some(account) if listed(account) || form.logins.reading => named(account),
            Some(account) => trf("{} @ {} (unavailable)", &[&account.user, &account.host]),
        };
        let env = logins.iter().any(|login| login.variable.is_some());
        let workbench = cx.weak_entity();
        let repository = form.repository.clone();
        let choose = Button::new("project-gh-account")
            .label(shown)
            .xsmall()
            .disabled(form.logins.reading)
            .dropdown_menu(move |menu, _, _| {
                let all = std::iter::once((ambient.to_owned(), None, false)).chain(
                    logins.iter().map(|login| {
                        let name = named(&login.account);
                        let name = match &login.variable {
                            Some(variable) => format!("{name} ({variable})"),
                            None => name,
                        };
                        let account = Some(login.account.clone());
                        (name, account, login.variable.is_some())
                    }),
                );
                all.fold(menu, |menu, (name, account, disabled)| {
                    let (workbench, repository) = (workbench.clone(), repository.clone());
                    let checked = account == picked;
                    let item = PopupMenuItem::new(name).checked(checked).disabled(disabled);
                    menu.item(item.on_click(move |_, window, cx| {
                        let account = account.clone();
                        let _ = workbench.update(cx, |this, cx| {
                            this.choose_github_account(&repository, account, window, cx);
                        });
                    }))
                })
            });
        let refresh = button(
            "project-gh-refresh",
            tr("Refresh GitHub accounts"),
            false,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.read_logins(window, cx)));
        div()
            .debug_selector(|| "project-gh-section".to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("GitHub account")),
            )
            .child(div().text_color(muted).child(tr(
                "Each gh call uses a temporary token from the selected keyring login. Project View keeps its usual login.",
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(tr("Account"))
                    .child(choose)
                    .child(refresh),
            )
            .children(env.then(|| {
                div().text_color(muted).child(tr(
                    "Environment-token accounts cannot be bound. Use a keyring login.",
                ))
            }))
            .children((form.logins.said.clone()).map(|said| {
                div().text_color(cx.theme().danger).child(said)
            }))
    }

    pub(super) fn issue_command_section(form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let shared = if form.issue.shared {
            "Leave blank to use the repo default from orca.yaml."
        } else {
            "Leave blank to use the repo default from orca.yaml when one exists."
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Custom GitHub issue command")),
            )
            .child(div().text_color(muted).child(trf(
                "Optional override. Use {} for the linked issue or PR URL.",
                &["{{artifact_url}}"],
            )))
            .child(
                div()
                    .debug_selector(|| "project-issue-command".to_owned())
                    .child(Textarea::new(&form.issue.command)),
            )
            .child(div().text_color(muted).child(tr(shared)))
    }
}
