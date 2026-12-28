// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/right-sidebar/hosted-review/provider-actions/GitHubPRStackMap.tsx
//   src/renderer/src/components/right-sidebar/hosted-review/provider-actions/HostedReviewActions.tsx
//   src/renderer/src/components/right-sidebar/hosted-review/provider-actions/useHostedReviewStackParent.ts
//   src/renderer/src/components/right-sidebar/hosted-review/creation/CreateHostedReviewComposerFields.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Stacked pull requests in the panel: the map of the stack, merging through it, and stacking a new one.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::github::branch::Pull;
use crate::github::hosted::Provider;
use crate::github::merge_state::{self, method_label};
use crate::github::stack::{Place, Stack};
use crate::github::write::Write;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::write::Form;

/// The base is asked about once it is left alone this long.
const LOOKUP_DEBOUNCE: Duration = Duration::from_millis(300);

/// What the button that merges through `stack` says.
fn through(stack: &Stack, queue: bool) -> String {
    let count = stack.position;
    let said = match (queue, count) {
        (true, 1) => "Queue through #{} · {} PR",
        (true, _) => "Queue through #{} · {} PRs",
        (false, 1) => "Merge through #{} · {} PR",
        (false, _) => "Merge through #{} · {} PRs",
    };
    let number = stack
        .through()
        .last()
        .map_or_else(String::new, |entry| entry.number.to_string());
    trf(said, &[&number, &count.to_string()])
}

