//! Who a merge request or issue is given to, its reactions, and comments on the lines of its change, from its page.
//! Each is asked about first, as the rest of what the page does.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use super::super::dialog::button;
use super::Page;
use crate::github::hosted::item::{AWARDS, Change, Detail, LineAt};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

impl Workbench {
    /// The menus of assignees and, for a merge request, reviewers, at the end of the description.
    pub(super) fn gitlab_members(page: &Page, detail: &Detail, cx: &Context<Self>) -> Div {
        let assignees = Self::member_menu(
            "gitlab-assignees",
            false,
            (&detail.assignee_ids, &detail.assignees),
            &detail.members,
            cx,
        );
        let reviewers = page.reference.merge_request.then(|| {
            Self::member_menu(
                "gitlab-reviewers",
                true,
                (&detail.reviewer_ids, &detail.reviewers),
                &detail.members,
                cx,
            )
        });
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .child(assignees)
            .children(reviewers)
    }

    /// A menu in which each member is put on the item or taken off it.
    fn member_menu(
        id: &'static str,
        reviewers: bool,
        (ids, names): (&[u64], &[String]),
        members: &[(u64, String)],
        cx: &Context<Self>,
    ) -> Div {
        // Those who are on it but not among the members can still be taken off.
        let mut all = members.to_vec();
        for (number, name) in ids.iter().zip(names) {
            if !all.iter().any(|(member, _)| member == number) {
                all.push((*number, name.clone()));
            }
        }
        let now = ids.to_vec();
        let workbench = cx.weak_entity();
        let label = if reviewers {
            tr("Reviewers")
        } else {
            tr("Assignees")
        };
        let menu = Button::new(id)
            .debug_selector(move || id.to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                all.iter().fold(menu, |menu, (number, name)| {
                    let workbench = workbench.clone();
                    let (number, name) = (*number, name.clone());
                    let on = now.contains(&number);
                    let mut ids = now.clone();
                    if on {
                        ids.retain(|id| *id != number);
                    } else {
                        ids.push(number);
                    }
                    let item = PopupMenuItem::new(name.clone()).checked(on);
                    menu.item(item.on_click(move |_, window, cx| {
                        let one = vec![name.clone()];
                        let (added, removed) = if on {
                            (Vec::new(), one)
                        } else {
                            (one, Vec::new())
                        };
                        let change = Change::Members {
                            reviewers,
                            ids: ids.clone(),
                            added,
                            removed,
                        };
                        let _ = workbench.update(cx, |this, cx| {
                            this.ask_gitlab(change, window, cx);
                        });
                    }))
                })
            });
        div().child(menu)
    }

    /// The reactions to the item, and the menu that gives one.
    pub(super) fn gitlab_reactions(detail: &Detail, cx: &Context<Self>) -> Div {
        let mine = |name: &str| {
            detail
                .awards
                .iter()
                .find(|award| award.name == name && award.user == detail.viewer)
                .map(|award| award.id)
        };
        let change = |name: &'static str| {
            mine(name).map_or(Change::Award(name), |id| Change::Unaward(id, name))
        };
        let chips: Vec<_> = AWARDS
            .iter()
            .enumerate()
            .filter_map(|(at, &(name, emoji))| {
                let count = detail.awards.iter().filter(|a| a.name == name).count();
                let change = change(name);
                (count > 0).then(|| {
                    button(
                        SharedString::from(format!("gitlab-award-{at}")),
                        format!("{emoji} {count}"),
                        mine(name).is_some(),
                        cx,
                    )
                    .debug_selector(move || format!("gitlab-award-{at}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_gitlab(change.clone(), window, cx);
                    }))
                })
            })
            .collect();
        let offered: Vec<(&'static str, bool, Change)> = AWARDS
            .iter()
            .map(|&(name, emoji)| (emoji, mine(name).is_some(), change(name)))
            .collect();
        let workbench = cx.weak_entity();
        let menu = Button::new("gitlab-react")
            .label("☺+")
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                offered.iter().fold(menu, |menu, (emoji, had, change)| {
                    let (workbench, change) = (workbench.clone(), change.clone());
                    let item = PopupMenuItem::new(*emoji).checked(*had);
                    menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.ask_gitlab(change.clone(), window, cx);
                        });
                    }))
                })
            });
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap_1()
            .children(chips)
            .child(menu)
    }

    /// Start to write a comment on a line of the change.
    pub(super) fn comment_on_gitlab(
        &mut self,
        at: LineAt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = &mut self.review.gitlab else {
            return;
        };
        page.line = Some(at);
        let key = page.key("line");
        let field = self.text_field(key, window, cx);
        field.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn ask_gitlab_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &self.review.gitlab else {
            return;
        };
        let refs = page.detail.as_ref().and_then(|detail| detail.refs.clone());
        let (Some(at), Some(refs)) = (page.line.clone(), refs) else {
            return;
        };
        let body = self.written(&page.key("line"), cx);
        if body.trim().is_empty() {
            return self.tell(tr("Write a comment first"), cx);
        }
        self.ask_gitlab(Change::LineComment { body, refs, at }, window, cx);
    }

    /// The field under the changes, while a line of them is being commented on.
    pub(super) fn gitlab_line_composer(&self, page: &Page, cx: &Context<Self>) -> Option<Div> {
        let at = page.line.as_ref()?;
        let field = self.review.texts.get(&page.key("line"))?;
        let number = at.new.or(at.old).unwrap_or_default();
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(trf("Comment on {}", &[&format!("{}:{number}", at.path)])),
                )
                .child(Textarea::new(field))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button("gitlab-line-cancel", tr("Cancel"), false, cx).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(page) = &mut this.review.gitlab {
                                        page.line = None;
                                        cx.notify();
                                    }
                                }),
                            ),
                        )
                        .child(
                            button("gitlab-line-send", tr("Send comment"), true, cx)
                                .debug_selector(|| "gitlab-line-send".to_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.ask_gitlab_line(window, cx);
                                })),
                        ),
                ),
        )
    }
}
