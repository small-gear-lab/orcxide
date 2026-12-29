//! Which comments of a pull request are listed, and in what order.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/shared/source-control/review-comments/pr-comment-audience.ts`,
//! `src/shared/source-control/review-comments/pr-bot-author-overrides.ts`,
//! `src/renderer/src/lib/source-control/review/comments/pr-comment-action-state.ts`,
//! `src/renderer/src/components/right-sidebar/checks-panel/comments/comments-list.tsx` and
//! `src/renderer/src/components/right-sidebar/checks-panel/comments/comments-list-header-controls.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, IconName, Selectable as _, Sizable as _};
use gpui_kit::*;

use super::view::pull_avatar;
use crate::github::branch::Pull;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::web_picture::by;

/// The most logins that are kept as marked, and the longest login.
const MARKED: usize = 500;
const LOGIN: usize = 255;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Audience {
    #[default]
    All,
    Human,
    Bot,
}

/// How the comments are listed.
#[derive(Default)]
pub(super) struct Shown {
    pub(super) audience: Audience,
    /// In the order they were written, rather than grouped by what still waits.
    timeline: bool,
    /// The resolved conversations of the groups are unfolded.
    resolved: bool,
}

fn login(author: &str) -> String {
    if author.len() > LOGIN {
        return String::new();
    }
    author.trim().to_lowercase()
}

/// Whether the name alone says that a program writes under it.
fn named_as_bot(author: &str) -> bool {
    // Review services that GitHub reports as users.
    const KNOWN: [&str; 16] = [
        "chatgpt-codex-connector",
        "codex-connector",
        "qodo",
        "coderabbit",
        "codium",
        "sonarcloud",
        "sonarqube",
        "sourcery-ai",
        "deepsource",
        "snyk",
        "codecov",
        "greptile",
        "ellipsis",
        "graphite-app",
        "reviewer-gpt",
        "-reviewer",
    ];
    let name = login(author);
    let word = name
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|part| part == "bot");
    word || name.ends_with("[bot]")
        || name.ends_with("bot")
        || ["automation", "actions", "renovate", "dependabot"]
            .iter()
            .chain(&KNOWN)
            .any(|one| name.contains(one))
}

/// Who counts as a bot: what the forge says, what the name says and what the reader marked.
struct Bots<'a> {
    said: Vec<&'a str>,
    marked: &'a [String],
}

impl Bots<'_> {
    fn is(&self, author: &str) -> bool {
        self.marked.contains(&login(author)) || self.said.contains(&author) || named_as_bot(author)
    }

    fn lists(&self, audience: Audience, author: &str) -> bool {
        match audience {
            Audience::All => true,
            Audience::Human => !self.is(author),
            Audience::Bot => self.is(author),
        }
    }
}

/// The marked logins with that of `author` among them or not.
fn marked(mut logins: Vec<String>, author: &str, bot: bool) -> Vec<String> {
    let author = login(author);
    if author.is_empty() {
        return logins;
    }
    logins.retain(|one| *one != author);
    if bot && logins.len() < MARKED {
        logins.push(author);
        logins.sort();
    }
    logins
}

/// A conversation on a line, or a comment on the whole, by where it is in the pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Thread(usize),
    Comment(usize),
}

/// What is listed: under "Needs review", the other comments, and the resolved ones; all in the first for a timeline.
#[derive(Debug, Default, PartialEq, Eq)]
struct Listed {
    open: Vec<Item>,
    conversation: Vec<Item>,
    resolved: Vec<Item>,
}

fn listed(pull: &Pull, audience: Audience, bots: &Bots, timeline: bool) -> Listed {
    // When it began, when it was last added to, and which it is.
    let mut all: Vec<(&str, &str, Item)> = Vec::new();
    for (at, thread) in pull.threads.iter().enumerate() {
        let mut said = thread.comments.iter();
        if said.any(|(author, _)| bots.lists(audience, author)) {
            all.push((&thread.when, &thread.last, Item::Thread(at)));
        }
    }
    for (at, said) in pull.comments.iter().enumerate() {
        if bots.lists(audience, &said.author) {
            all.push((&said.when, &said.when, Item::Comment(at)));
        }
    }
    let mut listed = Listed::default();
    if timeline {
        all.sort_by(|a, b| a.0.cmp(b.0));
        listed.open = all.into_iter().map(|one| one.2).collect();
        return listed;
    }
    all.sort_by(|a, b| b.1.cmp(a.1));
    for (_, _, item) in all {
        match item {
            Item::Thread(at) if pull.threads[at].resolved => listed.resolved.push(item),
            Item::Thread(_) => listed.open.push(item),
            Item::Comment(_) => listed.conversation.push(item),
        }
    }
    listed
}

