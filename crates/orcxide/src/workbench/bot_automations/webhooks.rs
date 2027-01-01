// The webhooks card on the page of a bot follows Orca (https://github.com/stablyai/orca), commit 2d3012bf3:
//   src/renderer/src/components/bots/webhooks/BotWebhooksCard.tsx
//   src/renderer/src/components/bots/webhooks/WebhookHookRow.tsx
//   src/renderer/src/components/bots/webhooks/WebhookRecentCalls.tsx
//   src/renderer/src/components/bots/webhooks/WebhookRotateDialog.tsx
//   src/renderer/src/components/bots/webhooks/WebhookSecretDialog.tsx
//   src/renderer/src/components/bots/webhooks/webhook-call-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The webhooks of a bot: its automations that a call starts, with their address, their checks and their recent
//! calls, and what rotates, pauses and deletes them.

use crate::cli::automation::RUN_KEY;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use orcxide_core::Bot;
use orcxide_core::ChatResults;

use super::Row;
use crate::automations::{Automation, CallState, Line as CallLine, OldKey, ResultsTo, RunsIn};
use crate::github::Trigger;
use crate::i18n::{tr, trf};
use crate::webhook::{self, Sender, Signature};
use crate::workbench::Workbench;
use crate::workbench::bot_page::BotPage;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

/// How many recent calls show before "Show all".
const CALLS: usize = 5;
/// How long a rotated key keeps working, when it is asked to.
const OVERLAP: i64 = 24 * 3600;

/// What of the card is open.
#[derive(Default)]
pub(in crate::workbench) struct Card {
    /// The hook that is unfolded, or folded by the user; one alone is open by itself.
    open: Option<String>,
    all_calls: bool,
    /// The signature that is being set.
    signing: Option<Signing>,
}

struct Signing {
    name: String,
    sender: Sender,
    /// The secret is the sender's, pasted; else orcxide makes it.
    paste: bool,
    input: Entity<gpui_kit::component::input::InputState>,
    /// A secret that was made, to be copied into the sender.
    made: Option<String>,
}

impl super::Workbench {
    /// Show the key and the signature of the webhook of this name on the page of its bot.
    pub(in crate::workbench) fn unfold_hook(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(page) = self.page_mut() {
            page.hooks.open = Some(name.to_owned());
        }
        cx.notify();
    }
}

fn time_ago(at: i64, now: i64) -> String {
    let (at, now) = (u64::try_from(at), u64::try_from(now));
    let past = at.ok().zip(now.ok());
    match past.and_then(|(at, now)| crate::dashboard::ago(at, now)) {
        Some((count, unit)) => trf("{} ago", &[&format!("{count}{unit}")]),
        None => tr("just now").to_owned(),
    }
}

/// One line of the recent calls: what happened, then why.
fn call_words(line: &CallLine) -> (String, &'static str) {
    let count = line.count.to_string();
    match line.state {
        CallState::Started => (tr("Started").to_owned(), ""),
        CallState::Ignored => (tr("Ignored").to_owned(), "didn’t match Only when"),
        CallState::Paused => (tr("Paused").to_owned(), "nothing started"),
        CallState::Refused => (
            trf("Refused ×{}", &[&count]),
            "wrong key or signature · nothing kept",
        ),
        CallState::OverBudget => (
            trf("Over budget ×{}", &[&count]),
            "too many calls · nothing kept",
        ),
        CallState::Duplicate => (trf("Duplicate ×{}", &[&count]), "already received"),
    }
}

fn results_words(automation: &Automation) -> String {
    let elsewhere = match automation.results_to {
        ResultsTo::Owner => Some(tr("Me").to_owned()),
        ResultsTo::Channel | ResultsTo::Linear => automation.send_to.clone(),
        _ => None,
    };
    if let Some(place) = elsewhere {
        return trf("results to {}", &[&place]);
    }
    if automation.runs_in == RunsIn::Chat || automation.results_to != ResultsTo::None {
        tr("results to Chat").to_owned()
    } else {
        tr("results not sent").to_owned()
    }
}

/// What a call has to pass to start a run.
fn only_when(automation: &Automation) -> Vec<String> {
    let mut said: Vec<String> = automation.filters.iter().map(ToString::to_string).collect();
    if let Some(text) = &automation.contains {
        said.push(trf("the body contains “{}”", &[text]));
    }
    if said.is_empty() {
        said.push(tr("Every call").to_owned());
    }
    said
}

