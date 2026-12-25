// What a bot's row says, its hover card, the usage limit mark and the faces of a folded section follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/bots/bot-row-line.ts (selectBotRowLine, botRowLimit, the words and the order of the lines)
//   src/shared/bots/bot-usage-limit-stop.ts
//   src/renderer/src/components/bots/BotRow.tsx
//   src/renderer/src/components/bots/BotUsageLimitMark.tsx
//   src/renderer/src/components/bots/BotHoverDetails.tsx
//   src/renderer/src/components/bots/BotCollapsedPreview.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the row of a bot says of it: what needs the owner, else what it does or did last, else what it waits for.

use std::collections::HashMap;
use std::time::UNIX_EPOCH;

use gpui_kit::component::button::Button;
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{Bot, soul_description};

use super::sidebar::avatar;
use super::{Workbench, age, now};
use crate::automations::Schedule;
use crate::i18n::{tr, trf};
use crate::said::Said;
use crate::status::Status;

/// What is known of a bot for its row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Facts {
    pub(super) paused: bool,
    /// The question or the request of one of its own chats that waits for the owner.
    pub(super) asks: Option<String>,
    /// The items and workers that wait for the owner.
    pub(super) need_you: usize,
    /// What one of its chats does, while it works.
    pub(super) replying: Option<String>,
    pub(super) working_workers: usize,
    /// What one of its chats replied last, and when.
    pub(super) said: Option<(String, i64)>,
    /// The automation of it that runs next, and when.
    pub(super) next: Option<(String, i64)>,
    pub(super) purpose: Option<String>,
    /// When the usage limit that stopped a chat resets, and whether the chat then goes on by itself.
    pub(super) limit: Option<(i64, bool)>,
}

/// The second line of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Paused,
    NeedsYou,
    Working,
    Limit,
    Said,
    Wait,
    Purpose,
}

impl Facts {
    /// What needs the owner first, then what works, then a limit, the last words and the next run.
    pub(super) fn line(&self, now: i64) -> Option<(Kind, String)> {
        let line = |kind, text: String| Some((kind, text));
        if self.paused {
            return line(Kind::Paused, tr("Paused").to_owned());
        }
        if let Some(asked) = &self.asks {
            return line(Kind::NeedsYou, asked.clone());
        }
        match self.need_you {
            0 => {}
            1 => return line(Kind::NeedsYou, tr("1 needs you").to_owned()),
            n => return line(Kind::NeedsYou, trf("{} need you", &[&n.to_string()])),
        }
        if let Some(doing) = &self.replying {
            return line(Kind::Working, doing.clone());
        }
        if self.working_workers > 0 {
            let n = self.working_workers.to_string();
            return line(Kind::Working, trf("{} working", &[&n]));
        }
        if let Some((at, goes_on)) = self.limit.filter(|&(at, _)| at > now) {
            let template = if goes_on {
                "Continues at {}"
            } else {
                "Hit limit · resets {}"
            };
            return line(Kind::Limit, trf(template, &[&clock(at, now)]));
        }
        if let Some((text, _)) = &self.said {
            return line(Kind::Said, text.clone());
        }
        if let Some((name, at)) = &self.next {
            let words = trf("Waiting for {} · until {}", &[name, &clock(*at, now)]);
            return line(Kind::Wait, words);
        }
        self.purpose.clone().map(|text| (Kind::Purpose, text))
    }

    /// Where it stands among the faces of a folded section: the lower, the sooner.
    const fn rank(&self, unread: bool) -> u8 {
        if !self.paused && (self.asks.is_some() || self.need_you > 0) {
            0
        } else if unread {
            1
        } else if !self.paused && (self.replying.is_some() || self.working_workers > 0) {
            2
        } else {
            3
        }
    }
}

