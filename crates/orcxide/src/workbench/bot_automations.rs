// The automations on the page of a bot follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/bots/BotUpcomingSection.tsx
//   src/renderer/src/components/bots/BotUpcomingRows.tsx
//   src/renderer/src/components/bots/bot-upcoming-copy.ts
//   src/renderer/src/components/automations/authoring/AutomationSchedulePicker.tsx
//   src/renderer/src/components/automations/authoring/automation-draft-model.ts
//   src/main/bots/bot-automations-removal.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The automations of a bot, those that run in its home: listed with their next time, made from its page and removed
//! with it.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use orcxide_core::Bot;

use super::Workbench;
use super::bot_page::BotPage;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::sidebar::small;
use crate::automations::{Automation, Outcome, Schedule, Store};
use crate::cli::automation::add;
use crate::i18n::{tr, trf};

/// As many as the page lists before it points to the page of all automations.
const SHOWN: usize = 5;
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// One automation, as the page says it.
pub(super) struct Row {
    name: String,
    /// The schedule, or the event.
    on: String,
    prompt: String,
    /// When it runs next, or on what.
    when: String,
    /// Its last run did not happen.
    failed: bool,
    next: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cadence {
    Hourly,
    Daily,
    Weekdays,
    Weekly,
    Custom,
}

impl Cadence {
    const ALL: [Self; 5] = [
        Self::Hourly,
        Self::Daily,
        Self::Weekdays,
        Self::Weekly,
        Self::Custom,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Hourly => "Hourly",
            Self::Daily => "Daily",
            Self::Weekdays => "Weekdays",
            Self::Weekly => "Weekly",
            Self::Custom => "Custom cron",
        }
    }
}

/// An automation that is being written.
pub(super) struct Form {
    name: Entity<InputState>,
    prompt: Entity<TextareaState>,
    cadence: Cadence,
    /// The day of a weekly one, Sunday being 0.
    day: usize,
    time: Entity<InputState>,
    minute: Entity<InputState>,
    cron: Entity<InputState>,
}

/// The five fields of cron for what the form says; `time` is `HH:MM`, `minute` that of an hourly one.
fn cron(cadence: Cadence, day: usize, time: &str, minute: &str, custom: &str) -> Option<String> {
    let number = |text: &str, most: u8| text.trim().parse().ok().filter(|&n: &u8| n <= most);
    let clock = || {
        let (hour, minute) = time.split_once(':')?;
        Some(format!("{} {}", number(minute, 59)?, number(hour, 23)?))
    };
    Some(match cadence {
        Cadence::Hourly => format!("{} * * * *", number(minute, 59)?),
        Cadence::Daily => format!("{} * * *", clock()?),
        Cadence::Weekdays => format!("{} * * 1-5", clock()?),
        Cadence::Weekly => format!("{} * * {day}", clock()?),
        Cadence::Custom => custom.trim().to_owned(),
    })
}

/// "Today at 09:00", "Tomorrow at 09:00", or the date.
fn at_words(at: DateTime, now: DateTime) -> String {
    let time = at.strftime("%R").to_string();
    if at.date() == now.date() {
        trf("Today at {}", &[&time])
    } else if now.date().tomorrow().is_ok_and(|day| day == at.date()) {
        trf("Tomorrow at {}", &[&time])
    } else {
        at.strftime("%F %R").to_string()
    }
}

fn row(automation: Automation, failed: bool, now: i64, zone: &TimeZone) -> Row {
    let event = automation.on.map(|on| on.name().to_owned());
    let next = match event {
        Some(_) => None,
        None => Schedule::parse(&automation.schedule)
            .ok()
            .and_then(|schedule| schedule.next(now, zone)),
    };
    let time = |at: i64| Timestamp::from_second(at).map(|at| zone.to_datetime(at));
    let when = match (&event, next.map(time).zip(Some(time(now)))) {
        (Some(event), _) => trf("On {}", &[event]),
        (None, Some((Ok(at), Ok(now)))) => at_words(at, now),
        _ => tr("Never").to_owned(),
    };
    Row {
        name: automation.name,
        on: event.unwrap_or(automation.schedule),
        prompt: automation.prompt,
        when,
        failed,
        next,
    }
}

/// The automations of the bot whose home this is: failed first, then the soonest.
pub(super) fn automations_of(store: Option<&Store>, home: &Path) -> Result<Vec<Row>, String> {
    let Some(store) = store else {
        return Ok(Vec::new());
    };
    let history = store.history()?;
    let now = Timestamp::now().as_second();
    let zone = TimeZone::system();
    let mut rows: Vec<Row> = store
        .automations()?
        .into_iter()
        .filter(|automation| automation.directory == home)
        .map(|automation| {
            let last = history.runs.get(&automation.name).and_then(|r| r.last());
            let failed =
                last.is_some_and(|run| matches!(run.outcome, Outcome::Failed(_) | Outcome::Missed));
            row(automation, failed, now, &zone)
        })
        .collect();
    rows.sort_by_key(|row| (!row.failed, row.next.unwrap_or(i64::MAX)));
    Ok(rows)
}

