// What a bot's row says, its hover card, the usage limit mark and the faces of a folded section follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/bots/bot-row-line.ts (selectBotRowLine, botRowLimit, the words and the order of the lines)
//   src/shared/bots/bot-usage-limit-stop.ts
//   src/renderer/src/components/bots/BotRow.tsx
//   src/renderer/src/components/bots/BotUsageLimitMark.tsx
//   src/renderer/src/components/bots/BotHoverDetails.tsx
//   src/renderer/src/components/bots/BotCollapsedPreview.tsx
// and, at commit 544803b9c, the card of a row:
//   src/renderer/src/components/bots/sidebar/rows/BotHoverDetails.tsx
//   src/renderer/src/components/bots/needs-you/BotHoverNeedsYou.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the row of a bot says of it: what needs the owner, else what it does or did last, else what it waits for.

use std::collections::HashMap;
use std::time::UNIX_EPOCH;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{Bot, HomeChat, soul_description};

use super::past::time_ago;
use super::rest_card::RestCard;
use super::side::Side;
use super::sidebar::{avatar, avatar_of};
use super::{Workbench, age, now};
use crate::i18n::{tr, trf};
use crate::said::Said;
use crate::status::Status;

/// What is known of a bot for its row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Facts {
    pub(super) paused: bool,
    /// The question or the request of one of its own chats that waits for the owner.
    pub(super) asks: Option<String>,
    /// How many of its chats wait besides that one.
    pub(super) more_asks: usize,
    /// The items and workers that wait for the owner.
    pub(super) need_you: usize,
    /// What one of its chats does, while it works.
    pub(super) replying: Option<String>,
    pub(super) working_workers: usize,
    /// What one of its chats replied last, and when.
    pub(super) said: Option<(String, i64)>,
    /// What it waits for once, each with its deadline, the soonest first.
    pub(super) waits: Vec<(String, i64)>,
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
    Said,
    Wait,
    Purpose,
}

impl Facts {
    /// Paused, else what one of its chats asks, what works, the last words, and only then what it waits for. What
    /// needs the owner elsewhere and a usage limit stand in their own marks of the row.
    pub(super) fn line(&self, now: i64) -> Option<(Kind, String)> {
        let line = |kind, text: String| Some((kind, text));
        if self.paused {
            return line(Kind::Paused, tr("Paused").to_owned());
        }
        if let Some(asked) = &self.asks {
            return line(Kind::NeedsYou, asked.clone());
        }
        if let Some(doing) = &self.replying {
            return line(Kind::Working, doing.clone());
        }
        if self.working_workers > 0 {
            let n = self.working_workers.to_string();
            return line(Kind::Working, trf("{} working", &[&n]));
        }
        if let Some((text, _)) = &self.said {
            return line(Kind::Said, text.clone());
        }
        // A deadline that has passed is the end of the wait.
        let mut waits = self.waits.iter().filter(|(_, by)| *by > now);
        if let Some((name, by)) = waits.next() {
            let words = match waits.count() {
                0 => trf("Waiting for {} · until {}", &[name, &clock(*by, now)]),
                more => trf("Waiting on {} events", &[&(more + 1).to_string()]),
            };
            return line(Kind::Wait, words);
        }
        self.purpose.clone().map(|text| (Kind::Purpose, text))
    }