impl Workbench {
    fn comment_bots<'a>(&'a self, pull: &'a Pull) -> Bots<'a> {
        let said = pull.threads.iter().flat_map(|thread| &thread.bots);
        Bots {
            said: said.map(String::as_str).collect(),
            marked: &self.kept.view.bot_authors,
        }
    }

    /// Whether what `author` wrote is among the comments that are listed.
    pub(super) fn comment_listed(&self, pull: &Pull, author: &str) -> bool {
        self.comment_bots(pull)
            .lists(self.checks.comments.audience, author)
    }

    /// Who wrote a comment, said to be a bot when counted as one, as Orca says it
    /// (`src/renderer/src/components/right-sidebar/checks-panel/comments/comment-row.tsx`). `id` names the comment.
    pub(super) fn comment_author(&self, pull: &Pull, author: &str, id: &str, cx: &App) -> Div {
        let selector = format!("bot-{id}");
        let badge = self.comment_bots(pull).is(author).then(|| {
            div()
                .debug_selector(move || selector)
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .child(tr("bot"))
        });
        by(&pull_avatar(pull, author), author, author.to_owned(), cx).children(badge)
    }

    fn mark_bot(&mut self, author: &str, bot: bool, cx: &mut Context<Self>) {
        let logins = marked(self.kept.view.bot_authors.clone(), author, bot);
        self.arrange_window(|view| view.bot_authors = logins, cx);
    }