impl Workbench {
    /// The stack of the pull request, which unfolds into its pull requests from the top.
    pub(super) fn stack_map(&self, pull: &Pull, cx: &Context<Self>) -> Option<Div> {
        let stack = pull.stack.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let number = stack.number;
        let open = self.checks.stack_open == Some(number);
        let header = div()
            .id("checks-stack")
            .debug_selector(|| "checks-stack".to_owned())
            .flex()
            .gap_2()
            .px_2()
            .py_1()
            .cursor_pointer()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(trf("Stack #{}", &[&stack.number.to_string()])),
            )
            .child(div().min_w_0().truncate().text_color(muted).child(trf(
                "{} of {} · {}",
                &[
                    &stack.position.to_string(),
                    &stack.size.to_string(),
                    &stack.base,
                ],
            )))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.checks.stack_open = (this.checks.stack_open != Some(number)).then_some(number);
                cx.notify();
            }));
        let entries = stack.entries.iter().rev().map(|entry| {
            let url = entry.url.clone();
            let current = entry.number == pull.target.number;
            div()
                .id(("checks-stack-entry", entry.number))
                .debug_selector({
                    let number = entry.number;
                    move || format!("checks-stack-entry-{number}")
                })
                .flex()
                .gap_2()
                .px_2()
                .py_1()
                .cursor_pointer()
                .when(current, |row| row.bg(cx.theme().accent))
                .child(div().flex_none().child(format!("#{}", entry.number)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(entry.title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(muted)
                        .child(tr(entry.status())),
                )
                .on_click(move |_, _, cx| {
                    if url.starts_with("https://") {
                        cx.open_url(&url);
                    }
                })
        });
        let body = open.then(|| {
            div()
                .border_t_1()
                .border_color(cx.theme().border)
                .children(entries)
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .text_color(muted)
                        .child(stack.base.clone()),
                )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(header)
                .children(body),
        )
    }

    /// The button that merges a pull request of a stack together with those below it, and its menu.
    pub(super) fn stack_actions(pull: &Pull, stack: &Stack, cx: &Context<Self>) -> Div {
        let standing = pull.standing.clone().unwrap_or_default();
        let checks = merge_state::outcome(pull.checks.iter().map(|check| check.state));
        let decision = merge_state::resolve(&pull.state, pull.draft, &standing, checks);
        let queue = standing.merge_queue;
        // The readiness of the stack takes the place of the state of this pull request.
        let ready = stack.can_merge(decision.direct_merge, queue, standing.viewer_can_merge);
        let methods = if pull.merge_methods.is_empty() {
            merge_state::methods(&[], None)
        } else {
            pull.merge_methods.clone()
        };
        let first = methods.first().copied().unwrap_or("SQUASH");
        let write = {
            let target = pull.target.clone();
            let head = pull.head_commit.clone();
            let count = stack.position;
            let numbers: Vec<u64> = if stack.complete() {
                stack.through().map(|entry| entry.number).collect()
            } else {
                Vec::new()
            };
            move |method: &str| Write::StackMerge {
                target: target.clone(),
                method: method.to_owned(),
                queue,
                head: head.clone(),
                count,
                numbers: numbers.clone(),
            }
        };
        let label = through(stack, queue);
        let merge = write(first);
        let primary = Button::new("checks-merge")
            .debug_selector(|| "checks-merge".to_owned())
            .label(label)
            .primary()
            .xsmall()
            .disabled(!ready)
            .on_click(cx.listener(move |this, _, window, cx| {
                let directory = this.checks.directory.clone();
                this.ask_write(merge.clone(), directory, window, cx);
            }));
        let why = stack.blocker().unwrap_or_else(|| {
            tr(if standing.viewer_can_merge == Some(false) {
                merge_state::VIEWER_MERGE_DENIED
            } else {
                decision.tooltip()
            })
            .to_owned()
        });
        let primary = div()
            .id("checks-merge-why")
            .child(primary)
            .when(!ready, |wrapped| {
                wrapped.tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx))
            });
        let (target, workbench) = (pull.target.clone(), cx.weak_entity());
        let more = Button::new("checks-more")
            .debug_selector(|| "checks-more".to_owned())
            .icon(IconName::ChevronDown)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                // The queue chooses the method itself.
                let menu = methods
                    .iter()
                    .filter(|_| !queue)
                    .fold(menu, |menu, &method| {
                        let (workbench, merge) = (workbench.clone(), write(method));
                        let item = PopupMenuItem::new(tr(method_label(method))).on_click(
                            move |_, window, cx| {
                                let _ = workbench.update(cx, |this, cx| {
                                    let directory = this.checks.directory.clone();
                                    this.ask_write(merge.clone(), directory, window, cx);
                                });
                            },
                        );
                        menu.item(item.disabled(!ready))
                    });
                let menu = if queue { menu } else { menu.separator() };
                menu.item(Self::closing_item(target.clone(), workbench.clone()))
            });
        div()
            .flex()
            .items_center()
            .gap_px()
            .child(primary)
            .child(more)
    }

    /// Ask for the pull request of the base whenever it is another one, to offer to stack on it.
    pub(super) fn watch_base(&mut self, form: &Form, window: &mut Window, cx: &mut Context<Self>) {
        self.checks.parent = None;
        self.checks.parent_lookup = None;
        let field = self.line_field(form.base_field(), window, cx);
        self.checks.base_watch = Some(cx.subscribe(&field, {
            let form = form.clone();
            move |this, field, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let base = field.read(cx).value().trim().to_owned();
                    this.look_up_parent(&form, base, cx);
                }
            }
        }));
        let base = field.read(cx).value().trim().to_owned();
        self.look_up_parent(form, base, cx);
    }

    fn look_up_parent(&mut self, form: &Form, base: String, cx: &Context<Self>) {
        self.checks.parent_lookup = None;
        let Some(pull) = &form.pull else {
            return;
        };
        let place = Place::of(&form.repository).filter(|_| pull.provider == Provider::GitHub);
        let Some(place) = place else {
            return;
        };
        // Only the branch that everything goes into is not a parent.
        if base.is_empty() || base == pull.default_base || base == pull.head {
            return;
        }
        let gh = self.gh_at(form.directory.clone());
        let asked = base.clone();
        self.checks.parent_lookup = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOOKUP_DEBOUNCE).await;
            let found = cx
                .background_spawn(async move { place.open_pull(&gh, &asked) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.checks.parent = found.map(|number| (base, number));
                cx.notify();
            });
        }));
    }

    /// The pull request that the one being written can be stacked on, for the base that is typed.
    fn stack_parent(&self, form: &Form, base: &str) -> Option<u64> {
        let (of, number) = self.checks.parent.as_ref()?;
        (of == base && form.pull.is_some()).then_some(*number)
    }

    /// The pull request above which the one being written is to be stacked.
    pub(in crate::workbench) fn stacked_on(&self, form: &Form, base: &str) -> Option<u64> {
        // What is ticked is in the form of the panel.
        let ticked = self.checks.form.as_ref()?.pull.as_ref()?.stacked?;
        (self.stack_parent(form, base) == Some(ticked)).then_some(ticked)
    }

    /// The tick that stacks the new pull request, while its base has an open one.
    pub(super) fn stack_choice(&self, form: &Form, cx: &Context<Self>) -> Option<Div> {
        let base = self.written(&form.base_field(), cx).trim().to_owned();
        let parent = self.stack_parent(form, &base)?;
        let pull = form.pull.as_ref()?;
        let ticked = pull.stacked == Some(parent);
        let label = trf("Stack this PR above #{}", &[&parent.to_string()]);
        let mark = if ticked { "☑" } else { "☐" };
        let tick = div()
            .id("checks-stacked")
            .debug_selector(|| "checks-stacked".to_owned())
            .flex()
            .gap_2()
            .cursor_pointer()
            .child(mark)
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                let form = this.checks.form.as_mut();
                if let Some(pull) = form.and_then(|form| form.pull.as_mut()) {
                    pull.stacked = (pull.stacked != Some(parent)).then_some(parent);
                    cx.notify();
                }
            }));
        let muted = cx.theme().muted_foreground;
        let told = if ticked {
            div().pl_4().text_color(muted).children([
                div().child(format!("#{parent}  {base}")),
                div().child(format!("↳ {}  {}", pull.head, tr("new PR"))),
            ])
        } else {
            div().text_color(muted).child(tr(
                "Creates a GitHub Stack or extends the parent's existing stack.",
            ))
        };
        Some(div().flex().flex_col().gap_1().child(tick).child(told))
    }
}
