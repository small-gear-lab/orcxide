// What can be changed on the page of an issue or pull request follows Orca (https://github.com/stablyai/orca), commit
// 9e2ada721b08:
//   src/renderer/src/components/github-item-dialog/
//   src/renderer/src/components/github-project/slug-dialog/
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Changing an issue or pull request from its page: its texts, what is given to it by name, reactions and comments on
//! the lines of its change. All of it is shown and asked about first.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::review::Open;
use super::write::Field;
use crate::github::item::{Detail, REACTIONS, Reaction, Target};
use crate::github::write::{Given, Write};
use crate::i18n::{tr, trf};

/// A line of the change that a comment is being written on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OnLine {
    pub(super) path: String,
    pub(super) line: u32,
    /// A line that the change takes away, which has its number before it.
    pub(super) old: bool,
    /// The first line of a range that ends with this one, and whether that is a line the change takes away.
    pub(super) start: Option<(u32, bool)>,
}

impl OnLine {
    fn said(&self) -> String {
        match self.start {
            Some((start, _)) => format!("{}:{start}-{}", self.path, self.line),
            None => format!("{}:{}", self.path, self.line),
        }
    }
}

impl Workbench {
    /// Ask about `write` for the item that is shown.
    fn ask_item_write(&mut self, write: Write, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.review.open else {
            return;
        };
        let directory = open.directory.clone();
        self.ask_write(write, directory, window, cx);
    }

    /// Put the title and the description into fields, to be changed.
    pub(super) fn edit_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.review.open else {
            return;
        };
        let Some(detail) = &open.detail else {
            return;
        };
        let target = open.target.clone();
        let (title, body) = (detail.title.clone(), detail.body.clone());
        self.line_field(Field::PullTitle(target.clone()), window, cx)
            .update(cx, |input, cx| input.set_value(title, window, cx));
        self.text_field(Field::EditBody(target), window, cx)
            .update(cx, |input, cx| input.set_value(body, window, cx));
        if let Some(open) = &mut self.review.open {
            open.editing = true;
        }
        cx.notify();
    }

    pub(super) fn save_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.review.open else {
            return;
        };
        let Some(detail) = &open.detail else {
            return;
        };
        let target = open.target.clone();
        let title = self.written(&Field::PullTitle(target.clone()), cx);
        let title = title.trim().to_owned();
        if title.is_empty() {
            return self.tell(tr("Write a title first"), cx);
        }
        let body = self.written(&Field::EditBody(target.clone()), cx);
        let title = (title != detail.title).then(|| (detail.title.clone(), title));
        let body = (body != detail.body).then(|| (detail.body.clone(), body));
        if title.is_none() && body.is_none() {
            if let Some(open) = &mut self.review.open {
                open.editing = false;
            }
            return cx.notify();
        }
        let write = Write::Edit {
            target,
            title,
            body,
        };
        self.ask_item_write(write, window, cx);
    }

    /// The fields that take the place of the page while the texts are changed.
    pub(super) fn item_editor(&self, open: &Open, cx: &Context<Self>) -> Div {
        let title = self
            .review
            .lines
            .get(&Field::PullTitle(open.target.clone()));
        let body = self.review.texts.get(&Field::EditBody(open.target.clone()));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(tr("Title"))
            .children(title.map(Input::new))
            .child(tr("Description"))
            .children(body.map(|input| Self::github_field(input, Some((&open.target).into()), cx)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("item-edit-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(open) = &mut this.review.open {
                                    open.editing = false;
                                    cx.notify();
                                }
                            },
                        )),
                    )
                    .child(
                        button("item-save", tr("Save"), true, cx)
                            .debug_selector(|| "item-save".to_owned())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_item(window, cx)),
                            ),
                    ),
            )
    }

    /// The buttons that change the item: its texts, labels, assignees and reviewers.
    pub(super) fn item_changes(open: &Open, detail: &Detail, cx: &Context<Self>) -> Div {
        let edit = button("item-edit", tr("Edit"), false, cx)
            .debug_selector(|| "item-edit".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.edit_item(window, cx)));
        let labels = Self::given_menu(
            "item-labels",
            tr("Labels"),
            Given::Labels,
            (&detail.labels_offered, &detail.labels),
            open,
            cx,
        );
        let assignees = Self::given_menu(
            "item-assignees",
            tr("Assignees"),
            Given::Assignees,
            (&detail.people, &detail.assignees),
            open,
            cx,
        );
        let reviewers = open.target.pull.then(|| {
            // Nobody reviews their own.
            let others: Vec<String> = detail
                .people
                .iter()
                .filter(|person| **person != detail.author)
                .cloned()
                .collect();
            Self::given_menu(
                "item-reviewers",
                tr("Reviewers"),
                Given::Reviewers,
                (&others, &detail.reviewers),
                open,
                cx,
            )
        });
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(edit)
            .child(labels)
            .child(assignees)
            .children(reviewers)
    }

    /// A menu in which each of `offered` is put on the item or taken off it.
    fn given_menu(
        id: &'static str,
        label: &'static str,
        what: Given,
        (offered, given): (&[String], &[String]),
        open: &Open,
        cx: &Context<Self>,
    ) -> Div {
        let mut all = offered.to_vec();
        all.extend(given.iter().filter(|name| !offered.contains(name)).cloned());
        let choices: Vec<(String, bool)> = all
            .into_iter()
            .map(|name| {
                let on = given.contains(&name);
                (name, on)
            })
            .collect();
        let target = open.target.clone();
        let workbench = cx.weak_entity();
        let menu = Button::new(id)
            .debug_selector(move || id.to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                choices.iter().fold(menu, |menu, (name, on)| {
                    let (workbench, target) = (workbench.clone(), target.clone());
                    let (name, on) = (name.clone(), *on);
                    let item = PopupMenuItem::new(name.clone()).checked(on);
                    menu.item(item.on_click(move |_, window, cx| {
                        let one = vec![name.clone()];
                        let (add, remove) = if on {
                            (Vec::new(), one)
                        } else {
                            (one, Vec::new())
                        };
                        let write = Write::Assign {
                            target: target.clone(),
                            what,
                            add,
                            remove,
                        };
                        let _ = workbench.update(cx, |this, cx| {
                            this.ask_item_write(write, window, cx);
                        });
                    }))
                })
            });
        div().child(menu)
    }

    /// The reactions to one text, and the menu that gives one.
    pub(super) fn reactions(
        &self,
        index: usize,
        subject: &str,
        detail: &Detail,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let target = self.review.open.as_ref()?.target.clone();
        let given = detail.reactions.get(subject).cloned().unwrap_or_default();
        let send = Send::ToItem;
        reaction_row(index, subject, target, &given, send, cx.weak_entity(), cx)
    }

    /// Start to write a comment on a line of the change.
    pub(super) fn comment_on(&mut self, on: OnLine, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.review.open else {
            return;
        };
        let target = open.target.clone();
        open.line = Some(on);
        let field = self.text_field(Field::LineComment(target), window, cx);
        field.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn ask_line_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.review.open else {
            return;
        };
        let (Some(on), Some(detail)) = (&open.line, &open.detail) else {
            return;
        };
        let body = self.written(&Field::LineComment(open.target.clone()), cx);
        if body.trim().is_empty() {
            return self.tell(tr("Write a comment first"), cx);
        }
        let write = Write::LineComment {
            target: open.target.clone(),
            commit: detail.head_commit.clone(),
            path: on.path.clone(),
            line: on.line,
            old: on.old,
            start: on.start,
            body,
        };
        self.ask_item_write(write, window, cx);
    }

    /// The field under the changes, while a line of them is being commented on.
    pub(super) fn line_composer(&self, open: &Open, cx: &Context<Self>) -> Option<Div> {
        let on = open.line.as_ref()?;
        let field = self
            .review
            .texts
            .get(&Field::LineComment(open.target.clone()))?;
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(trf("Comment on {}", &[&on.said()])),
                )
                .child(Self::github_field(field, Some((&open.target).into()), cx))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("line-cancel", tr("Cancel"), false, cx).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(open) = &mut this.review.open {
                                    open.line = None;
                                    cx.notify();
                                }
                            }),
                        ))
                        .child(
                            button("line-send", tr("Send comment"), true, cx)
                                .debug_selector(|| "line-send".to_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.ask_line_comment(window, cx);
                                })),
                        ),
                ),
        )
    }
}