/// "09:50" today, with the day when it is another.
fn clock(at: i64, now: i64) -> String {
    let zone = TimeZone::system();
    let time = |at| Timestamp::from_second(at).map(|at| zone.to_datetime(at));
    let (Ok(at_time), Ok(now_time)) = (time(at), time(now)) else {
        return String::new();
    };
    let format = if at_time.date() == now_time.date() {
        "%R"
    } else if (at - now).abs() < 6 * 24 * 60 * 60 {
        "%a %R"
    } else {
        "%b %-d %R"
    };
    at_time.strftime(format).to_string()
}

impl Workbench {
    /// Look again at what the rows of the bots say; true when one of them says something else.
    pub(super) fn read_bot_rows(&mut self) -> bool {
        let now = now().cast_signed();
        let zone = TimeZone::system();
        let automations = self.bots.automations.as_ref();
        let automations = automations.and_then(|store| store.automations().ok());
        let facts: HashMap<String, Facts> = self
            .bots
            .list
            .iter()
            .map(|bot| {
                let next = automations
                    .iter()
                    .flatten()
                    .filter(|a| {
                        a.directory == bot.home && !a.paused && (a.on.is_none() || a.once.is_some())
                    })
                    .filter_map(|a| {
                        if let Some(due) = a.wait_due() {
                            return Some((a.name.clone(), due));
                        }
                        let schedule = Schedule::parse(&a.schedule).ok()?;
                        Some((a.name.clone(), schedule.next(now, &zone)?))
                    })
                    .min_by_key(|(_, at)| *at);
                (bot.folder.clone(), self.facts_of(bot, next))
            })
            .collect();
        let changed = facts != self.bots.facts;
        self.bots.facts = facts;
        self.read_bot_trees() || changed
    }

