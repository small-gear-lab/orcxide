//! Which comments of a pull request are listed, and in what order.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/shared/source-control/review-comments/pr-comment-audience.ts`,
//! `src/shared/github/comments/pr-comment-mutability.ts`,
//! `src/renderer/src/components/right-sidebar/checks-panel/comments/comment-controls.tsx`,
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
use crate::github::hosted::Provider;
use crate::github::item::{Entry, EntryKind};
use crate::github::write::Write;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::web_picture::by;
use crate::workbench::write::Field;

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

/// A page that a browser can be given.
fn web_address(url: &str) -> Option<String> {
    url.starts_with("https://").then(|| url.to_owned())
}

/// The number and the words of a comment that can be changed or taken away: one on the whole of a pull request of
/// GitHub, not a review nor a comment on a line. Ported from Orca's `isMutablePRConversationComment`.
pub(super) fn mutable(pull: &Pull, said: &Entry) -> Option<(u64, String)> {
    if pull.provider != Provider::GitHub || said.kind != EntryKind::Comment {
        return None;
    }
    let number = said.url.rsplit_once("#issuecomment-")?.1.parse().ok()?;
    Some((number, said.body.clone()))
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

    /// The menu of a comment: to its page; to change or take away one that can be, by its number and words; and to
    /// mark an author that the name does not give away.
    pub(super) fn comment_menu(
        &self,
        id: &str,
        author: &str,
        url: &str,
        mutable: Option<(u64, String)>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let overridden = self.kept.view.bot_authors.contains(&login(author));
        let marks = !login(author).is_empty() && (overridden || !named_as_bot(author));
        let url = web_address(url);
        if !marks && url.is_none() && mutable.is_none() {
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
            .dropdown_menu(move |mut menu, _, _| {
                if let Some(url) = url.clone() {
                    let item = PopupMenuItem::new(tr("Go to comment"));
                    menu = menu.item(item.on_click(move |_, _, cx| cx.open_url(&url)));
                }
                if let Some((number, body)) = mutable.clone() {
                    if url.is_some() {
                        menu = menu.separator();
                    }
                    let (edits, deletes) = (workbench.clone(), workbench.clone());
                    let words = body.clone();
                    let edit = PopupMenuItem::new(tr("Edit"));
                    menu = menu.item(edit.on_click(move |_, window, cx| {
                        let _ = edits.update(cx, |this, cx| {
                            this.edit_comment(number, &words, window, cx);
                        });
                    }));
                    let delete = PopupMenuItem::new(tr("Delete"));
                    menu = menu.item(delete.on_click(move |_, window, cx| {
                        let body = body.clone();
                        let _ = deletes.update(cx, |this, cx| {
                            this.delete_comment(number, body, window, cx);
                        });
                    }));
                }
                if !marks {
                    return menu;
                }
                if url.is_some() || mutable.is_some() {
                    menu = menu.separator();
                }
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

    /// Change the words of the comment of `number` where it stands.
    fn edit_comment(
        &mut self,
        number: u64,
        words: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.shown_pull().map(|pull| pull.target.clone()) else {
            return;
        };
        let field = self.text_field(Field::CommentEdit(target, number), window, cx);
        let words = words.to_owned();
        field.update(cx, |input, cx| {
            input.set_value(words, window, cx);
            input.focus(window, cx);
        });
        self.checks.editing = Some(number);
        cx.notify();
    }

    fn delete_comment(
        &mut self,
        id: u64,
        was: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.shown_pull().map(|pull| pull.target.clone()) else {
            return;
        };
        let write = Write::DeleteComment { target, id, was };
        self.ask_write(write, self.checks.directory.clone(), window, cx);
    }

    /// The field that holds the new words of a comment, with its buttons.
    pub(super) fn comment_editor(
        &self,
        pull: &Pull,
        id: u64,
        was: &str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let key = Field::CommentEdit(pull.target.clone(), id);
        let input = self.review.texts.get(&key)?;
        let target = pull.target.clone();
        let was = was.to_owned();
        let cancel = Button::new("comment-edit-cancel")
            .ghost()
            .xsmall()
            .label(tr("Cancel"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.checks.editing = None;
                cx.notify();
            }));
        let save = Button::new("comment-edit-save")
            .debug_selector(|| "comment-edit-save".to_owned())
            .xsmall()
            .label(tr("Save"))
            .on_click(cx.listener(move |this, _, window, cx| {
                let body = this.written(&key, cx);
                let body = body.trim();
                // Nothing is sent that would change nothing, or leave nothing.
                if body.is_empty() || body == was.trim() {
                    this.checks.editing = None;
                    cx.notify();
                    return;
                }
                let write = Write::EditComment {
                    target: target.clone(),
                    id,
                    body: body.to_owned(),
                };
                this.ask_write(write, this.checks.directory.clone(), window, cx);
            }));
        let field = Self::github_field(input, Some((&pull.target).into()), cx);
        let edited = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(field)
            .child(div().flex().justify_end().gap_1().child(cancel).child(save));
        Some(edited.into_any_element())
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
