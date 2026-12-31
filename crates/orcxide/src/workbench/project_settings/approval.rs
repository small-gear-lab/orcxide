// The row of the approval of the scripts of orca.yaml follows Orca (https://github.com/stablyai/orca), commit
// 219953a35e:
//   src/renderer/src/components/settings/repository/hooks/OrcaYamlApprovalRow.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Whether the scripts of the `orca.yaml` of a project may run without being asked about, and taking that back.

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::Hooks;

use crate::backend::Change;
use crate::i18n::tr;
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

/// What is approved of the scripts that a project's `orca.yaml` brings.
#[derive(Debug, Clone, Default)]
pub(super) struct Approval {
    /// The commands that run at the steps of a workspace, and whether they are approved; none are brought.
    hooks: Option<(String, bool)>,
    /// The command for issues, likewise.
    issue: Option<(String, bool)>,
}

impl Approval {
    fn of(hooks: &Hooks, shared_hooks: bool, shared_issue: bool) -> Self {
        let commands = hooks.commands();
        Self {
            hooks: (shared_hooks && !commands.is_empty()).then_some((commands, hooks.trusted)),
            issue: hooks
                .issue_command
                .as_ref()
                .filter(|_| shared_issue)
                .map(|command| (command.clone(), hooks.issue_trusted)),
        }
    }

    fn each(&self) -> impl Iterator<Item = &(String, bool)> {
        self.hooks.iter().chain(&self.issue)
    }

    fn status(&self) -> &'static str {
        if self.each().all(|(_, approved)| *approved) {
            "Approved"
        } else if self.any() {
            "Partially approved"
        } else {
            "Needs approval"
        }
    }

    fn any(&self) -> bool {
        self.each().any(|(_, approved)| *approved)
    }

    fn waiting(&self) -> bool {
        self.each().any(|(_, approved)| !approved)
    }

    /// Every command, as the questions show them.
    fn lines(&self) -> Vec<Line> {
        self.each()
            .flat_map(|(commands, _)| commands.lines())
            .map(|line| Line::Text(line.to_owned()))
            .collect()
    }
}

impl Workbench {
    /// Read what is approved of the project that is edited.
    pub(super) fn read_script_approval(&self, repository: PathBuf, cx: &Context<Self>) {
        let repositories = self.backend.repositories();
        let at = repository.clone();
        let reading = cx.background_spawn(async move {
            let config = orcxide_core::RepositoryConfig::load(&at).ok()?;
            let shared_hooks = config.setup.is_some()
                || config.archive.is_some()
                || config.suspend.is_some()
                || config.resume.is_some()
                || config.tabs.iter().any(|tab| tab.command.is_some());
            let shared_issue = config.issue_command.is_some();
            if !shared_hooks && !shared_issue {
                return None;
            }
            let hooks = repositories.hooks(at.clone(), at).ok()?;
            Some(Approval::of(&hooks, shared_hooks, shared_issue))
        });
        cx.spawn(async move |this, cx| {
            let approval = reading.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = &mut this.project_form
                    && form.repository == repository
                {
                    form.approval = approval;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn approval_row(repository: &Path, approval: &Approval, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let approved = approval.status() == "Approved";
        let badge = div()
            .debug_selector(|| "orca-yaml-approval".to_owned())
            .text_color(if approved {
                cx.theme().success
            } else {
                cx.theme().warning
            })
            .child(tr(approval.status()));
        let revoke = approval.any().then(|| {
            let repository = repository.to_owned();
            button("orca-yaml-revoke", tr("Revoke"), false, cx)
                .debug_selector(|| "orca-yaml-revoke".to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_to_revoke(repository.clone(), window, cx);
                }))
        });
        let approve = approval.waiting().then(|| {
            let repository = repository.to_owned();
            button("orca-yaml-approve", tr("Approve"), false, cx)
                .debug_selector(|| "orca-yaml-approve".to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_to_approve(repository.clone(), window, cx);
                }))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(tr("orca.yaml scripts")),
                            )
                            .child(badge),
                    )
                    .child(div().text_color(muted).child(tr(
                        "Approve shared repository scripts to run without prompting.",
                    ))),
            )
            .child(div().flex().gap_2().children(revoke).children(approve))
    }

    /// Ask before the approvals go, naming the commands that would be asked about again.
    fn ask_to_revoke(&mut self, repository: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(approval) = self.approval_of(&repository) else {
            return;
        };
        let mut lines = vec![Line::Text(
            tr("These commands are asked about again before they next run:").to_owned(),
        )];
        lines.extend(approval.lines());
        let revoke = Choice::new("confirm-revoke", "Revoke", true, move |this, window, cx| {
            this.change_approval(Change::Revoke(repository.clone()), &repository, window, cx);
        });
        let title = tr("Revoke approval of orca.yaml scripts").to_owned();
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![revoke], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Show the commands, and approve exactly those when that is answered.
    fn ask_to_approve(&mut self, repository: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(approval) = self.approval_of(&repository) else {
            return;
        };
        let mut lines = vec![Line::Text(
            tr("orca.yaml of this repository wants to run:").to_owned(),
        )];
        lines.extend(approval.lines());
        let approve = Choice::new(
            "confirm-approve",
            "Approve",
            false,
            move |this, window, cx| {
                if let Some((commands, false)) = &approval.hooks {
                    let change = Change::Accept {
                        repository: repository.clone(),
                        commands: commands.clone(),
                    };
                    this.change_approval(change, &repository, window, cx);
                }
                if let Some((command, false)) = &approval.issue {
                    let change = Change::Accept {
                        repository: repository.clone(),
                        commands: Hooks::issue_consent(command),
                    };
                    this.change_approval(change, &repository, window, cx);
                }
            },
        );
        let title = tr("Approve orca.yaml scripts").to_owned();
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![approve], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn approval_of(&self, repository: &Path) -> Option<Approval> {
        let form = self.project_form.as_ref()?;
        (form.repository == repository)
            .then(|| form.approval.clone())
            .flatten()
    }

    fn change_approval(
        &mut self,
        change: Change,
        repository: &Path,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let repository = repository.to_owned();
        self.change(change, window, cx, move |this, done, _, cx| {
            if let Err(problem) = done {
                this.sidebar.report(problem);
            }
            this.read_script_approval(repository, cx);
        });
    }
}