    /// How many things wait for the owner: the number at the end of the row.
    pub(super) fn needing(&self) -> usize {
        if self.paused {
            return 0;
        }
        self.need_you + self.more_asks + usize::from(self.asks.is_some())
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

/// A tooltip that says `text`.
fn tip(text: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = SharedString::from(text);
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

impl Workbench {
    /// Look again at what the rows of the bots say; true when one of them says something else.
    pub(super) fn read_bot_rows(&mut self) -> bool {
        let automations = self.bots.automations.as_ref();
        let automations = automations.and_then(|store| store.automations().ok());
        let facts: HashMap<String, Facts> = self
            .bots
            .list
            .iter()
            .map(|bot| {
                let mut waits: Vec<(String, i64)> = automations
                    .iter()
                    .flatten()
                    .filter(|a| a.directory == bot.home && !a.paused)
                    .filter_map(|a| Some((a.name.clone(), a.wait_due()?)))
                    .collect();
                waits.sort_by_key(|(_, by)| *by);
                (bot.folder.clone(), self.facts_of(bot, waits))
            })
            .collect();
        let changed = facts != self.bots.facts;
        self.bots.facts = facts;
        self.read_bot_trees() || changed
    }

    fn facts_of(&self, bot: &Bot, waits: Vec<(String, i64)>) -> Facts {
        let mut facts = Facts {
            paused: bot.settings.paused,
            need_you: self.need_you(&bot.folder),
            waits,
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
                    facts.more_asks += usize::from(facts.asks.is_some());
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
        if facts.said.is_none() && facts.waits.is_empty() {
            let soul = std::fs::read_to_string(bot.home.join("SOUL.md")).ok();
            facts.purpose = soul.and_then(|soul| soul_description(&soul));
        }
        facts
    }

    fn facts_for(&self, folder: &str) -> Facts {
        self.bots.facts.get(folder).cloned().unwrap_or_default()
    }

    /// The second line of the row of a bot.
    pub(super) fn bot_line(&self, bot: &Bot, cx: &Context<Self>) -> Option<AnyElement> {
        let facts = self.facts_for(&bot.folder);
        let (kind, text) = facts.line(now().cast_signed())?;
        let theme = cx.theme();
        let color = if self.is_unread(&bot.home) {
            theme.foreground
        } else {
            theme.muted_foreground
        };
        let folder = bot.folder.clone();
        let selector = match kind {
            Kind::Paused => format!("paused-{folder}"),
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

    /// What stands at the end of the row: how many things wait for the owner, else how long ago it did something.
    pub(super) fn bot_row_end(&self, bot: &Bot, cx: &Context<Self>) -> Option<AnyElement> {
        let facts = self.facts_for(&bot.folder);
        let theme = cx.theme();
        let count = facts.needing();
        if count > 0 {
            let folder = bot.folder.clone();
            let shown = if count > 999 {
                "999+".to_owned()
            } else {
                count.to_string()
            };
            return Some(
                div()
                    .debug_selector(move || format!("needing-{folder}-{count}"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h_4()
                    .min_w_5()
                    .px_1p5()
                    .rounded_md()
                    .bg(theme.warning.opacity(0.15))
                    .text_color(theme.warning)
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(shown)
                    .into_any_element(),
            );
        }
        if facts.paused {
            return None;
        }
        let ago = if facts.replying.is_some() {
            age(0)
        } else {
            let (_, at) = facts.said.as_ref()?;
            age(u64::try_from(now().cast_signed() - at).unwrap_or_default())
        };
        Some(
            div()
                .flex_none()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(ago)
                .into_any_element(),
        )
    }

    /// The picture of the bot in its row, with the mark of its state on the corner.
    pub(super) fn bot_picture(&self, bot: &Bot, cx: &Context<Self>) -> Div {
        let facts = self.facts_for(&bot.folder);
        div()
            .relative()
            .flex_none()
            .child(avatar_of(bot, px(32.)))
            .children(self.corner_mark(bot, &facts, cx))
    }

    /// What needs the owner first, then what works; a stop on a usage limit where neither does; a moon over a bot
    /// that sleeps, and a grey dot over one that is paused.
    fn corner_mark(&self, bot: &Bot, facts: &Facts, cx: &Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let folder = bot.folder.clone();
        let mark = |name: &str| {
            let selector = format!("{name}-{folder}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .absolute()
                .right(px(-4.))
                .bottom(px(-4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.sidebar)
        };
        let status = self.agent_status(&bot.home);
        let waiting = facts.needing() > 0 || status == Some(Status::Waiting);
        let working = facts.replying.is_some()
            || facts.working_workers > 0
            || status == Some(Status::Working);
        if !facts.paused && waiting {
            let icon = crate::look::status_icon(Status::Waiting, cx);
            return Some(mark("asking").size_4().child(icon).into_any_element());
        }
        if !facts.paused && working {
            let icon = crate::look::status_icon(Status::Working, cx);
            return Some(mark("working").size_4().child(icon).into_any_element());
        }
        let now = now().cast_signed();
        if let Some((at, goes_on)) = facts.limit.filter(|l| !facts.paused && l.0 > now) {
            let detail = if goes_on { "Resumes {}" } else { "Resets {}" };
            let detail = SharedString::from(trf(detail, &[&clock(at, now)]));
            let gauge = Icon::new(IconName::Gauge)
                .size_3()
                .text_color(theme.background);
            return Some(
                mark("limit")
                    .size_4()
                    .bg(theme.warning)
                    .child(gauge)
                    .tooltip(move |window, cx| {
                        let detail = detail.clone();
                        Tooltip::element(move |_, _| {
                            div()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(tr("Usage limit reached")),
                                )
                                .child(detail.clone())
                        })
                        .build(window, cx)
                    })
                    .into_any_element(),
            );
        }
        let open = self
            .workspaces
            .iter()
            .any(|w| w.path.as_ref() == Some(&bot.home) && !w.tabs.is_empty());
        if !open {
            let moon = Icon::new(IconName::Moon)
                .size_3()
                .text_color(theme.muted_foreground);
            return Some(mark("asleep").size_4().child(moon).into_any_element());
        }
        facts.paused.then(|| {
            let dot = div().size_2().rounded_full().bg(theme.muted_foreground);
            mark("off").size_3().child(dot).into_any_element()
        })
    }

    /// `row`, with the card beside it: who the bot is, what it does, and what needs the owner.
    pub(super) fn bot_card(
        &self,
        bot: &Bot,
        row: impl IntoElement + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        // The card would lie over the field of its name.
        let renaming = self.bots.renaming.as_ref();
        if renaming.is_some_and(|renaming| renaming.folder == bot.folder) {
            return row.into_any_element();
        }
        let id = SharedString::from(format!("bot-card-{}", bot.folder));
        RestCard::new(id, row, Self::bot_hover_of(&bot.folder, cx)).into_any_element()
    }

    /// What builds the card of the bot in `folder` while it shows.
    fn bot_hover_of(
        folder: &str,
        cx: &Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyElement + 'static {
        let (workbench, folder) = (cx.weak_entity(), folder.to_owned());
        move |_, cx| {
            let card = workbench.update(cx, |this, cx| this.bot_hover(&folder, cx));
            card.unwrap_or_else(|_| Empty.into_any_element())
        }
    }

    /// The card of a bot.
    fn bot_hover(&self, folder: &str, cx: &Context<Self>) -> AnyElement {
        let Some(bot) = self.bots.list.iter().find(|bot| bot.folder == folder) else {
            return Empty.into_any_element();
        };
        let facts = self.facts_for(folder);
        let now = now().cast_signed();
        let theme = cx.theme();
        let line = facts.line(now).and_then(|(kind, text)| match kind {
            Kind::Paused | Kind::Purpose => None,
            Kind::Said => {
                let at = facts.said.as_ref().map_or(now, |(_, at)| *at);
                let ago = time_ago(u64::try_from(at).unwrap_or_default(), now.cast_unsigned());
                Some(format!("{ago} · {text}"))
            }
            _ => Some(text),
        });
        let away = self.elsewhere(&bot.home, cx).is_some();
        let open_home = if away {
            tr("Show Window").to_owned()
        } else {
            trf("Open {}’s Home", &[&bot.name])
        };
        let home = bot.folder.clone();
        let workbench = cx.weak_entity();
        let open = move |window: &mut Window, cx: &mut App| {
            let _ = workbench.update(cx, |this, cx| this.open_bots_home(&home, window, cx));
        };
        let reviewed = open.clone();
        div()
            .debug_selector(|| "bot-card".to_owned())
            .flex()
            .flex_col()
            .child(
                self.card_header(bot, &facts, cx).child(
                    Button::new("open-home")
                        .debug_selector(|| "card-home".to_owned())
                        .icon(IconName::House)
                        .ghost()
                        .xsmall()
                        .tooltip(open_home)
                        .on_click(move |_, window, cx| open(window, cx)),
                ),
            )
            .children(line.map(|line| {
                div()
                    .mt_2p5()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .line_clamp(3)
                    .child(line)
            }))
            .children((!facts.paused && !away).then(|| self.card_needs(bot, reviewed, cx)))
            .into_any_element()
    }

    /// The picture, the name and the state of a bot, at the head of its card.
    fn card_header(&self, bot: &Bot, facts: &Facts, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let description = std::fs::read_to_string(bot.home.join("SOUL.md"))
            .ok()
            .and_then(|soul| soul_description(&soul));
        let name_tip = description.map_or_else(
            || bot.name.clone(),
            |description| format!("{}\n{description}", bot.name),
        );
        let (state_icon, state) = self.card_state(bot, facts, cx);
        let host = Icon::new(IconName::Laptop).size_3().text_color(muted);
        div()
            .flex()
            .items_start()
            .gap_2p5()
            .child(avatar_of(bot, px(40.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .id("card-host")
                                    .flex_none()
                                    .child(host)
                                    .tooltip(tip(tr("This computer").to_owned())),
                            )
                            .child(
                                div()
                                    .id("card-name")
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(bot.name.clone())
                                    .tooltip(tip(name_tip)),
                            ),
                    )
                    .child(
                        div()
                            .id("card-state")
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_color(muted)
                            .child(state_icon.flex_none())
                            .child(div().min_w_0().truncate().child(state.clone()))
                            .tooltip(tip(state)),
                    ),
            )
    }

    /// The mark and the words of what a bot is doing.
    fn card_state(&self, bot: &Bot, facts: &Facts, cx: &App) -> (Icon, String) {
        let muted = cx.theme().muted_foreground;
        let small = |icon: IconName| Icon::new(icon).size_3().text_color(muted);
        let status = self.agent_status(&bot.home);
        if facts.paused {
            (small(IconName::Pause), tr("Paused").to_owned())
        } else if facts.asks.is_some() || status == Some(Status::Waiting) {
            let icon = crate::look::status_icon(Status::Waiting, cx).size_3();
            (icon, tr("Needs permission").to_owned())
        } else if facts.replying.is_some() || status == Some(Status::Working) {
            let icon = crate::look::status_icon(Status::Working, cx).size_3();
            let doing = facts.replying.clone();
            (icon, doing.unwrap_or_else(|| tr("Working").to_owned()))
        } else {
            (small(IconName::Circle).size_2(), tr("Idle").to_owned())
        }
    }

    /// Show the workspace of a bot with its Home in the right sidebar.
    fn open_bots_home(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_bot(folder, window, cx);
        if self.side != Some(Side::BotHome) {
            self.toggle_side(Side::BotHome, window, cx);
        }
    }

    /// The chats and workers of a bot that wait for the owner, each with whether it asks to approve something.
    fn asks_of(&self, bot: &Bot, cx: &App) -> Vec<(String, bool)> {
        let kept = HomeChat::read(&bot.home);
        let home = kept.as_ref().and_then(|home| home.tab.as_deref());
        let mut asks = Vec::new();
        let tabs = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_ref() == Some(&bot.home))
            .flat_map(|w| w.tabs.iter().enumerate());
        for (at, tab) in tabs {
            if tab.status == Some(Status::Waiting) {
                let file = tab.status_file.as_deref();
                let approval = matches!(file.and_then(Said::read), Some(Said::Tool { .. }));
                let title = if file.is_some() && file == home {
                    trf("Your chat with {}", &[&bot.name])
                } else {
                    self.tab_title(tab, at, cx)
                };
                asks.push((title, approval));
            }
            for child in self.sidebar.children.get(&tab.id).into_iter().flatten() {
                if child.status == Status::Waiting {
                    asks.push((child.title().to_owned(), false));
                }
            }
        }
        asks
    }

    /// What needs the owner, named in a line each, and the way to it. Nothing while nothing does.
    fn card_needs(
        &self,
        bot: &Bot,
        review: impl Fn(&mut Window, &mut App) + 'static,
        cx: &Context<Self>,
    ) -> Div {
        /// Asks listed by name; the rest are counted.
        const SHOWN: usize = 3;
        let asks = self.asks_of(bot, cx);
        let items = self.need_you(&bot.folder);
        let total = asks.len() + items;
        if total == 0 {
            return div();
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let glyph =
            |icon: IconName, color: Hsla| Icon::new(icon).size_3().flex_none().text_color(color);
        let heading = if total == 1 {
            tr("1 thing needs you").to_owned()
        } else {
            trf("{} things need you", &[&total.to_string()])
        };
        let more = asks.len().saturating_sub(SHOWN);
        let rows = asks.into_iter().take(SHOWN).map(|(title, approval)| {
            let (icon, detail) = if approval {
                (IconName::Shield, tr("Wants your approval"))
            } else {
                (IconName::CircleQuestionMark, tr("Waiting for your answer"))
            };
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(glyph(icon, theme.warning))
                .child(div().min_w_0().truncate().child(title))
                .child(
                    div()
                        .flex_none()
                        .text_color(muted)
                        .child(format!("· {detail}")),
                )
        });
        let more = (more > 0).then(|| {
            let words = if more == 1 {
                tr("+1 more ask").to_owned()
            } else {
                trf("+{} more asks", &[&more.to_string()])
            };
            div().pl(px(18.)).text_color(muted).child(words)
        });
        let flagged = (items > 0).then(|| {
            let words = if items == 1 {
                tr("1 item it flagged for you").to_owned()
            } else {
                trf("{} items it flagged for you", &[&items.to_string()])
            };
            div()
                .debug_selector(move || format!("card-items-{items}"))
                .flex()
                .items_center()
                .gap_1p5()
                .child(glyph(IconName::Inbox, muted))
                .child(div().min_w_0().truncate().child(words))
        });
        div()
            .mt_2p5()
            .pt_2()
            .border_t_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .id("card-review")
                    .debug_selector(move || format!("card-review-{total}"))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .py_0p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|it| it.bg(theme.accent))
                    .font_weight(FontWeight::MEDIUM)
                    .child(div().flex_1().min_w_0().truncate().child(heading))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_0p5()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(muted)
                            .child(tr("Review"))
                            .child(glyph(IconName::ArrowRight, muted)),
                    )
                    .on_click(move |_, window, cx| review(window, cx)),
            )
            .children(rows)
            .children(more)
            .children(flagged)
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
            waits: vec![("digest".to_owned(), now + 60)],
            purpose: Some("Watches the build".to_owned()),
            ..Facts::default()
        };
        let kind = |facts: &Facts| facts.line(now).map(|(kind, _)| kind);
        assert_eq!(kind(&facts), Some(Kind::Said));
        facts.said = None;
        assert_eq!(kind(&facts), Some(Kind::Wait));
        let words = |facts: &Facts| facts.line(now).map(|(_, words)| words);
        facts.waits.push(("review".to_owned(), now + 90));
        assert_eq!(words(&facts).as_deref(), Some("Waiting on 2 events"));
        // A deadline that has passed is no wait.
        facts.waits = vec![("digest".to_owned(), now)];
        assert_eq!(kind(&facts), Some(Kind::Purpose));
        // What needs the owner elsewhere is counted at the end of the row, not said in its second line.
        facts.need_you = 2;
        assert_eq!(kind(&facts), Some(Kind::Purpose));
        assert_eq!(facts.needing(), 2);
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
        facts.asks = Some("Which branch?".to_owned());
        assert_eq!(
            facts.line(now),
            Some((Kind::NeedsYou, "Which branch?".to_owned()))
        );
        assert_eq!(facts.needing(), 3);
        facts.paused = true;
        assert_eq!(facts.needing(), 0);
        assert_eq!(kind(&facts), Some(Kind::Paused));
    }
}
