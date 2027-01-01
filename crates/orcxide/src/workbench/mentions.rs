// Who is offered after an `@`, in which order, and how a login is put in follow Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/pull-request-page/mentions/query.ts
//   src/renderer/src/components/pull-request-page/mentions/options.ts
//   src/renderer/src/components/pull-request-page/mentions/textarea.tsx
//   src/renderer/src/components/github/github-mention-option-filter.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The logins that are offered while an `@` name is typed in a field whose text goes to GitHub.

use std::collections::HashMap;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::github::images::Repository;
use crate::i18n::tr;

/// The most that are offered at once.
const OFFERED: usize = 8;

/// A login that can be named, and why it is offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    login: String,
    source: &'static str,
}

#[derive(Default)]
pub(super) struct State {
    /// By `host/owner/name`: who can be assigned there; none while it is asked.
    assignable: HashMap<String, Option<Vec<String>>>,
    /// The field and the `@` for which Escape closed the list.
    dismissed: Option<(EntityId, usize)>,
    /// The field and the `@` that the chosen row is of, and that row.
    chosen: Option<(EntityId, usize, usize)>,
}

/// What follows the `@` that the cursor is behind, and where that `@` is. An `@` after a letter or a digit of a
/// language with spaces is a part of an address.
fn query_at(value: &str, cursor: usize) -> Option<(usize, &str)> {
    let before = value.get(..cursor)?;
    let named = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let at = before.rfind(|c| !named(c))?;
    if !before[at..].starts_with('@') {
        return None;
    }
    // GitHub links a login that follows CJK text without a space.
    let cjk = |c: char| {
        matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}'
            | '\u{f900}'..='\u{faff}' | '\u{ff01}'..='\u{ff60}')
    };
    let joined = before[..at]
        .chars()
        .next_back()
        .is_some_and(|c| !cjk(c) && (c.is_alphanumeric() || c == '_' || c == '@'));
    (!joined).then(|| (at, &before[at + 1..]))
}

/// The text with `@login` over the `@` at `at` and what follows it up to the cursor, and where the cursor then is.
/// The rest of a login that the cursor is inside goes too.
fn inserted(
    value: &str,
    cursor: usize,
    at: usize,
    login: &str,
    known: &[Candidate],
) -> (String, usize) {
    let after = &value[cursor..];
    let end = after
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(after.len());
    let typed = format!("{}{}", &value[at + 1..cursor], &after[..end]);
    let inside = end > 0
        && known
            .iter()
            .any(|one| one.login.eq_ignore_ascii_case(&typed));
    let space = !inside && after.chars().next().is_some_and(|c| !c.is_whitespace());
    let mut text = format!("{}@{login}", &value[..at]);
    if space {
        text.push(' ');
    }
    let cursor_then = text.len();
    text.push_str(if inside { &after[end..] } else { after });
    (text, cursor_then)
}

/// Those of `known` that hold what was typed, in their order.
fn matching<'a>(known: &'a [Candidate], query: &str) -> Vec<&'a Candidate> {
    let query = query.to_lowercase();
    known
        .iter()
        .filter(|one| one.login.to_lowercase().contains(&query))
        .take(OFFERED)
        .collect()
}

/// The list of one field, while it is shown.
struct Shown {
    at: usize,
    cursor: usize,
    offered: Vec<Candidate>,
    known: Vec<Candidate>,
    active: usize,
}

/// `host/owner/name`.
fn place(repository: &Repository) -> String {
    let Repository { host, owner, name } = repository;
    format!("{host}/{owner}/{name}")
}

