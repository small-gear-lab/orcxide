//! The form for what the user says about a workspace, and the order and filter of the list.

use crate::i18n::{tr, trf};
use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use orcxide_core::{Details, Project, RepositoryConfig, Status, Step, Worktree};

use super::Workbench;
use crate::backend::Change;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Sort {
    /// As git lists them: the primary checkout first.
    #[default]
    Git,
    Name,
    Status,
}

impl Sort {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Git => tr("Sort: as made"),
            Self::Name => tr("Sort: name"),
            Self::Status => tr("Sort: status"),
        }
    }

    pub(super) const fn next(self) -> Self {
        match self {
            Self::Git => Self::Name,
            Self::Name => Self::Status,
            Self::Status => Self::Git,
        }
    }
}

/// The name a workspace is shown by.
pub(super) fn name_of(project: &Project, worktree: &Worktree) -> String {
    project
        .details
        .get(&worktree.path)
        .and_then(|details| details.name.clone())
        .or_else(|| worktree.branch.clone())
        .unwrap_or_else(|| {
            worktree
                .path
                .file_name()
                .map_or_default(|n| n.to_string_lossy().into_owned())
        })
}

/// The worktrees of a repository that have every word of the filter in their name, branch, comment or status; pinned
/// ones first. Each comes with its place in git's list.
pub(super) fn arrange<'a>(
    project: &'a Project,
    filter: &str,
    sort: Sort,
) -> Vec<(usize, &'a Worktree)> {
    let filter = filter.to_lowercase();
    let details = |w: &Worktree| project.details.get(&w.path).cloned().unwrap_or_default();
    let mut shown: Vec<(usize, &Worktree)> = project
        .worktrees
        .iter()
        .enumerate()
        .filter(|(_, worktree)| {
            let details = details(worktree);
            let text = format!(
                "{} {} {} {}",
                name_of(project, worktree),
                worktree.branch.as_deref().unwrap_or_default(),
                details.comment.unwrap_or_default(),
                details.status.label(),
            )
            .to_lowercase();
            filter.split_whitespace().all(|word| text.contains(word))
        })
        .collect();
    shown.sort_by_cached_key(|(place, worktree)| {
        let details = details(worktree);
        let by = match sort {
            Sort::Git => (Status::default(), String::new()),
            Sort::Name => (Status::default(), name_of(project, worktree).to_lowercase()),
            Sort::Status => (details.status, String::new()),
        };
        (!details.pinned, by, *place)
    });
    shown
}

pub(super) struct Form {
    path: PathBuf,
    details: Details,
    /// The primary checkout, and the steps that its `orca.yaml` has scripts for.
    steps: Vec<(PathBuf, Step)>,
    name: Entity<InputState>,
    comment: Entity<InputState>,
    _events: [Subscription; 2],
}

