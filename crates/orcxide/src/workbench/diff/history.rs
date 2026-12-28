// The menu of what is compared and its commits follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/source-control/panel/change-scope-menu.tsx
//   src/renderer/src/components/right-sidebar/source-control/panel/change-scope.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the files are compared with: the last commit, all changes of the branch, or one commit of the history.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Commit, HISTORY_LIMIT, History, Scope};

use crate::i18n::tr;
use crate::workbench::Workbench;
use crate::workbench::past::time_ago;

/// With more commits than this there is a field to filter them.
const FILTERED: usize = 10;

/// The history, as far as it is shown.
#[derive(Default)]
pub(in crate::workbench) struct Log {
    /// The menu is open.
    pub(super) open: bool,
    /// What `git` listed; nothing before it answered.
    pub(in crate::workbench) read: Option<Result<History, SharedString>>,
    /// The commit whose changes are shown.
    pub(super) picked: Option<Commit>,
    /// The picked commit is of the graph, and need not be among those listed here.
    elsewhere: bool,
    /// What the menu of a commit last has to say.
    pub(super) said: Option<SharedString>,
    /// Set while a base is chosen, in place of the commits.
    pub(super) bases: Option<super::base::Bases>,
}

impl Log {
    /// Whether the history is to be read with the changes.
    pub(super) const fn wanted(&self) -> bool {
        self.open || self.picked.is_some()
    }
}

/// The commits that have `query` in their subject or author, or whose name starts with it.
fn found<'a>(commits: &'a [Commit], query: &str) -> Vec<&'a Commit> {
    let query = query.trim().to_lowercase();
    commits
        .iter()
        .filter(|commit| {
            query.is_empty()
                || commit.subject.to_lowercase().contains(&query)
                || commit.author.to_lowercase().contains(&query)
                || commit.id.as_str().starts_with(&query)
        })
        .collect()
}

fn meta(commit: &Commit) -> String {
    let age = time_ago(commit.when, crate::workbench::now());
    format!("{} · {} · {age}", commit.short, commit.author)
}

impl Workbench {
    fn show_scope(&mut self, scope: Scope, picked: Option<Commit>) {
        self.diff.scope = scope;
        self.diff.log.picked = picked;
        self.diff.log.elsewhere = false;
        self.diff.log.open = false;
    }

    pub(in crate::workbench) fn pick_scope(
        &mut self,
        scope: Scope,
        picked: Option<Commit>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.show_scope(scope, picked);
        self.read_changes(window, cx);
        cx.notify();
    }

    /// Show what a commit of the graph changed, which may be of another branch.
    pub(in crate::workbench) fn pick_commit_elsewhere(
        &mut self,
        commit: Commit,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.pick_scope(Scope::Commit(commit.id), Some(commit), window, cx);
        self.diff.log.elsewhere = true;
    }

    pub(in crate::workbench) fn toggle_history(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.diff.log.open = !self.diff.log.open;
        self.diff.log.bases = None;
        self.diff.log.said = None;
        if self.diff.log.open {
            self.read_changes(window, cx);
        }
        cx.notify();
    }

    /// Take what was read, and leave a commit that is no longer in the history.
    pub(super) fn take_history(
        &mut self,
        read: Result<History, SharedString>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let gone = match (&self.diff.log.picked, &read) {
            // Only a whole list proves that it is not there.
            (Some(picked), Ok(history)) if !self.diff.log.elsewhere => {
                history.commits.len() < HISTORY_LIMIT
                    && !history.commits.iter().any(|c| c.id == picked.id)
            }
            _ => false,
        };
        self.diff.log.read = Some(read);
        if gone {
            self.show_scope(Scope::Uncommitted, None);
            self.read_changes(window, cx);
        }
    }

