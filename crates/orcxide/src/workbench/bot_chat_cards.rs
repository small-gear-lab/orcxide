// The cards of a saved automation and of an added tool follow Orca (https://github.com/stablyai/orca), commit
// 7873f6ff7:
//   src/renderer/src/components/native-chat/automation-run/NativeChatAutomationSavedRow.tsx
//   src/renderer/src/components/native-chat/automation-run/NativeChatWebhookSetupCard.tsx
//   src/renderer/src/components/native-chat/NativeChatAutomationCardDetails.tsx
//   src/renderer/src/components/native-chat/NativeChatToolAddedCard.tsx
//   src/shared/bots/tools/bot-tool-added-card-view.ts
//   src/renderer/src/components/native-chat/NativeChatMemoryUpdatedRow.tsx
//   src/shared/bots/soul-memory/bot-memory-updated-note.ts
//   src/main/bots/soul-memory/bot-turn-memory-receipt.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The cards of a chat about what its agent saved: an automation and a tool, shown as they are now, and what a turn
//! changed in the memory.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Bot, CardKind, ChatCard, ChatCards, HIDDEN_VALUE, MemorySnapshot};

use super::Workbench;
use super::bot_automations::{Cadence, WEEKDAYS, said_by};
use super::bot_cards::{Card, agent_name};
use super::bot_page::PageView;
use super::bots::Roster;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::settings::switch;
use super::side::Side;
use crate::automations::{Automation, Outcome, ResultsTo, RunsIn};
use crate::bot_tools;
use crate::github::Trigger;
use crate::i18n::{tr, trf};
use crate::webhook;

/// A turn that runs in a chat of a bot.
pub(super) struct Turn {
    home: PathBuf,
    before: MemorySnapshot,
    /// No other chat of the bot worked and the owner saved nothing while it ran: what changed is its own.
    alone: bool,
}

impl Roster {
    /// The turns that run for the bot at `home` cannot tell any more what they changed.
    pub(super) fn forget_turns(&mut self, home: &Path) {
        for turn in self.turns.values_mut() {
            turn.alone &= turn.home != home;
        }
    }
}

/// What the store says now of the automation of a card.
enum Now {
    Unread,
    Deleted,
    Here(Box<Automation>),
}

/// As many runs as an opened card lists.
const RECENT_RUNS: usize = 3;

impl Workbench {
    /// An agent began to work in `home`, reporting to `chat`.
    pub(super) fn begin_turn(&mut self, home: &Path, chat: &Path) {
        if self.bots.turns.contains_key(chat) || !self.bots.list.iter().any(|b| b.home == home) {
            return;
        }
        // A chat that was closed while it worked has no turn any more.
        let open = |file: &Path| {
            let mut panes = self.panes.values();
            panes.any(|pane| pane.status_file.as_deref() == Some(file))
        };
        self.bots.turns.retain(|file, _| open(file));
        let Ok(before) = MemorySnapshot::read(home) else {
            return;
        };
        let alone = !self.bots.turns.values().any(|turn| turn.home == home);
        self.bots.forget_turns(home);
        let home = home.to_owned();
        let turn = Turn {
            home,
            before,
            alone,
        };
        self.bots.turns.insert(chat.to_owned(), turn);
    }

    /// Say in each of these chats what its turn changed in the memory; whether any card was made.
    pub(super) fn end_turns(&mut self, chats: Vec<PathBuf>) -> bool {
        let mut said = false;
        for chat in chats {
            let Some(turn) = self.bots.turns.remove(&chat) else {
                continue;
            };
            let bot = self.bots.list.iter().find(|b| b.home == turn.home);
            let tidied = bot.is_some_and(|b| self.bots.tidying.as_ref() == Some(&b.folder));
            if !turn.alone || tidied {
                continue;
            }
            let after = MemorySnapshot::read(&turn.home);
            let Some(card) = after.ok().and_then(|after| turn.before.receipt(&after)) else {
                continue;
            };
            let now = jiff::Timestamp::now().as_second();
            match ChatCards::new(&turn.home).add(now, chat, card) {
                Ok(_) => said = true,
                Err(error) => eprintln!("orcxide: {error}"),
            }
        }
        if said {
            self.read_cards();
        }
        said
    }