    fn facts_of(&self, bot: &Bot, next: Option<(String, i64)>) -> Facts {
        let mut facts = Facts {
            paused: bot.settings.paused,
            need_you: self.need_you(&bot.folder),
            next,
            ..Facts::default()
        };
        let tabs = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_ref() == Some(&bot.home))
            .flat_map(|w| &w.tabs);
        for tab in tabs {
            let file = tab.status_file.as_deref();
            let said = file.and_then(Said::read);
            match tab.status {
                Some(Status::Waiting) => {
                    let asked = said.as_ref().and_then(Said::body);
                    facts.asks = Some(asked.unwrap_or_else(|| tr("Needs you").to_owned()));
                }
                Some(Status::Working) => {
                    let doing = said.as_ref().and_then(Said::body);
                    facts.replying = Some(doing.unwrap_or_else(|| tr("Replying").to_owned()));
                }
                _ => {
                    let reply = said.filter(|said| !said.quiet()).and_then(|s| s.body());
                    let at = file.and_then(|file| {
                        let read = file.with_extension("said").metadata().ok()?;
                        let since = read.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
                        i64::try_from(since.as_secs()).ok()
                    });
                    if let Some((text, at)) = reply.zip(at)
                        && facts.said.as_ref().is_none_or(|(_, newest)| at > *newest)
                    {
                        facts.said = Some((text, at));
                    }
                }
            }
            for child in self.sidebar.children.get(&tab.id).into_iter().flatten() {
                match child.status {
                    Status::Working if child.terminal.is_some() => facts.working_workers += 1,
                    Status::Waiting => facts.need_you += 1,
                    _ => {}
                }
            }
            for pane in tab.layout.panes() {
                if let Some(stop) = self.limit_stop(pane) {
                    facts.limit = Some(stop);
                }
            }
        }
        if facts.said.is_none() && facts.next.is_none() {
            let soul = std::fs::read_to_string(bot.home.join("SOUL.md")).ok();
            facts.purpose = soul.and_then(|soul| soul_description(&soul));
        }
        facts
    }

    fn facts_for(&self, folder: &str) -> Facts {
        self.bots.facts.get(folder).cloned().unwrap_or_default()
    }

    /// The second line of the row of a bot, and its mark of a usage limit.
    pub(super) fn bot_line(&self, bot: &Bot, cx: &Context<Self>) -> Option<AnyElement> {
        let facts = self.facts_for(&bot.folder);
        let (kind, text) = facts.line(now().cast_signed())?;
        let theme = cx.theme();
        let color = match kind {
            Kind::NeedsYou => theme.warning,
            _ => theme.muted_foreground,
        };
        let folder = bot.folder.clone();
        let selector = match kind {
            Kind::NeedsYou => format!("needs-{folder}"),
            _ => format!("line-{folder}"),
        };
        Some(
            div()
                .debug_selector(move || selector)
                .truncate()
                .text_xs()
                .text_color(color)
                .child(text)
                .into_any_element(),
        )
    }

    /// A mark that a chat of the bot is stopped on its usage limit.
    pub(super) fn limit_mark(&self, bot: &Bot, cx: &Context<Self>) -> Option<AnyElement> {
        let now = now().cast_signed();
        let (at, goes_on) = self.facts_for(&bot.folder).limit.filter(|l| l.0 > now)?;
        let template = if goes_on {
            "Usage limit reached · Resumes {}"
        } else {
            "Usage limit reached · Resets {}"
        };
        let tip = SharedString::from(trf(template, &[&clock(at, now)]));
        let folder = bot.folder.clone();
        Some(
            div()
                .id(SharedString::from(format!("limit-{folder}")))
                .debug_selector(move || format!("limit-{folder}"))
                .flex_none()
                .text_color(cx.theme().warning)
                .child(gpui_kit::component::Icon::new(gpui_kit::assets::IconName::Clock).size_3p5())
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .into_any_element(),
        )
    }

    /// `row`, with the card that shows over it: who the bot is, what it does, and what needs the owner.
    pub(super) fn bot_card(
        &self,
        number: usize,
        bot: &Bot,
        row: impl IntoElement + 'static,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let facts = self.facts_for(&bot.folder);
        let now = now().cast_signed();
        let state = if facts.paused {
            tr("Paused").to_owned()
        } else {
            match facts.line(now) {
                Some((Kind::NeedsYou | Kind::Working | Kind::Limit | Kind::Wait, text)) => text,
                _ => tr("Idle").to_owned(),
            }
        };
        let latest = facts.said.as_ref().map(|(text, at)| {
            let since = u64::try_from(now - at).unwrap_or_default();
            format!("{} · {text}", age(since))
        });
        let needs: Vec<String> = self
            .bots
            .items
            .iter()
            .filter(|item| {
                item.bot == bot.folder
                    && item.status == orcxide_core::ItemStatus::NeedsYou
                    && !item.snoozed(now)
            })
            .map(|item| item.title.clone())
            .collect();
        let bot = bot.clone();
        let workbench = cx.weak_entity();
        HoverCard::new(("bot-card", number))
            .trigger_style(StyleRefinement::default().w_full().flex_none())
            .trigger(row)
            .content(move |_, _, cx| {
                let muted = cx.theme().muted_foreground;
                let (folder, workbench) = (bot.folder.clone(), workbench.clone());
                div()
                    .debug_selector(|| "bot-card".to_owned())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .w(px(280.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(avatar(&bot))
                            .child(
                                div()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(bot.name.clone()),
                                    )
                                    .child(div().text_xs().text_color(muted).child(state.clone())),
                            ),
                    )
                    .children(
                        latest
                            .clone()
                            .map(|latest| div().text_xs().line_clamp(3).child(latest)),
                    )
                    .when(!needs.is_empty(), |card| {
                        card.child(
                            div()
                                .flex()
                                .flex_col()
                                .text_xs()
                                .child(div().text_color(muted).child(tr("Needs you")))
                                .children(
                                    needs
                                        .iter()
                                        .map(|title| div().truncate().child(title.clone())),
                                ),
                        )
                    })
                    .child(
                        Button::new("open-home")
                            .xsmall()
                            .label(trf("Open {}’s Home", &[&bot.name]))
                            .on_click(move |_, window, cx| {
                                let _ = workbench
                                    .update(cx, |this, cx| this.open_bot(&folder, window, cx));
                            }),
                    )
            })
    }

    /// The faces of the bots on the heading of a folded section: what needs the owner first, each opening its bot.
    pub(super) fn bot_faces(&self, cx: &Context<Self>) -> Div {
        const SHOWN: usize = 6;
        let mut bots: Vec<(u8, &Bot)> = self
            .bots
            .list
            .iter()
            .map(|bot| {
                let unread = self.is_unread(&bot.home);
                (self.facts_for(&bot.folder).rank(unread), bot)
            })
            .collect();
        bots.sort_by_key(|(rank, _)| *rank);
        let hidden = bots.len().saturating_sub(SHOWN);
        let theme = cx.theme();
        let faces = bots.into_iter().take(SHOWN).map(|(rank, bot)| {
            let state = match rank {
                0 => tr("Needs you"),
                2 => tr("Working"),
                _ if bot.settings.paused => tr("Paused"),
                _ => tr("Idle"),
            };
            let mut tip = format!("{} · {state}", bot.name);
            if self.is_unread(&bot.home) {
                tip = format!("{tip} · {}", tr("Unread"));
            }
            let tip = SharedString::from(tip);
            let folder = bot.folder.clone();
            let selector = format!("face-{}", bot.folder);
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .flex_none()
                .rounded_md()
                .border_1()
                .border_color(match rank {
                    0 => theme.warning,
                    2 => theme.primary,
                    _ => theme.transparent,
                })
                .cursor_pointer()
                .child(avatar(bot))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_bot(&folder, window, cx);
                }))
        });
        div()
            .flex()
            .items_center()
            .gap_1()
            .children(faces)
            .children((hidden > 0).then(|| div().text_xs().child(format!("+{hidden}"))))
    }
}

