// The banner of a goal follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/renderer/src/components/native-chat/session/goals/NativeChatThreadGoalBanner.tsx
//   src/renderer/src/components/native-chat/session/goals/native-chat-thread-goal-presentation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The goal that the chat pursues, over the message box.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Chat;
use crate::i18n::{tr, trf};
use crate::structured::Order;
use crate::structured::goal::{self, Change, Goal};
use crate::workbench::Workbench;

#[derive(Default)]
pub(in crate::workbench) struct Banner {
    goal: Option<Goal>,
    /// The whole objective and the last check are shown.
    expanded: bool,
    /// Draws the time anew while it grows.
    ticking: Option<Task<()>>,
    /// When the turn that runs began, as far as it was seen here.
    turn_since: Option<u64>,
}

impl Banner {
    pub(in crate::workbench) fn told(&mut self, goal: Option<Goal>) {
        self.goal = goal;
    }

    /// Follow whether a turn runs; the time is drawn every second while it grows.
    pub(super) fn follow(&mut self, working: bool, cx: &Context<Workbench>) {
        self.turn_since = working.then(|| self.turn_since.unwrap_or_else(goal::now));
        let grows = working && self.goal.as_ref().is_some_and(|g| g.status == "active");
        if !grows {
            self.ticking = None;
        } else if self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
    }
}

fn label(status: &str) -> Option<&'static str> {
    match status {
        "active" => Some("Goal"),
        "paused" => Some("Goal paused"),
        "blocked" => Some("Goal blocked"),
        "usageLimited" | "budgetLimited" => Some("Goal limited"),
        _ => None,
    }
}

fn checks(count: u32) -> String {
    let words = if count == 1 { "{} check" } else { "{} checks" };
    trf(words, &[&count.to_string()])
}

impl Workbench {
    /// Keep the time of the goal of the chat running.
    pub(in crate::workbench) fn time_goal(&mut self, cx: &Context<Self>) {
        if let Some(chat) = &mut self.chat {
            let working = Self::works(chat);
            chat.goal.follow(working, cx);
        }
    }

    fn change_goal(&mut self, change: Change, cx: &Context<Self>) {
        self.order_chat(&Order::Goal(change), cx);
    }

    fn goal_button(
        id: &'static str,
        icon: IconName,
        words: &'static str,
        cx: &Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Button {
        Button::new(id)
            .debug_selector(move || id.to_owned())
            .ghost()
            .xsmall()
            .icon(icon)
            .tooltip(tr(words))
            .on_click(cx.listener(move |this, _, _, cx| on(this, cx)))
    }

    /// Clear the goal, pause or resume it, and show the whole of it.
    fn goal_buttons(goal: &Goal, expanded: bool, working: bool, cx: &Context<Self>) -> Vec<Button> {
        // A change of an agent's own goal is a message, which waits for the turn to end.
        let clear = Self::goal_button(
            "goal-clear",
            IconName::Trash,
            "Clear goal",
            cx,
            |this, cx| this.change_goal(Change::Clear, cx),
        )
        .disabled(goal.own && working);
        let status = match &*goal.status {
            "active" if !goal.own => {
                Some(("goal-pause", IconName::Pause, "Pause goal", Change::Pause))
            }
            "paused" | "blocked" | "usageLimited" if !goal.own => {
                Some(("goal-resume", IconName::Play, "Resume goal", Change::Resume))
            }
            _ => None,
        };
        let status = status.map(|(id, icon, words, change)| {
            Self::goal_button(id, icon, words, cx, move |this, cx| {
                this.change_goal(change, cx);
            })
        });
        let (icon, words) = if expanded {
            (IconName::ChevronUp, "Hide full goal")
        } else {
            (IconName::ChevronDown, "Show full goal")
        };
        let expand = Self::goal_button("goal-expand", icon, words, cx, |this, cx| {
            if let Some(chat) = &mut this.chat {
                chat.goal.expanded = !chat.goal.expanded;
                cx.notify();
            }
        });
        let mut buttons = Vec::with_capacity(3);
        buttons.push(clear);
        buttons.extend(status);
        buttons.push(expand);
        buttons
    }

    pub(super) fn goal_banner(chat: &Chat, working: bool, cx: &Context<Self>) -> Option<Div> {
        let banner = &chat.goal;
        let goal = banner.goal.as_ref()?;
        let label = label(&goal.status)?;
        let expanded = banner.expanded;
        let time = Goal::time(goal.elapsed(goal::now(), banner.turn_since));
        let checks = (goal.checks > 0).then(|| checks(goal.checks));
        let row = div()
            .flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(!expanded, Styled::truncate)
                    .child(format!("{} {} • {time}", tr(label), goal.objective)),
            )
            .children(checks)
            .children(Self::goal_buttons(goal, expanded, working, cx));
        let theme = cx.theme();
        Some(
            div()
                .debug_selector(|| "goal-banner".to_owned())
                .w_full()
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(row)
                .when_some(
                    goal.last_check.clone().filter(|_| expanded),
                    |banner, check| {
                        banner.child(
                            div()
                                .id("goal-check")
                                .max_h_40()
                                .overflow_y_scroll()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(tr("Last goal check")),
                                )
                                .child(check),
                        )
                    },
                ),
        )
    }
}