    /// "Memory updated" with how much changed, which opens to each change.
    pub(super) fn memory_card(
        &self,
        bot: &Bot,
        card: &ChatCard,
        cx: &Context<Self>,
    ) -> Option<Card> {
        let CardKind::Memory {
            added,
            removed,
            topics,
            other,
        } = &card.card
        else {
            return None;
        };
        let muted = cx.theme().muted_foreground;
        let (head, open) = self.card_head(bot, card, IconName::Brain, cx);
        let head = head.child(div().min_w_0().truncate().child(memory_summary(
            added.len(),
            removed.len(),
            topics.len(),
            *other,
        )));
        let id = card.id;
        let home = bot.folder.clone();
        let row = |label: &'static str, text: &str| {
            let text = if text == HIDDEN_VALUE {
                tr("value hidden").to_owned()
            } else {
                text.to_owned()
            };
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(muted)
                        .child(tr(label)),
                )
                .child(div().min_w_0().text_sm().child(text))
        };
        let details = open.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(added.iter().map(|text| row("Added", text)))
                .children(
                    removed
                        .iter()
                        .map(|text| row("Removed", text).line_through()),
                )
                .children(
                    topics
                        .iter()
                        .map(|text| row("Note changed", text).font_family("monospace")),
                )
                .when(*other, |d| {
                    d.child(div().text_sm().child(tr("MEMORY.md changed")))
                })
                .child(
                    div().flex().child(
                        Button::new(SharedString::from(format!("card-memory-{id}")))
                            .debug_selector(move || format!("card-memory-{id}"))
                            .link()
                            .xsmall()
                            .label(tr("Open memory"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.go_to_bot_page(&home, window, cx);
                                this.show_page(PageView::Memory, window, cx);
                            })),
                    ),
                )
        });
        Some(Card {
            at: card.at,
            waits: false,
            element: div()
                .flex()
                .flex_col()
                .gap_1()
                .child(head)
                .children(details)
                .into_any_element(),
        })
    }

    /// "Created automation" or "Updated automation" with its name, which opens in place to what it does now; an
    /// automation with a webhook is a card that gives its URL instead.
    pub(super) fn automation_card(
        &self,
        bot: &Bot,
        card: &ChatCard,
        name: &str,
        updated: bool,
        cx: &Context<Self>,
    ) -> Card {
        let store = self.bots.automations.as_ref();
        let kept = store.and_then(|store| store.automations().ok());
        let found = kept.map_or(Now::Unread, |all| {
            let found = all.into_iter().find(|a| a.name == name);
            found.map_or(Now::Deleted, |a| Now::Here(Box::new(a)))
        });
        let element = match &found {
            Now::Here(automation) if automation.on == Some(Trigger::Webhook) => {
                self.webhook_setup(bot, card, automation, cx)
            }
            _ => self.automation_row_card(bot, card, name, updated, &found, cx),
        };
        Card {
            at: card.at,
            waits: false,
            element,
        }
    }

    /// Go to the home of a bot, with its page beside it.
    pub(super) fn go_to_bot_page(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_bot(folder, window, cx);
        if self.side != Some(Side::BotHome) {
            self.toggle_side(Side::BotHome, window, cx);
        }
    }

    /// The head of a card that opens in place, and the number by which it is opened.
    fn card_head(
        &self,
        bot: &Bot,
        card: &ChatCard,
        icon: IconName,
        cx: &Context<Self>,
    ) -> (Stateful<Div>, bool) {
        let key = (bot.folder.clone(), card.id);
        let open = self.bots.open_card.as_ref() == Some(&key);
        let id = card.id;
        let head = div()
            .id(SharedString::from(format!("card-{id}")))
            .debug_selector(move || format!("card-{id}"))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(
                Icon::new(icon)
                    .size_3p5()
                    .text_color(cx.theme().muted_foreground),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.bots.open_card = (!open).then(|| key.clone());
                cx.notify();
            }));
        (head, open)
    }

    fn automation_row_card(
        &self,
        bot: &Bot,
        card: &ChatCard,
        name: &str,
        updated: bool,
        found: &Now,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (head, open) = self.card_head(bot, card, IconName::Clock, cx);
        let lead = if updated {
            tr("Updated automation")
        } else {
            tr("Created automation")
        };
        let automation = match found {
            Now::Here(automation) => Some(&**automation),
            Now::Unread | Now::Deleted => None,
        };
        let when = automation.map(when_words);
        let status = automation.map(|automation| {
            if automation.paused {
                tr("Paused").to_owned()
            } else {
                when_words(automation)
            }
        });
        let facts = automation.map(|automation| {
            let own = (automation.agent != bot.settings.agent)
                .then(|| trf("on {}", &[agent_name(&automation.agent)]));
            let paused = automation.paused.then(|| tr("paused").to_owned());
            [when, own, Some(results_fact(automation)), paused]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
        });
        let head = head
            .child(div().flex_none().text_color(muted).child(lead))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(name.to_owned()),
            )
            .children(status.map(|status| div().flex_none().text_color(muted).child(status)));
        let note = |text: &str| div().text_sm().text_color(muted).child(text.to_owned());
        let details = open.then(|| match found {
            Now::Unread => note(tr("Couldn’t read this automation")),
            Now::Deleted => note(tr("This automation was deleted")),
            Now::Here(automation) => self.automation_details(bot, card, automation, cx),
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(head)
            .children(facts.map(|facts| div().text_xs().text_color(muted).child(facts)))
            .children(details)
            .into_any_element()
    }

    /// What an opened card of an automation says of it, and what can be done with it.
    fn automation_details(
        &self,
        bot: &Bot,
        card: &ChatCard,
        automation: &Automation,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let fact = |label: &'static str, value: String| {
            div()
                .flex()
                .gap_3()
                .child(
                    div()
                        .flex_none()
                        .w_20()
                        .text_xs()
                        .text_color(muted)
                        .child(tr(label)),
                )
                .child(div().flex_1().min_w_0().text_sm().child(value))
        };
        let runs_in = match automation.runs_in {
            RunsIn::Chat => tr("Chat"),
            RunsIn::New => tr("New chat"),
        };
        let recent = self.recent_runs(&automation.name, cx);
        let id = card.id;
        let home = bot.folder.clone();
        let actions = Self::automation_actions(card, automation, cx);
        let prompt = (!automation.prompt.is_empty()).then(|| {
            div()
                .line_clamp(6)
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .px_3()
                .py_2()
                .text_sm()
                .child(automation.prompt.clone())
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(fact("When", when_words(automation)))
            .child(fact("Runs in", runs_in.to_owned()))
            .child(fact("Results", results_place(automation)))
            .child(fact("Agent", agent_name(&automation.agent).to_owned()))
            .when(recent.is_empty(), |details| {
                details.child(div().text_sm().text_color(muted).child(tr("No runs yet")))
            })
            .children(recent)
            .children(prompt)
            .child(actions)
            .child(
                div().flex().child(
                    Button::new(SharedString::from(format!("card-page-{id}")))
                        .debug_selector(move || format!("card-page-{id}"))
                        .link()
                        .xsmall()
                        .label(tr("Open page"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.go_to_bot_page(&home, window, cx);
                        })),
                ),
            )
    }

    /// The newest runs of an automation, the newest first.
    fn recent_runs(&self, name: &str, cx: &Context<Self>) -> Vec<Div> {
        let muted = cx.theme().muted_foreground;
        let store = self.bots.automations.as_ref();
        let history = store.and_then(|store| store.history().ok());
        let runs = history.as_ref().and_then(|history| history.runs.get(name));
        let now = jiff::Timestamp::now().as_second();
        runs.into_iter()
            .flatten()
            .rev()
            .take(RECENT_RUNS)
            .map(|run| {
                let outcome = match &run.outcome {
                    Outcome::Started(_) | Outcome::Asked => tr("Started"),
                    Outcome::Skipped => tr("Skipped"),
                    Outcome::Missed => tr("Missed"),
                    Outcome::Failed(_) => tr("Failed"),
                };
                div()
                    .flex()
                    .justify_between()
                    .gap_3()
                    .text_sm()
                    .child(outcome)
                    .child(div().text_xs().text_color(muted).child(ago(run.at, now)))
            })
            .collect()
    }

    /// "Run now", "Edit in chat" and the switch.
    fn automation_actions(card: &ChatCard, automation: &Automation, cx: &Context<Self>) -> Div {
        let (id, asked) = (card.id, card.chat.clone());
        let (name, paused) = (automation.name.clone(), automation.paused);
        let (ran, edited, turned) = (name.clone(), name.clone(), name);
        let small = |selector: String, label: &'static str| {
            let debug = selector.clone();
            button(SharedString::from(selector), tr(label), false, cx).debug_selector(move || debug)
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                small(format!("card-run-{id}"), "Run now").on_click(cx.listener(
                    move |_, _, window, cx| Self::automation("run", ran.clone(), window, cx),
                )),
            )
            .child(
                small(format!("card-edit-{id}"), "Edit in chat").on_click(cx.listener(
                    move |this, _, window, cx| {
                        let words = trf("Change “{}” so that ", &[&edited]);
                        // The chat of the card, which need not be the one in front.
                        let mut panes = this.panes.iter();
                        let pane = panes.find(|(_, p)| p.status_file.as_ref() == Some(&asked));
                        let pane = pane.map(|(&id, _)| id);
                        if let Some(chat) = pane.and_then(|id| this.chat_mut(id)) {
                            chat.composer.draft(&words, window, cx);
                        }
                    },
                )),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id(SharedString::from(format!("card-switch-{id}")))
                    .debug_selector(move || format!("card-switch-{id}"))
                    .cursor_pointer()
                    .child(switch(!paused, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pause_automation(&turned, !paused, cx);
                    })),
            )
    }

    /// "Set up a webhook": what the user needs next is its URL.
    fn webhook_setup(
        &self,
        bot: &Bot,
        card: &ChatCard,
        automation: &Automation,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let id = card.id;
        let name = automation.name.clone();
        let key = automation.token.clone().unwrap_or_default();
        let address = webhook::url(&name, &key);
        let copied = self.bots.copied_hooks.contains(&name);
        let (of, folder) = (name.clone(), bot.folder.clone());
        div()
            .debug_selector(move || format!("card-webhook-{id}"))
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("Set up a webhook"))
                    .children(automation.paused.then(|| tr("Paused"))),
            )
            .child(div().font_weight(FontWeight::MEDIUM).child(name.clone()))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("Point your service at this URL")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        button(
                            SharedString::from(format!("card-copy-{id}")),
                            tr("Copy URL"),
                            !copied,
                            cx,
                        )
                        .debug_selector(move || format!("card-copy-{id}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                            this.bots.copied_hooks.insert(of.clone());
                            cx.notify();
                        })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("card-key-{id}")))
                            .debug_selector(move || format!("card-key-{id}"))
                            .link()
                            .xsmall()
                            .label(tr("Key and signing secret"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.go_to_bot_page(&folder, window, cx);
                                this.unfold_hook(&name, cx);
                            })),
                    ),
            )
            .children(copied.then(|| div().text_xs().text_color(muted).child(tr("✓ URL copied"))))
            .into_any_element()
    }

    /// "Added X" with what it starts and "Remove", while the bot in `of` has it; "Removed X" afterwards.
    pub(super) fn tool_card(
        &self,
        card: &ChatCard,
        of: &str,
        name: &str,
        cx: &Context<Self>,
    ) -> Option<Card> {
        let muted = cx.theme().muted_foreground;
        let bot = self.bots.list.iter().find(|bot| bot.folder == of)?;
        let tools = bot_tools::read(&bot.home).ok()?;
        let tool = tools.iter().find(|tool| tool.name == name);
        let id = card.id;
        let lead = if tool.is_some() {
            tr("Added")
        } else {
            tr("Removed")
        };
        let remove = tool.map(|_| {
            let (bot, name) = (bot.clone(), name.to_owned());
            Button::new(SharedString::from(format!("card-remove-{id}")))
                .debug_selector(move || format!("card-remove-{id}"))
                .link()
                .xsmall()
                .label(tr("Remove"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_card_tool_removal(bot.clone(), name.clone(), window, cx);
                }))
        });
        let element = div()
            .debug_selector(move || format!("card-tool-{id}"))
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .child(Icon::new(IconName::Wrench).size_3p5().text_color(muted))
            .child(div().flex_none().text_color(muted).child(lead))
            .child(div().font_weight(FontWeight::MEDIUM).child(name.to_owned()))
            .children(tool.map(|tool| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .child(format!("· {}", bot_tools::detail(tool)))
            }))
            .child(div().flex_1())
            .children(remove)
            .into_any_element();
        Some(Card {
            at: card.at,
            waits: false,
            element,
        })
    }

    fn ask_card_tool_removal(
        &mut self,
        bot: Bot,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = trf("Remove {}?", &[&name]);
        let lines = vec![Line::Text(trf(
            "{} loses this tool, what was typed for it and its sign-in.",
            &[&bot.name],
        ))];
        let remove = Choice::new("remove-card-tool", "Remove", true, move |this, _, cx| {
            let signed = bot_tools::sign_ins(&bot.home).contains_key(&name);
            let removed = bot_tools::remove(&bot.home, &name).map(|_| ());
            if removed.is_ok() && signed {
                this.forget_sign_ins(&bot, vec![name.clone()], cx);
            }
            if let Err(error) = removed {
                this.sidebar.report(error);
            }
            this.read_bot_page(cx);
            cx.notify();
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }
}

/// "Memory updated · 2 added, 1 removed"; "N changes" when a list of the parts would be too long.
fn memory_summary(added: usize, removed: usize, notes: usize, other: bool) -> String {
    let title = tr("Memory updated");
    let count = added + removed + notes + usize::from(other);
    let kinds = [added, removed, notes].iter().filter(|&&n| n > 0).count();
    let of = |n: usize, one: &'static str, more: &'static str| {
        trf(if n == 1 { one } else { more }, &[&n.to_string()])
    };
    let said = if other || kinds > 2 {
        of(count, "{} change", "{} changes")
    } else {
        let parts = [
            (added > 0).then(|| trf("{} added", &[&added.to_string()])),
            (removed > 0).then(|| trf("{} removed", &[&removed.to_string()])),
            (notes > 0).then(|| of(notes, "{} note changed", "{} notes changed")),
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
    };
    format!("{title} · {said}")
}

/// When an automation runs, or on what.
fn when_words(automation: &Automation) -> String {
    if let Some(on) = automation.on {
        return tr(on.words()).to_owned();
    }
    let (cadence, day, at, minute) = said_by(&automation.schedule);
    match cadence {
        Cadence::Hourly => trf("Hourly at :{}", &[&minute]),
        Cadence::Daily => trf("Daily at {}", &[&at]),
        Cadence::Weekdays => trf("Weekdays at {}", &[&at]),
        Cadence::Weekly => trf("{} at {}", &[tr(WEEKDAYS[day]), &at]),
        Cadence::Custom => automation.schedule.clone(),
    }
}

/// The words of the facts line for where results go.
fn results_fact(automation: &Automation) -> String {
    if automation.runs_in == RunsIn::Chat {
        return tr("results to Chat").to_owned();
    }
    match automation.results_to {
        ResultsTo::Chat | ResultsTo::React => tr("results to Chat").to_owned(),
        ResultsTo::Thread => tr("results to the event's thread").to_owned(),
        ResultsTo::None => tr("results not sent").to_owned(),
        _ => trf("results to {}", &[&results_place(automation)]),
    }
}

/// Where the results of an automation go.
fn results_place(automation: &Automation) -> String {
    if automation.runs_in == RunsIn::Chat {
        return tr("Chat").to_owned();
    }
    let named = automation.send_to.clone().unwrap_or_default();
    match automation.results_to {
        ResultsTo::Chat | ResultsTo::React => tr("Chat").to_owned(),
        ResultsTo::Thread => tr("The event's thread").to_owned(),
        ResultsTo::None => tr("Nowhere").to_owned(),
        ResultsTo::Owner => tr("Me").to_owned(),
        ResultsTo::Channel => named,
        ResultsTo::Linear => trf("Linear {}", &[&named]),
    }
}

/// "3 min ago".
fn ago(at: i64, now: i64) -> String {
    let past = u64::try_from(at).ok().zip(u64::try_from(now).ok());
    match past.and_then(|(at, now)| crate::dashboard::ago(at, now)) {
        Some((count, unit)) => trf("{} ago", &[&format!("{count}{unit}")]),
        None => tr("just now").to_owned(),
    }
}