impl Workbench {
    pub(super) fn edit_details(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let details = self
            .sidebar
            .projects
            .iter()
            .find_map(|project| project.details.get(&path))
            .cloned()
            .unwrap_or_default();
        let primary = self.sidebar.projects.iter().find_map(|project| {
            let linked = project.worktrees.iter().any(|w| w.path == path);
            linked.then(|| project.repository.path.clone())
        });
        let steps = primary.map_or_else(Vec::new, |primary| {
            let config = RepositoryConfig::load(&primary).unwrap_or_default();
            [
                (Step::Suspend, config.suspend),
                (Step::Resume, config.resume),
            ]
            .into_iter()
            .filter_map(|(step, script)| script.map(|_| (primary.clone(), step)))
            .collect()
        });
        let mut field = |value: &Option<String>, placeholder: &'static str| {
            let value = value.clone().unwrap_or_default();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            });
            let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_details(window, cx);
                }
            });
            (input, events)
        };
        let (name, named) = field(&details.name, tr("Name"));
        let (comment, commented) = field(&details.comment, tr("Comment"));
        name.update(cx, |input, cx| input.focus(window, cx));
        self.form = Some(Form {
            path,
            details,
            steps,
            name,
            comment,
            _events: [named, commented],
        });
        cx.notify();
    }

    pub(super) fn save_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.take() else {
            return;
        };
        let text = |input: &Entity<InputState>| {
            let value = input.read(cx).value().trim().to_owned();
            (!value.is_empty()).then_some(value)
        };
        let details = Details {
            name: text(&form.name),
            comment: text(&form.comment),
            ..form.details
        };
        self.focus_active(window, cx);
        let change = Change::Details {
            path: form.path,
            details,
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn form(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let form = self.form.as_ref()?;
        let button = |id: &'static str, label: String| super::dialog::button(id, label, false, cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_form(window, cx);
                    }
                }))
                .child(Input::new(&form.name))
                .child(Input::new(&form.comment))
                .children(form.steps.iter().map(|(primary, step)| {
                    let (primary, step, path) = (primary.clone(), *step, form.path.clone());
                    button(step.name(), super::sidebar::step_name(step).to_owned()).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.close_form(window, cx);
                            this.environment_step(primary.clone(), path.clone(), step, window, cx);
                        }),
                    )
                }))
                .child(
                    button("status", trf("Status: {}", &[form.details.status.label()])).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(form) = &mut this.form {
                                let at = Status::ALL.iter().position(|s| *s == form.details.status);
                                let next = at.map_or(0, |at| (at + 1) % Status::ALL.len());
                                form.details.status = Status::ALL[next];
                                cx.notify();
                            }
                        }),
                    ),
                )
                .child(
                    button(
                        "pin",
                        if form.details.pinned {
                            tr("Unpin").to_owned()
                        } else {
                            tr("Pin").to_owned()
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(form) = &mut this.form {
                            form.details.pinned = !form.details.pinned;
                            cx.notify();
                        }
                    })),
                )
                .child(
                    button(
                        "mute",
                        if form.details.muted {
                            tr("Unmute").to_owned()
                        } else {
                            tr("Mute").to_owned()
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(form) = &mut this.form {
                            form.details.muted = !form.details.muted;
                            cx.notify();
                        }
                    })),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            super::dialog::button("cancel-details", tr("Cancel"), false, cx)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.close_form(window, cx)),
                                ),
                        )
                        .child(
                            super::dialog::button("save", tr("Save"), true, cx).on_click(
                                cx.listener(|this, _, window, cx| this.save_details(window, cx)),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orcxide_core::{Details, Project, Repository, Status, Worktree};

    use super::{Sort, arrange};

    fn worktree(branch: &str) -> Worktree {
        Worktree {
            path: format!("/w/{branch}").into(),
            branch: Some(branch.to_owned()),
            bare: false,
            locked: false,
            missing: false,
        }
    }

    #[test]
    fn pinned_ones_come_first_and_every_word_of_the_filter_must_be_there() {
        let detail = |status, pinned, comment: &str| Details {
            name: None,
            comment: Some(comment.to_owned()),
            status,
            pinned,
            muted: false,
        };
        let project = Project {
            repository: Repository {
                path: "/w/main".into(),
                name: "w".to_owned(),
                folder: false,
            },
            worktrees: ["main", "zeta", "alpha"].map(worktree).to_vec(),
            details: BTreeMap::from([
                (
                    "/w/zeta".into(),
                    detail(Status::Todo, false, "fix the login"),
                ),
                ("/w/alpha".into(), detail(Status::Done, true, "")),
            ]),
            problem: None,
        };
        let places = |filter, sort| -> Vec<usize> {
            arrange(&project, filter, sort)
                .iter()
                .map(|(place, _)| *place)
                .collect()
        };
        assert_eq!(places("", Sort::Git), [2, 0, 1]);
        assert_eq!(places("", Sort::Name), [2, 0, 1]);
        assert_eq!(places("", Sort::Status), [2, 1, 0]);
        assert_eq!(places("login todo", Sort::Git), [1]);
        assert_eq!(places("nothing", Sort::Git), Vec::<usize>::new());
    }
}