impl Workbench {
    /// Everybody who can be named in a text for `repository`: the author of what is open, who said something there,
    /// and who can be assigned.
    fn candidates(&self, repository: &Repository) -> Vec<Candidate> {
        let mut found: Vec<Candidate> = Vec::new();
        let mut add = |login: &str, source: &'static str| {
            let known = found
                .iter()
                .any(|one| one.login.eq_ignore_ascii_case(login));
            if !login.is_empty() && login != "ghost" && !known {
                found.push(Candidate {
                    login: login.to_owned(),
                    source,
                });
            }
        };
        let here = |target: &crate::github::item::Target| Repository::from(target) == *repository;
        let open = self.review.open.as_ref().filter(|open| here(&open.target));
        if let Some((open, detail)) = open.and_then(|open| Some((open, open.detail.as_ref()?))) {
            add(
                &detail.author,
                if open.target.pull {
                    "PR author"
                } else {
                    "Issue author"
                },
            );
            for entry in &detail.entries {
                add(&entry.author, "Commenter");
            }
        }
        if let Some(pull) = self.shown_pull().filter(|pull| here(&pull.target)) {
            let threads = pull.threads.iter().flat_map(|thread| &thread.comments);
            for author in pull.comments.iter().map(|entry| &entry.author) {
                add(author, "Commenter");
            }
            for (author, _) in threads {
                add(author, "Commenter");
            }
        }
        if let Some(Some(people)) = self.review.mentions.assignable.get(&place(repository)) {
            for login in people {
                add(login, "Team member");
            }
        }
        found
    }

    /// Ask once who can be assigned in `repository`.
    fn ask_assignable(&mut self, repository: &Repository, cx: &Context<Self>) {
        let place = place(repository);
        if self.review.mentions.assignable.contains_key(&place) {
            return;
        }
        self.review.mentions.assignable.insert(place.clone(), None);
        let gh = self.gh_at(std::env::temp_dir());
        let (host, path) = (
            repository.host.clone(),
            format!(
                "repos/{}/{}/assignees?per_page=100",
                repository.owner, repository.name
            ),
        );
        let asking = cx.background_spawn(async move {
            let found = gh.json(&["api", "--hostname", &host, &path])?;
            let found = found.as_array().into_iter().flatten();
            let logins = found.filter_map(|one| one["login"].as_str());
            Ok::<_, String>(logins.map(crate::github::item::clean).collect::<Vec<_>>())
        });
        cx.spawn(async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(logins) => this.review.mentions.assignable.insert(place, Some(logins)),
                    // Asked again at the next `@`.
                    Err(_) => this.review.mentions.assignable.remove(&place),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The list of `input`, whose text goes to `repository`, while there is one to show.
    fn mention_list(
        &self,
        input: &Entity<TextareaState>,
        repository: &Repository,
        cx: &App,
    ) -> Option<Shown> {
        let field = input.read(cx);
        let (value, cursor) = (field.value(), field.cursor());
        let (at, query) = query_at(&value, cursor)?;
        if self.review.mentions.dismissed == Some((input.entity_id(), at)) {
            return None;
        }
        let known = self.candidates(repository);
        let offered: Vec<Candidate> = matching(&known, query).into_iter().cloned().collect();
        let active = self
            .review
            .mentions
            .chosen
            .filter(|(field, from, _)| (*field, *from) == (input.entity_id(), at))
            .map_or(0, |(.., row)| row.min(offered.len().saturating_sub(1)));
        (!offered.is_empty()).then_some(Shown {
            at,
            cursor,
            offered,
            known,
            active,
        })
    }

    /// Put the login of the row `row` of the list of `input` into it.
    fn put_mention(
        &mut self,
        input: &Entity<TextareaState>,
        repository: &Repository,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.mention_list(input, repository, cx) else {
            return;
        };
        let Some(one) = shown.offered.get(row) else {
            return;
        };
        let value = input.read(cx).value();
        let (text, cursor) = inserted(&value, shown.cursor, shown.at, &one.login, &shown.known);
        // Only what changes is replaced, so that it is one step of undo.
        let kept = value.len() - shown.cursor;
        let kept = kept.min(text.len() - cursor);
        let put = text[shown.at..text.len() - kept].to_owned();
        let until = value.len() - kept;
        input.update(cx, |input, cx| {
            input.set_selected_range(shown.at..until, cx);
            input.replace(put, window, cx);
            input.set_selected_range(cursor..cursor, cx);
        });
        self.review.mentions.dismissed = Some((input.entity_id(), shown.at));
        cx.notify();
    }

    /// Give the keys of the list to it while it is shown, and draw it under the field.
    pub(super) fn with_mentions(
        &self,
        field: Div,
        input: &Entity<TextareaState>,
        repository: &Repository,
        cx: &Context<Self>,
    ) -> Div {
        let step = |by: isize| {
            let (input, repository) = (input.clone(), repository.clone());
            move |this: &mut Self, cx: &mut Context<Self>| {
                let Some(shown) = this.mention_list(&input, &repository, cx) else {
                    return;
                };
                let rows = shown.offered.len().cast_signed();
                let row = (shown.active.cast_signed() + by).rem_euclid(rows);
                this.review.mentions.chosen =
                    Some((input.entity_id(), shown.at, row.cast_unsigned()));
                cx.stop_propagation();
                cx.notify();
            }
        };
        let take = || {
            let (input, repository) = (input.clone(), repository.clone());
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if let Some(shown) = this.mention_list(&input, &repository, cx) {
                    cx.stop_propagation();
                    this.put_mention(&input, &repository, shown.active, window, cx);
                }
            }
        };
        let (up, down) = (step(-1), step(1));
        let (entered, tabbed) = (take(), take());
        let (escaped, typed) = (input.clone(), input.clone());
        let (of_escaped, of_typed) = (repository.clone(), repository.clone());
        let list = self.mention_list(input, repository, cx).map(|shown| {
            let theme = cx.theme();
            let rows = shown.offered.iter().enumerate().map(|(row, one)| {
                let (input, repository) = (input.clone(), repository.clone());
                div()
                    .id(("mention", row))
                    .debug_selector(move || format!("mention-{row}"))
                    .flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(row == shown.active, |row| row.bg(theme.accent))
                    .child(format!("@{}", one.login))
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(tr(one.source)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.put_mention(&input, &repository, row, window, cx);
                        }),
                    )
            });
            let (input, at) = (input.entity_id(), shown.at);
            div()
                .flex()
                .flex_col()
                .p_1()
                .border_1()
                .border_color(theme.border)
                .rounded_md()
                .bg(theme.popover)
                .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                    this.review.mentions.dismissed = Some((input, at));
                    cx.notify();
                }))
                .children(rows)
        });
        field
            .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| up(this, cx)))
            .capture_action(cx.listener(move |this, _: &MoveDown, _, cx| down(this, cx)))
            .capture_action(cx.listener(move |this, _: &Enter, window, cx| {
                entered(this, window, cx);
            }))
            .capture_action(cx.listener(move |this, _: &IndentInline, window, cx| {
                tabbed(this, window, cx);
            }))
            .capture_action(cx.listener(move |this, _: &Escape, _, cx| {
                if let Some(shown) = this.mention_list(&escaped, &of_escaped, cx) {
                    this.review.mentions.dismissed = Some((escaped.entity_id(), shown.at));
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_key_up(cx.listener(move |this, _, _, cx| {
                let field = typed.read(cx);
                if query_at(&field.value(), field.cursor()).is_some() {
                    this.ask_assignable(&of_typed, cx);
                }
                // The list is drawn from the field.
                cx.notify();
            }))
            .children(list)
    }
}

#[cfg(test)]
mod tests {
    use super::{Candidate, inserted, matching, query_at};

    fn known(logins: &[&str]) -> Vec<Candidate> {
        let one = |login: &&str| Candidate {
            login: (*login).to_owned(),
            source: "Commenter",
        };
        logins.iter().map(one).collect()
    }

    #[test]
    fn a_name_is_typed_after_an_at_that_starts_a_word() {
        assert_eq!(query_at("@oc", 3), Some((0, "oc")));
        assert_eq!(query_at("see (@", 6), Some((5, "")));
        assert_eq!(query_at("見て@oc", "見て@oc".len()), Some((6, "oc")));
        assert_eq!(query_at("a@b.com", 3), None);
        assert_eq!(query_at("@oc ", 4), None);
        assert_eq!(query_at("plain", 5), None);
    }

    #[test]
    fn a_login_is_put_over_what_was_typed() {
        let people = known(&["octocat", "other"]);
        assert_eq!(
            inserted("hi @oc", 6, 3, "octocat", &people),
            ("hi @octocat".to_owned(), 11)
        );
        // The cursor is inside a login that is whole.
        assert_eq!(
            inserted("@octocat!", 3, 0, "other", &people),
            ("@other!".to_owned(), 6)
        );
        // Another word behind the cursor stays.
        assert_eq!(
            inserted("@octplease", 4, 0, "octocat", &people),
            ("@octocat please".to_owned(), 9)
        );
        let found: Vec<_> = matching(&people, "CAT")
            .into_iter()
            .map(|one| one.login.as_str())
            .collect();
        assert_eq!(found, ["octocat"]);
    }
}