    /// The menu of a comment that marks its author, for those the name does not give away.
    pub(super) fn author_menu(
        &self,
        id: &str,
        author: &str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let overridden = self.kept.view.bot_authors.contains(&login(author));
        if login(author).is_empty() || (!overridden && named_as_bot(author)) {
            return None;
        }
        let workbench = cx.weak_entity();
        let author = author.to_owned();
        let selector = format!("comment-menu-{id}");
        let for_test = id.to_owned();
        let menu = Button::new(SharedString::from(selector))
            .debug_selector(move || format!("comment-menu-{for_test}"))
            .ghost()
            .xsmall()
            .icon(IconName::Ellipsis)
            .dropdown_menu(move |menu, _, _| {
                let label = if overridden {
                    tr("Unmark author as bot")
                } else {
                    tr("Mark author as bot")
                };
                let (workbench, author) = (workbench.clone(), author.clone());
                menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.mark_bot(&author, !overridden, cx);
                    });
                }))
            });
        Some(div().child(menu).into_any_element())
    }

    /// The menu of the list: grouped, or as a timeline.
    pub(super) fn comment_view_menu(&self, cx: &Context<Self>) -> Div {
        let workbench = cx.weak_entity();
        let timeline = self.checks.comments.timeline;
        let menu = Button::new("comments-view")
            .debug_selector(|| "comments-view".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::Settings2)
            .tooltip(tr("Comment display options"))
            .dropdown_menu(move |menu, _, _| {
                [(tr("Grouped"), false), (tr("Timeline"), true)]
                    .into_iter()
                    .fold(menu.label(tr("View")), |menu, (label, chosen)| {
                        let workbench = workbench.clone();
                        let item = PopupMenuItem::new(label).checked(chosen == timeline);
                        menu.item(item.on_click(move |_, _, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.checks.comments.timeline = chosen;
                                cx.notify();
                            });
                        }))
                    })
            });
        div().child(menu)
    }

    /// "All", "Humans" and "Bots" with how many comments each has.
    fn audience_tabs(&self, pull: &Pull, cx: &Context<Self>) -> Div {
        let bots = self.comment_bots(pull);
        let authors = pull.threads.iter().flat_map(|thread| &thread.comments);
        let authors: Vec<&str> = authors
            .map(|(author, _)| author.as_str())
            .chain(pull.comments.iter().map(|said| said.author.as_str()))
            .collect();
        let tabs = [
            (Audience::All, tr("All"), "comments-all"),
            (Audience::Human, tr("Humans"), "comments-humans"),
            (Audience::Bot, tr("Bots"), "comments-bots"),
        ];
        let chosen = self.checks.comments.audience;
        div()
            .flex()
            .gap_1()
            .children(tabs.map(|(audience, label, selector)| {
                let count = authors.iter().filter(|a| bots.lists(audience, a)).count();
                Button::new(selector)
                    .debug_selector(move || selector.to_owned())
                    .ghost()
                    .xsmall()
                    .selected(audience == chosen)
                    .label(format!("{label} {count}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.checks.comments.audience = audience;
                        cx.notify();
                    }))
            }))
    }

    fn comment_item(&self, pull: &Pull, item: Item, cx: &Context<Self>) -> Div {
        match item {
            Item::Thread(at) => self.thread_shown(pull, at, &pull.threads[at], cx),
            Item::Comment(at) => self.said_shown(pull, at, &pull.comments[at], cx),
        }
    }

    /// The tabs and the comments under the heading.
    pub(super) fn comment_list(&self, pull: &Pull, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let list = div().flex().flex_col().gap_2();
        if pull.threads.is_empty() && pull.comments.is_empty() {
            return list;
        }
        let shown = &self.checks.comments;
        let bots = self.comment_bots(pull);
        let listed = listed(pull, shown.audience, &bots, shown.timeline);
        let list = list.child(self.audience_tabs(pull, cx));
        if listed == Listed::default() {
            let nothing = match shown.audience {
                Audience::Bot => tr("No bot comments."),
                Audience::Human => tr("No human comments."),
                Audience::All => tr("No comments yet."),
            };
            return list.child(div().text_color(muted).child(nothing));
        }
        let items = |of: Vec<Item>| {
            of.into_iter()
                .map(|item| self.comment_item(pull, item, cx))
                .collect::<Vec<_>>()
        };
        let waiting = (!shown.timeline && !listed.open.is_empty()).then(|| {
            let count = listed.open.len().to_string();
            div()
                .text_color(muted)
                .child(trf("Needs review · {}", &[&count]))
        });
        let resolved = (!listed.resolved.is_empty()).then(|| {
            let count = listed.resolved.len().to_string();
            Button::new("comments-resolved")
                .debug_selector(|| "comments-resolved".to_owned())
                .ghost()
                .xsmall()
                .icon(if shown.resolved {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .label(trf("Resolved · {}", &[&count]))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.checks.comments.resolved = !this.checks.comments.resolved;
                    cx.notify();
                }))
        });
        let unfolded = if shown.resolved {
            listed.resolved
        } else {
            Vec::new()
        };
        list.children(waiting)
            .children(items(listed.open))
            .children(items(listed.conversation))
            .children(resolved.map(|button| div().flex().child(button)))
            .children(items(unfolded))
    }
}

#[cfg(test)]
mod tests {
    use super::{Audience, Bots, marked, named_as_bot};

    #[test]
    fn bots_are_known_by_name_or_by_mark() {
        for name in [
            "github-actions",
            "renovate[bot]",
            "coderabbitai",
            "my-bot-2",
            "Dependabot",
        ] {
            assert!(named_as_bot(name), "{name}");
        }
        for name in ["ana", "botanist", "robotics-lab"] {
            assert!(!named_as_bot(name), "{name}");
        }
        let logins = marked(Vec::new(), " Ana ", true);
        assert_eq!(logins, ["ana"]);
        let bots = Bots {
            said: vec!["helper"],
            marked: &logins,
        };
        assert!(bots.lists(Audience::Bot, "Ana") && bots.lists(Audience::Bot, "helper"));
        assert!(bots.lists(Audience::Human, "ben"));
        assert_eq!(marked(logins, "ANA", false), Vec::<String>::new());
    }
}