fn checks_words(signature: Option<&Signature>) -> String {
    signature.map_or_else(
        || tr("The key in the URL or header").to_owned(),
        |s| trf("{} signature, with its signing secret", &[s.sender.name()]),
    )
}

impl Workbench {
    /// Change the automation `name` of the page, and read the page again.
    fn change_hook(
        &mut self,
        name: &str,
        change: impl FnOnce(&mut Automation),
        cx: &mut Context<Self>,
    ) {
        let kept = self.bots.automations.as_ref().map(|store| {
            store.change(|all| {
                let found = all.iter_mut().find(|a| a.name == name);
                change(found.ok_or_else(|| trf("there is no automation {}", &[name]))?);
                Ok(())
            })
        });
        self.read_bot_page(cx);
        if let (Some(Err(error)), Some(page)) = (kept, self.page_mut()) {
            page.problem = Some(error);
        }
        cx.notify();
    }

    fn set_card(&mut self, set: impl FnOnce(&mut Card), cx: &mut Context<Self>) {
        if let Some(page) = self.page_mut() {
            set(&mut page.hooks);
        }
        cx.notify();
    }

    fn rotate_key(&mut self, name: &str, keep: bool, cx: &mut Context<Self>) {
        let now = Timestamp::now().as_second();
        match webhook::token() {
            Ok(new) => self.change_hook(
                name,
                |automation| {
                    let old = automation.token.replace(new);
                    automation.old_key = old.filter(|_| keep).map(|key| OldKey {
                        key,
                        until: now + OVERLAP,
                    });
                },
                cx,
            ),
            Err(error) => {
                if let Some(page) = self.page_mut() {
                    page.problem = Some(error.to_string());
                }
            }
        }
    }

    /// What a call of the hook `name` has waiting to be typed into the bot's Chat.
    fn waiting_call(&self, name: &str) -> Option<(ChatResults, String)> {
        let (_, page) = self.page_here()?;
        let rows = page.automations.as_ref().ok()?;
        let row = rows.iter().find(|row| row.automation.name == name)?;
        let results = ChatResults::new(&row.automation.directory);
        let key = format!("{RUN_KEY}{name}");
        let waits = results.owed().iter().any(|owed| owed.key == key);
        waits.then_some((results, key))
    }

    /// Cancel it: the key it was let in by is stopped, or its hook is gone.
    fn cancel_waiting_call(&mut self, name: &str) {
        if let Some((results, key)) = self.waiting_call(name)
            && let Err(error) = results.take(&key)
            && let Some(page) = self.page_mut()
        {
            page.problem = Some(error.to_string());
        }
    }