fn emoji_of(content: &str) -> &'static str {
    let found = REACTIONS.iter().find(|(known, _)| *known == content);
    found.map_or("?", |(_, emoji)| emoji)
}

/// The reactions to a text with the menu that gives one; none for a text GitHub gave no name to.
/// Where a reaction is given from, which says what is read again once it was.
#[derive(Debug, Clone, Copy)]
pub(super) enum Send {
    ToItem,
    ToChecks,
}

impl Send {
    fn write(
        self,
        workbench: &mut Workbench,
        write: Write,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        match self {
            Self::ToItem => workbench.ask_item_write(write, window, cx),
            Self::ToChecks => workbench.ask_checks_write(write, window, cx),
        }
    }
}

pub(super) fn reaction_row(
    index: usize,
    subject: &str,
    target: Target,
    given: &[Reaction],
    send: Send,
    workbench: WeakEntity<Workbench>,
    cx: &App,
) -> Option<Div> {
    if subject.is_empty() {
        return None;
    }
    let react = {
        let subject = subject.to_owned();
        move |content: &'static str, on: bool| Write::React {
            target: target.clone(),
            subject: subject.clone(),
            content,
            on,
        }
    };
    let chips = given.iter().enumerate().map(|(at, reaction)| {
        let emoji = emoji_of(reaction.content);
        let write = react(reaction.content, !reaction.mine);
        let workbench = workbench.clone();
        button(
            SharedString::from(format!("reaction-{index}-{at}")),
            format!("{emoji} {}", reaction.count),
            reaction.mine,
            cx,
        )
        .debug_selector(move || format!("reaction-{index}-{at}"))
        .on_click(move |_, window, cx| {
            let _ = workbench.update(cx, |this, cx| {
                send.write(this, write.clone(), window, cx);
            });
        })
    });
    let chips: Vec<_> = chips.collect();
    let mine: Vec<&str> = given.iter().filter(|r| r.mine).map(|r| r.content).collect();
    let menu = Button::new(("react", index))
        .debug_selector(move || format!("react-{index}"))
        .label("☺+")
        .xsmall()
        .dropdown_menu(move |menu, _, _| {
            REACTIONS.iter().fold(menu, |menu, &(content, emoji)| {
                let had = mine.contains(&content);
                let write = react(content, !had);
                let workbench = workbench.clone();
                let item = PopupMenuItem::new(emoji).checked(had);
                menu.item(item.on_click(move |_, window, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        send.write(this, write.clone(), window, cx);
                    });
                }))
            })
        });
    Some(div().flex().flex_wrap().gap_1().children(chips).child(menu))
}