impl Workbench {
    fn new_automation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |value: &'static str, placeholder: &'static str| {
            let input = Self::enter_input(Self::create_automation, window, cx);
            input.update(cx, |input, cx| {
                input.set_value(value, window, cx);
                input.set_placeholder(placeholder, window, cx);
            });
            input
        };
        let (name, time) = (field("", tr("Name")), field("09:00", "HH:MM"));
        let (minute, custom) = (field("0", "0–59"), field("", "0 9 * * 1-5"));
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder(tr("Set up an automation that "))
        });
        name.update(cx, |input, cx| input.focus(window, cx));
        let form = Form {
            name,
            prompt,
            cadence: Cadence::Weekdays,
            day: 1,
            time,
            minute,
            cron: custom,
        };
        if let Some(page) = self.page_mut() {
            page.form = Some(form);
            page.problem = None;
        }
        cx.notify();
    }

    fn close_automation_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = self.page_mut() {
            page.form = None;
            page.problem = None;
        }
        self.focus_active(window, cx);
    }

    /// Make what the form says, or say what is wrong with it.
    pub(super) fn create_automation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((bot, page)) = self.page_here() else {
            return;
        };
        let Some(form) = &page.form else {
            return;
        };
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let name = value(&form.name);
        let prompt = form.prompt.read(cx).value().trim().to_owned();
        let schedule = cron(
            form.cadence,
            form.day,
            &value(&form.time),
            &value(&form.minute),
            &value(&form.cron),
        );
        let (bot, store) = (bot.clone(), self.bots.automations.as_ref());
        let made = Self::make_automation(store, &bot, &name, &prompt, schedule);
        match made {
            Ok(()) => self.close_automation_form(window, cx),
            Err(problem) => {
                if let Some(page) = self.page_mut() {
                    page.problem = Some(problem);
                }
            }
        }
        self.read_bot_page(cx);
        cx.notify();
    }

    fn make_automation(
        store: Option<&Store>,
        bot: &Bot,
        name: &str,
        prompt: &str,
        schedule: Option<String>,
    ) -> Result<(), String> {
        if name.is_empty() {
            return Err(tr("Give it a name.").to_owned());
        }
        // It is an argument of the agent: with a `-` in front it would be taken for an option.
        if prompt.is_empty() || prompt.starts_with('-') {
            return Err(tr("Write a prompt that does not start with a dash.").to_owned());
        }
        let schedule = schedule.ok_or_else(|| tr("Give a time as HH:MM.").to_owned())?;
        Schedule::parse(&schedule)?;
        let store = store.ok_or_else(|| tr("The automations cannot be kept here.").to_owned())?;
        if store.automations()?.iter().any(|a| a.name == name) {
            return Err(tr("Another automation already has that name.").to_owned());
        }
        // What runs is the bot, whatever is named here.
        let agent = bot.settings.agent.split(':').next();
        let agent = if agent == Some("codex") {
            "codex"
        } else {
            "claude"
        };
        let options = [
            "--schedule",
            &schedule,
            "--agent",
            agent,
            "--prompt",
            prompt,
        ];
        add(store, &bot.home, name, &options)
    }

    fn ask_automation_deletion(
        &mut self,
        name: String,
        lines: [String; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = trf("Delete {}?", &[&name]);
        let lines = lines.into_iter().map(Line::Item).collect();
        let delete = Choice::new("delete-automation", "Delete", true, move |this, _, cx| {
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
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The section of the home of a bot that lists its automations.
    pub(super) fn bot_automations_section(bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_xs().text_color(muted).child(tr("Automations")))
            .child(
                small("new-automation", IconName::Plus)
                    .debug_selector(|| "new-automation".to_owned())
                    .tooltip(|window, cx| Tooltip::new(tr("New automation")).build(window, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_automation(window, cx);
                    })),
            );
        let section = div().flex().flex_col().gap_1().child(heading);
        let rows = match &page.automations {
            Ok(rows) => rows,
            Err(error) => {
                return section.child(div().text_xs().text_color(muted).child(error.clone()));
            }
        };
        let empty = rows.is_empty().then(|| {
            div().text_xs().text_color(muted).child(trf(
                "Ask {} in chat to run something on a schedule or when something happens.",
                &[&bot.name],
            ))
        });
        let more = (rows.len() > SHOWN).then(|| {
            div()
                .id("all-automations")
                .text_xs()
                .text_color(muted)
                .cursor_pointer()
                .child(trf("All {} automations", &[&rows.len().to_string()]))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_automations(window, cx);
                }))
        });
        let listed = rows.iter().take(SHOWN).enumerate();
        section
            .children(empty)
            .children(listed.map(|(at, row)| Self::automation_row(at, row, cx)))
            .children(more)
    }

    fn automation_row(at: usize, row: &Row, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let action = |id: &'static str, icon: IconName, said: &'static str| {
            small((id, at), icon)
                .debug_selector(move || format!("{id}-{at}"))
                .text_color(muted)
                .tooltip(move |window, cx| Tooltip::new(tr(said)).build(window, cx))
        };
        let run = row.name.clone();
        let (name, lines) = (row.name.clone(), [row.on.clone(), row.prompt.clone()]);
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(row.name.clone()))
                    .child(
                        div()
                            .flex()
                            .gap_1p5()
                            .text_xs()
                            .text_color(muted)
                            .when(row.failed, |line| {
                                line.child(div().text_color(cx.theme().danger).child(tr("Failed")))
                            })
                            .child(row.when.clone()),
                    ),
            )
            .child(
                action("run-automation", IconName::Play, "Run now").on_click(cx.listener(
                    move |_, _, window, cx| Self::automation("run", run.clone(), window, cx),
                )),
            )
            .child(
                action("delete-automation", IconName::Trash, "Delete").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_automation_deletion(name.clone(), lines.clone(), window, cx);
                    },
                )),
            )
    }

    /// The form of a new automation, in place of the home of the bot's page.
    pub(super) fn automation_form(
        bot: &Bot,
        page: &BotPage,
        form: &Form,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let chip = |id: (&'static str, usize), label: &'static str, chosen: bool| {
            div()
                .id(id)
                .debug_selector(move || format!("{}-{}", id.0, id.1))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .when(chosen, |chip| {
                    chip.bg(cx.theme().secondary).font_weight(FontWeight::BOLD)
                })
                .child(tr(label))
        };
        let cadences = Cadence::ALL.into_iter().enumerate().map(|(at, cadence)| {
            chip(("cadence", at), cadence.label(), cadence == form.cadence).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(form) = this.page_mut().and_then(|page| page.form.as_mut()) {
                        form.cadence = cadence;
                    }
                    cx.notify();
                },
            ))
        });
        let days = (form.cadence == Cadence::Weekly).then(|| {
            let days = WEEKDAYS.into_iter().enumerate().map(|(day, name)| {
                chip(("day", day), name, day == form.day).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(form) = this.page_mut().and_then(|page| page.form.as_mut()) {
                            form.day = day;
                        }
                        cx.notify();
                    },
                ))
            });
            div().flex().flex_wrap().gap_1().children(days)
        });
        let (label, input) = match form.cadence {
            Cadence::Hourly => (tr("Minute"), &form.minute),
            Cadence::Custom => (tr("Custom cron"), &form.cron),
            _ => (tr("Time"), &form.time),
        };
        let titled = |title: &'static str| div().text_xs().text_color(muted).child(title);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pt_2()
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(div().truncate().text_color(muted).child(bot.name.clone()))
                    .child(div().text_color(muted).child("/"))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("New automation")),
                    ),
            )
            .child(titled(tr("Name")))
            .child(Input::new(&form.name).small())
            .child(titled(tr("Prompt")))
            .child(Textarea::new(&form.prompt))
            .child(div().flex().flex_wrap().gap_1().children(cadences))
            .children(days)
            .child(titled(label))
            .child(Input::new(input).small())
            .children(
                page.problem
                    .clone()
                    .map(|said| div().text_xs().text_color(cx.theme().danger).child(said)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_1()
                    .child(
                        button("cancel-automation", tr("Cancel"), false, cx)
                            .debug_selector(|| "cancel-automation".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_automation_form(window, cx);
                            })),
                    )
                    .child(
                        button("create-automation", tr("Create"), true, cx)
                            .debug_selector(|| "create-automation".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_automation(window, cx);
                            })),
                    ),
            )
    }
}