    /// Where the card says the results of the hook go.
    fn result_choices(row: &Row, page: &BotPage, cx: &Context<Self>) -> Div {
        let automation = &row.automation;
        let mut choices = vec![
            (ResultsTo::Chat, None, tr("Chat").to_owned()),
            (
                ResultsTo::React,
                None,
                tr("Chat, and the bot reacts").to_owned(),
            ),
            (ResultsTo::None, None, tr("Nowhere").to_owned()),
        ];
        choices.extend(page.channels.iter().map(|name| {
            if name == crate::result_places::OWNER {
                (ResultsTo::Owner, None, tr("Me").to_owned())
            } else {
                (ResultsTo::Channel, Some(name.clone()), name.clone())
            }
        }));
        let chips = choices
            .into_iter()
            .enumerate()
            .map(|(at, (to, named, said))| {
                let chosen = automation.results_to == to && automation.send_to == named;
                let name = automation.name.clone();
                button(("hook-results", at), said, chosen, cx)
                    .debug_selector(move || format!("hook-results-{at}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let named = named.clone();
                        let set = |automation: &mut Automation| {
                            automation.results_to = to;
                            automation.send_to = named;
                            // What is said where to send is of a run of its own.
                            automation.runs_in = RunsIn::New;
                        };
                        this.change_hook(&name, set, cx);
                    }))
            });
        div().flex().flex_wrap().gap_1().children(chips)
    }

    /// Ask how to rotate: what the senders have now stops working.
    fn ask_rotation(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = trf("Rotate the key for “{}”?", &[&name]);
        let lines = vec![
            Line::Text(tr("The URL gets a new key. Update every sender with it.").to_owned()),
            Line::Warning(
                tr("Stop the old key now: for a leaked key. Calls with it are refused at once.")
                    .to_owned(),
            ),
        ];
        let mut lines = lines;
        if self.waiting_call(&name).is_some() {
            lines.push(Line::Warning(
                tr("For a leaked key: the call that still waits for the Chat is cancelled.")
                    .to_owned(),
            ));
        }
        let kept = name.clone();
        let keep = Choice::new(
            "rotate-keep",
            "Keep the old key working for 24 hours",
            false,
            move |this, _, cx| this.rotate_key(&kept, true, cx),
        );
        let stop = Choice::new(
            "rotate-stop",
            "Stop the old key now",
            true,
            move |this, _, cx| {
                this.cancel_waiting_call(&name);
                this.rotate_key(&name, false, cx);
            },
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![keep, stop], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn ask_hook_deletion(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = trf("Delete “{}” and its webhook?", &[&name]);
        let lines = vec![Line::Warning(
            tr("Nothing else starts this automation, so it's deleted with its run history. The webhook's URL stops working, and calls still waiting are cancelled.")
                .to_owned(),
        )];
        let delete = Choice::new(
            "delete-hook-both",
            "Delete both",
            true,
            move |this, _, cx| {
                this.cancel_waiting_call(&name);
                let removed = this.bots.automations.as_ref().map(|store| {
                    store.change(|all| {
                        all.retain(|a| a.name != name);
                        Ok(())
                    })
                });
                this.read_bot_page(cx);
                if let (Some(Err(error)), Some(page)) = (removed, this.page_mut()) {
                    page.problem = Some(error);
                }
            },
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// A run of the hook as if it had been called.
    fn send_sample(&mut self, name: String, window: &Window, cx: &mut Context<Self>) {
        let now = Timestamp::now().as_second();
        let noted = self
            .bots
            .automations
            .as_ref()
            .map(|store| store.take_call(&name, now, CallState::Started, None, true, None));
        match noted {
            Some(Ok(CallState::Started)) => Self::automation("run", name, window, cx),
            Some(Err(error)) => {
                if let Some(page) = self.page_mut() {
                    page.problem = Some(error);
                }
            }
            // Too many ran; the card says so.
            _ => self.read_bot_page(cx),
        }
    }

    fn open_signing(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = Self::enter_input(Self::keep_signing, window, cx);
        let signing = Signing {
            name: name.to_owned(),
            sender: Sender::GitHub,
            paste: false,
            input,
            made: None,
        };
        self.set_card(|card| card.signing = Some(signing), cx);
    }

    fn signing(&mut self, set: impl FnOnce(&mut Signing), cx: &mut Context<Self>) {
        self.set_card(
            |card| {
                if let Some(signing) = card.signing.as_mut() {
                    set(signing);
                }
            },
            cx,
        );
    }

    /// Keep the secret that the panel says, asking first when one is kept already.
    fn keep_signing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, page)) = self.page_here() else {
            return;
        };
        let Some(signing) = &page.hooks.signing else {
            return;
        };
        let (name, sender) = (signing.name.clone(), signing.sender);
        let pasted = signing.paste || !sender.takes_ours();
        let secret = if pasted {
            let value = signing.input.read(cx).value().trim().to_owned();
            if value.is_empty() {
                return;
            }
            value
        } else {
            match sender.secret() {
                Ok(secret) => secret,
                Err(error) => {
                    if let Some(page) = self.page_mut() {
                        page.problem = Some(error.to_string());
                    }
                    return;
                }
            }
        };
        let replaces = page
            .automations
            .iter()
            .flatten()
            .any(|row| row.automation.name == name && row.automation.signature.is_some());
        if !replaces {
            self.keep_secret(&name, sender, secret, pasted, cx);
            return;
        }
        let title = tr("Change signing secret").to_owned();
        let lines = vec![
            Line::Text(trf(
                "orcxide then accepts only calls signed with this secret, so a leaked URL alone can’t start “{}”.",
                &[&name],
            )),
            Line::Warning(
                tr("The secret saved now is lost: calls signed with it are refused.").to_owned(),
            ),
        ];
        let change = Choice::new("change-secret", "Save", true, move |this, _, cx| {
            this.keep_secret(&name, sender, secret.clone(), pasted, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![change], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn keep_secret(
        &mut self,
        name: &str,
        sender: Sender,
        secret: String,
        pasted: bool,
        cx: &mut Context<Self>,
    ) {
        let signature = Signature {
            sender,
            secret: secret.clone(),
        };
        self.change_hook(name, |a| a.signature = Some(signature), cx);
        self.set_card(
            |card| {
                if pasted {
                    card.signing = None;
                } else if let Some(signing) = card.signing.as_mut() {
                    signing.made = Some(secret);
                }
            },
            cx,
        );
    }

    fn signing_panel(signing: &Signing, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().text_xs().text_color(muted).child(text);
        let panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .debug_selector(|| "signing".to_owned());
        let sender = signing.sender.name();
        let done = |label: &'static str| {
            button("signing-close", tr(label), false, cx)
                .debug_selector(|| "signing-close".to_owned())
                .on_click(
                    cx.listener(|this, _, _, cx| this.set_card(|card| card.signing = None, cx)),
                )
        };
        if let Some(secret) = signing.made.clone() {
            return panel
                .child(tr("Signing secret ready"))
                .child(note(trf(
                    "Copy it into {}’s webhook settings. From now on, calls must carry its signature.",
                    &[sender],
                )))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_1()
                        .child(
                            button("copy-secret", tr("Copy secret"), false, cx).on_click(
                                cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(secret.clone()));
                                }),
                            ),
                        )
                        .child(done("Done")),
                );
        }
        let senders = Sender::ALL.into_iter().enumerate().map(|(at, one)| {
            button(("sender", at), one.name(), one == signing.sender, cx)
                .debug_selector(move || format!("sender-{at}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.signing(|signing| signing.sender = one, cx);
                }))
        });
        let pasted = signing.paste || !signing.sender.takes_ours();
        let modes = signing.sender.takes_ours().then(|| {
            let mode = |id: &'static str, label: &'static str, paste: bool| {
                button(id, tr(label), signing.paste == paste, cx)
                    .debug_selector(move || id.to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.signing(|signing| signing.paste = paste, cx);
                    }))
            };
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(mode("secret-ours", "orcxide makes one", false))
                .child(mode("secret-theirs", "Paste the sender’s", true))
        });
        panel
            .child(note(tr("Sender").to_owned()))
            .child(div().flex().flex_wrap().gap_1().children(senders))
            .children(modes)
            .child(note(if pasted {
                tr("Use this when the sender gives you its own secret.").to_owned()
            } else {
                trf(
                    "orcxide makes this secret. You copy it into {} next.",
                    &[sender],
                )
            }))
            .children(pasted.then(|| Input::new(&signing.input).small()))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_1()
                    .child(done("Cancel"))
                    .child(
                        button(
                            "save-secret",
                            tr(if pasted { "Save" } else { "Generate secret" }),
                            true,
                            cx,
                        )
                        .debug_selector(|| "save-secret".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| this.keep_signing(window, cx))),
                    ),
            )
    }

    /// The calls of a hook, the newest first.
    fn recent_calls(row: &Row, all: bool, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let now = Timestamp::now().as_second();
        let listed = if all { row.calls.len() } else { CALLS };
        let calls = row.calls.iter().rev().take(listed).map(|line| {
            let (label, why) = call_words(line);
            let mut detail = vec![time_ago(line.at, now)];
            if !why.is_empty() {
                detail.push(tr(why).to_owned());
            }
            if line.sample {
                detail.push(tr("sample").to_owned());
            }
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .text_xs()
                .child(label)
                .child(div().text_color(muted).child(detail.join(" · ")))
        });
        let more = (row.calls.len() > CALLS).then(|| {
            div()
                .id("all-calls")
                .text_xs()
                .cursor_pointer()
                .text_color(cx.theme().primary)
                .child(tr(if all { "Show fewer" } else { "Show all" }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_card(|card| card.all_calls = !card.all_calls, cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .children(
                row.calls
                    .is_empty()
                    .then(|| div().text_xs().child(tr("No calls yet."))),
            )
            .children(calls)
            .children(more)
    }

    fn hook_detail(at: usize, row: &Row, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let automation = &row.automation;
        let titled = |title: &'static str| {
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(tr(title))
        };
        let small = |text: String| div().text_xs().child(text);
        let link = |id: &'static str, label: &'static str| {
            div()
                .id((id, at))
                .debug_selector(move || format!("{id}-{at}"))
                .text_xs()
                .cursor_pointer()
                .text_color(cx.theme().primary)
                .child(tr(label))
        };
        let name = automation.name.clone();
        let key = automation.token.clone().unwrap_or_default();
        let address = webhook::url(&name, &key);
        let shown = webhook::url(&name, "…");
        let copy = |id: &'static str, label: &'static str, what: String| {
            link(id, label).on_click(cx.listener(move |_, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(what.clone()));
            }))
        };
        let (rotate, delete, sample, sign) =
            (name.clone(), name.clone(), name.clone(), name.clone());
        let paused = automation.paused;
        let pause = name.clone();
        let signed = if automation.signature.is_some() {
            "Change…"
        } else {
            "Add a signature…"
        };
        let signing = page.hooks.signing.as_ref().filter(|s| s.name == name);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(titled("URL"))
            .child(small(shown))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(copy("copy-url", "Copy URL", address))
                    .child(copy("copy-key", "Copy key", key)),
            )
            .child(titled("Checks"))
            .child(small(checks_words(automation.signature.as_ref())))
            .child(link("sign-hook", signed).on_click(
                cx.listener(move |this, _, window, cx| this.open_signing(&sign, window, cx)),
            ))
            .children(signing.map(|signing| Self::signing_panel(signing, cx)))
            .child(titled("Starts"))
            .child(small(format!("“{name}” · {}", results_words(automation))))
            .child(Self::result_choices(row, page, cx))
            .child(titled("Only when"))
            .children(only_when(automation).into_iter().map(small))
            .child(titled("Recent calls"))
            .child(Self::recent_calls(row, page.hooks.all_calls, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .pt_1()
                    .when(!paused, |actions| {
                        actions.child(link("sample-hook", "Send a sample call").on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.send_sample(sample.clone(), window, cx);
                            }),
                        ))
                    })
                    .child(link("rotate-hook", "Rotate key…").on_click(cx.listener(
                        move |this, _, window, cx| this.ask_rotation(rotate.clone(), window, cx),
                    )))
                    .child(
                        link("pause-hook", if paused { "Resume" } else { "Pause" }).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.pause_automation(&pause, !paused, cx);
                            }),
                        ),
                    )
                    .child(link("delete-hook", "Delete hook…").on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.ask_hook_deletion(delete.clone(), window, cx);
                        },
                    ))),
            )
    }

    /// The card of the webhooks, when the bot has any.
    pub(in crate::workbench) fn webhooks_card(
        _bot: &Bot,
        page: &BotPage,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let muted = cx.theme().muted_foreground;
        let rows = page.automations.as_ref().ok()?;
        let hooks: Vec<&Row> = rows
            .iter()
            .filter(|row| row.automation.on == Some(Trigger::Webhook))
            .collect();
        if hooks.is_empty() {
            return None;
        }
        let now = Timestamp::now().as_second();
        let alone = hooks.len() == 1;
        let listed = hooks.into_iter().enumerate().map(|(at, row)| {
            let name = row.automation.name.clone();
            // One alone is open until it is folded.
            let open = page.hooks.open.as_ref();
            let open = open.map_or(alone, |open| *open == name);
            let last = row.calls.iter().rfind(|line| !line.sample);
            let status = match last {
                _ if row.automation.paused => tr("Paused").to_owned(),
                Some(line) => trf("Last call {}", &[&time_ago(line.at, now)]),
                None => tr("No calls yet").to_owned(),
            };
            let header = div()
                .id(("hook", at))
                .debug_selector(move || format!("hook-{at}"))
                .flex()
                .justify_between()
                .cursor_pointer()
                .child(div().truncate().child(name.clone()))
                .child(div().text_xs().text_color(muted).child(status))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = if open { String::new() } else { name.clone() };
                    this.set_card(|card| card.open = Some(next), cx);
                }));
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(header)
                .children(open.then(|| Self::hook_detail(at, row, page, cx)))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .debug_selector(|| "webhooks-card".to_owned())
                .child(div().text_xs().text_color(muted).child(tr("Webhooks")))
                .children(listed),
        )
    }
}
