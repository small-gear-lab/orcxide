//! A list that is searched as it is typed: the people who can be given an issue, the projects of Linear.
//!
//! The waits and the words are those of Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/task-page/jira/issue-workspace/jira-user-picker.tsx` and
//! `src/renderer/src/components/task-page/linear/issue-workspace/linear-issue-project-selector.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::github::tickets::{self, Assigned, Choice};
use crate::i18n::{tr, trf};

/// What is looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Sought {
    /// Who can be given the issue of Jira with this key; `me` is listed first.
    Assignee { key: String, me: Option<String> },
    /// Who fills a field of a new issue of Jira in the project; `field` is nothing for the assignee.
    Person {
        project: String,
        field: Option<String>,
    },
    /// Who fills a field that a change of status of the issue with this key asks for.
    Mover { key: String, field: String },
    /// The project of Linear to put the issue that is shown into.
    Project,
}

impl Sought {
    const fn placeholder(&self) -> &'static str {
        match self {
            Self::Assignee { .. } | Self::Person { .. } | Self::Mover { .. } => "Search users",
            Self::Project => "Search projects",
        }
    }

    /// Orca asks for no project before something is typed.
    const fn needs_words(&self) -> bool {
        matches!(self, Self::Project)
    }

    const fn pause(&self) -> Duration {
        match self {
            Self::Assignee { .. } | Self::Person { .. } | Self::Mover { .. } => {
                Duration::from_millis(250)
            }
            Self::Project => Duration::from_millis(150),
        }
    }
}

pub(super) struct Finder {
    pub(super) sought: Sought,
    pub(super) input: Entity<InputState>,
    _typed: Subscription,
    /// Nothing while it is asked.
    pub(super) found: Option<Result<Vec<Choice>, String>>,
    asked: u64,
}

impl Workbench {
    /// Open the list, or close it when it is the one that is open.
    pub(super) fn toggle_finder(
        &mut self,
        sought: Sought,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (self.review.finder.take()).is_some_and(|open| open.sought == sought) {
            return cx.notify();
        }
        let placeholder = tr(sought.placeholder());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let typed = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_finder(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.review.finder = Some(Finder {
            sought,
            input,
            _typed: typed,
            found: None,
            asked: 0,
        });
        self.search_finder(window, cx);
    }

    /// Ask for what is typed, once the typing pauses.
    pub(super) fn search_finder(&mut self, window: &Window, cx: &mut Context<Self>) {
        let asked = self.next_id();
        let env = self.tracker_variables();
        let Some(finder) = &mut self.review.finder else {
            return;
        };
        finder.asked = asked;
        let words = finder.input.read(cx).value().to_string();
        let sought = finder.sought.clone();
        if sought.needs_words() && words.trim().is_empty() {
            finder.found = Some(Ok(Vec::new()));
            return cx.notify();
        }
        finder.found = None;
        cx.notify();
        let pause = cx.background_executor().timer(sought.pause());
        cx.spawn_in(window, async move |this, cx| {
            pause.await;
            let current = |this: &Self| {
                (this.review.finder.as_ref()).is_some_and(|finder| finder.asked == asked)
            };
            if !this.update(cx, |this, _| current(this)).unwrap_or(false) {
                return;
            }
            let found = cx
                .background_spawn(async move {
                    match sought {
                        Sought::Assignee { key, me } => {
                            let of = Assigned::Issue(key);
                            tickets::assignable(&of, &words, me.as_deref(), &env)
                        }
                        Sought::Person { project, .. } => {
                            tickets::assignable(&Assigned::Project(project), &words, None, &env)
                        }
                        Sought::Mover { key, .. } => {
                            tickets::assignable(&Assigned::Issue(key), &words, None, &env)
                        }
                        Sought::Project => tickets::projects(&words, &env),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(finder) = &mut this.review.finder
                    && finder.asked == asked
                {
                    finder.found = Some(found);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The field and what was found; `pick` is given the one that is pressed, and the list is closed.
    pub(super) fn finder_view(
        finder: &Finder,
        fixed: Vec<Choice>,
        pick: impl Fn(&mut Self, &Choice, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let row = |id: String, choice: Choice, shown: String| {
            let pick = pick.clone();
            let selector = id.clone();
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector)
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().accent))
                .child(SharedString::from(shown))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.review.finder = None;
                    pick(this, &choice, window, cx);
                    cx.notify();
                }))
        };
        let words = finder.input.read(cx).value();
        let said = match &finder.found {
            None => Some(match finder.sought {
                Sought::Project => tr("Loading projects").to_owned(),
                Sought::Assignee { .. } | Sought::Person { .. } | Sought::Mover { .. } => {
                    tr("Asking…").to_owned()
                }
            }),
            Some(Err(error)) => Some(error.clone()),
            Some(Ok(found)) if found.is_empty() => Some(
                tr(match finder.sought {
                    Sought::Assignee { .. } | Sought::Person { .. } | Sought::Mover { .. } => {
                        "No users found"
                    }
                    Sought::Project if words.trim().is_empty() => "Search for a project to add.",
                    Sought::Project => "No projects found.",
                })
                .to_owned(),
            ),
            Some(Ok(_)) => None,
        };
        let found = finder.found.as_ref().and_then(|found| found.as_ref().ok());
        // Orca takes an id that is typed for a required field, when the search does not give it.
        let typed = words.trim();
        let known = matches!(
            finder.sought,
            Sought::Person { field: Some(_), .. } | Sought::Mover { .. }
        ) && !typed.is_empty()
            && !found.is_some_and(|found| found.iter().any(|one| one.id == typed));
        let known = known.then(|| {
            let choice = Choice {
                id: typed.to_owned(),
                name: typed.to_owned(),
            };
            let shown = trf("Use known user ID \"{}\"", &[typed]);
            row("known-user".to_owned(), choice, shown)
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(Input::new(&finder.input))
            .children(fixed.into_iter().enumerate().map(|(at, choice)| {
                let shown = choice.name.clone();
                row(format!("fixed-{at}"), choice, shown)
            }))
            .children(found.into_iter().flatten().enumerate().map(|(at, choice)| {
                row(format!("found-{at}"), choice.clone(), choice.name.clone())
            }))
            .children(known)
            .when_some(said, |list, said| {
                list.child(
                    div()
                        .px_2()
                        .text_color(muted)
                        .child(SharedString::from(said)),
                )
            })
    }
}