    /// One thing that can be compared with: a mark when it is the chosen one, its name and what more is known.
    fn scope_row(
        &self,
        id: impl Into<ElementId>,
        name: SharedString,
        detail: Option<String>,
        picked: (Scope, Option<Commit>),
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let chosen = self.diff.scope == picked.0;
        div()
            .id(id)
            .flex()
            .flex_none()
            .gap_1()
            .px_1()
            .py_0p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(div().w_4().flex_none().pt_0p5().when(chosen, |mark| {
                mark.child(Icon::new(IconName::Check).size_3p5())
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(name)
                    .children(detail.map(|detail| {
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(detail)
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick_scope(picked.0, picked.1.clone(), window, cx);
            }))
    }

    fn commit_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| {
            div()
                .px_1()
                .text_xs()
                .text_color(muted)
                .child(tr(text))
                .into_any_element()
        };
        let history = match &self.diff.log.read {
            None => return vec![note("Loading commits…")],
            Some(Err(_)) => {
                let retry = div()
                    .id("retry-commits")
                    .px_1()
                    .cursor_pointer()
                    .child(tr("Retry"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.diff.log.read = None;
                        this.read_changes(window, cx);
                        cx.notify();
                    }));
                return vec![note("Couldn't load commits."), retry.into_any_element()];
            }
            Some(Ok(history)) => history,
        };
        let filter = self.diff.fields.as_ref().map(|f| &f.filter);
        let query = filter.map_or_default(|f| f.read(cx).value());
        let label = if history.of_branch {
            "Commits on this branch"
        } else {
            "Recent commits"
        };
        let mut rows = vec![note(label)];
        if history.commits.len() > FILTERED || !query.is_empty() {
            rows.extend(filter.map(|f| Input::new(f).into_any_element()));
        }
        let shown = found(&history.commits, &query);
        if shown.is_empty() {
            rows.push(note(if !query.trim().is_empty() {
                "No matching commits"
            } else if history.of_branch {
                "No commits on this branch yet"
            } else {
                "No commits yet"
            }));
        }
        rows.extend(shown.into_iter().enumerate().map(|(index, commit)| {
            let picked = (Scope::Commit(commit.id), Some(commit.clone()));
            let name = commit.subject.clone().into();
            let (workbench, of_menu) = (cx.weak_entity(), commit.clone());
            self.scope_row(("commit", index), name, Some(meta(commit)), picked, cx)
                .debug_selector(move || format!("commit-{index}"))
                .context_menu(move |menu, _, _| Self::commit_menu(&workbench, &of_menu, menu))
                .into_any_element()
        }));
        rows
    }

    /// The button that says what is compared, and under it the menu to choose from.
    pub(super) fn scope_menu(&self, cx: &Context<Self>) -> Div {
        let log = &self.diff.log;
        let name: SharedString = match (self.diff.scope, &log.picked) {
            (Scope::Uncommitted | Scope::Inside { .. }, _) => tr("Uncommitted").into(),
            (Scope::Branch | Scope::Upstream, _) => tr("All changes").into(),
            (Scope::Commit(_), picked) => {
                picked.as_ref().map_or_default(|c| c.subject.clone().into())
            }
        };
        let trigger = div()
            .id("change-scope")
            .debug_selector(|| "change-scope".to_owned())
            .flex()
            .items_center()
            .min_w_0()
            .gap_1()
            .px_1()
            .rounded_md()
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(
                div()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(name),
            )
            .child(Icon::new(IconName::ChevronDown).size_3p5())
            .on_click(cx.listener(|this, _, window, cx| this.toggle_history(window, cx)));
        let refresh = div()
            .id("refresh-changes")
            .flex_none()
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::RefreshCw).size_3p5())
            .on_click(cx.listener(|this, _, window, cx| this.read_changes(window, cx)));
        let graph = div()
            .id("open-graph")
            .debug_selector(|| "open-graph".to_owned())
            .flex_none()
            .cursor_pointer()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(tr("Graph"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_graph(window, cx);
            }));
        let menu = log.open.then(|| {
            let fixed = [
                ("All changes", self.branch_scope()),
                ("Uncommitted", Scope::Uncommitted),
            ];
            let fixed = fixed.into_iter().map(|(name, scope)| {
                self.scope_row(name, tr(name).into(), None, (scope, None), cx)
                    .into_any_element()
            });
            div()
                .id("change-scope-menu")
                .flex()
                .flex_col()
                .flex_none()
                .max_h_80()
                .overflow_y_scroll()
                .p_1()
                .gap_0p5()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .children(fixed)
                .children(self.change_base_row(cx))
                .children(
                    log.bases
                        .as_ref()
                        .map_or_else(|| self.commit_rows(cx), |bases| self.base_rows(bases, cx)),
                )
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(trigger)
                    .child(div().flex_1())
                    .child(graph)
                    .child(refresh),
            )
            .children(menu)
            .children(log.said.clone().map(|said| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(said)
            }))
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{Commit, CommitId};

    use super::found;

    #[test]
    fn commits_are_found_by_subject_author_and_name() {
        let commit = |name: &str, subject: &str, author: &str| Commit {
            id: CommitId::new(&name.repeat(40)).expect("a name"),
            short: name.repeat(7),
            subject: subject.to_owned(),
            author: author.to_owned(),
            when: 0,
        };
        let commits = [
            commit("a", "Add the Menu", "Ann"),
            commit("b", "Fix", "Bob"),
        ];
        let subjects = |query| -> Vec<&str> {
            let found = found(&commits, query);
            found.into_iter().map(|c| c.subject.as_str()).collect()
        };
        assert_eq!(subjects(" menu "), ["Add the Menu"]);
        assert_eq!(subjects("bob"), ["Fix"]);
        assert_eq!(subjects("aaaa"), ["Add the Menu"]);
        assert_eq!(subjects(""), ["Add the Menu", "Fix"]);
        assert_eq!(subjects("zzz"), [] as [&str; 0]);
    }
}