#[cfg(test)]
mod tests {
    use super::{Facts, Kind};

    #[test]
    fn what_needs_the_owner_is_said_before_what_works_and_what_was_said() {
        let now = 1_000_000;
        let mut facts = Facts {
            said: Some(("Done.".to_owned(), now)),
            next: Some(("digest".to_owned(), now + 60)),
            purpose: Some("Watches the build".to_owned()),
            ..Facts::default()
        };
        let kind = |facts: &Facts| facts.line(now).map(|(kind, _)| kind);
        assert_eq!(kind(&facts), Some(Kind::Said));
        facts.said = None;
        assert_eq!(kind(&facts), Some(Kind::Wait));
        facts.next = None;
        assert_eq!(kind(&facts), Some(Kind::Purpose));
        facts.limit = Some((now + 60, true));
        let (limit, words) = facts.line(now).expect("a line");
        assert_eq!(limit, Kind::Limit);
        assert!(words.starts_with("Continues at "), "{words}");
        // A reset that is past is no stop.
        facts.limit = Some((now - 1, false));
        assert_eq!(kind(&facts), Some(Kind::Purpose));
        facts.limit = Some((now + 60, false));
        facts.working_workers = 2;
        assert_eq!(
            facts.line(now),
            Some((Kind::Working, "2 working".to_owned()))
        );
        facts.replying = Some("Replying".to_owned());
        assert_eq!(
            facts.line(now),
            Some((Kind::Working, "Replying".to_owned()))
        );
        facts.need_you = 2;
        assert_eq!(
            facts.line(now),
            Some((Kind::NeedsYou, "2 need you".to_owned()))
        );
        facts.asks = Some("Which branch?".to_owned());
        assert_eq!(
            facts.line(now),
            Some((Kind::NeedsYou, "Which branch?".to_owned()))
        );
        facts.paused = true;
        assert_eq!(kind(&facts), Some(Kind::Paused));
    }
}