#[cfg(test)]
impl Workbench {
    /// Tests keep automations in a directory of their own.
    pub(super) fn set_automations(&mut self, store: Store) {
        self.bots.automations = Some(store);
    }

    pub(super) fn type_automation_prompt(
        &self,
        words: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = self.page_here().and_then(|(_, page)| page.form.as_ref());
        let prompt = form.expect("a form").prompt.clone();
        prompt.update(cx, |prompt, cx| prompt.set_value(words, window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::{Cadence, cron};

    #[test]
    fn the_cadence_says_the_five_fields() {
        let of = |cadence| cron(cadence, 3, "09:05", "30", " 1 2 * * * ");
        assert_eq!(of(Cadence::Hourly).as_deref(), Some("30 * * * *"));
        assert_eq!(of(Cadence::Daily).as_deref(), Some("5 9 * * *"));
        assert_eq!(of(Cadence::Weekdays).as_deref(), Some("5 9 * * 1-5"));
        assert_eq!(of(Cadence::Weekly).as_deref(), Some("5 9 * * 3"));
        assert_eq!(of(Cadence::Custom).as_deref(), Some("1 2 * * *"));
        assert_eq!(cron(Cadence::Daily, 0, "25:00", "0", ""), None);
        assert_eq!(cron(Cadence::Hourly, 0, "", "60", ""), None);
    }
}
