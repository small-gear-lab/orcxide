// The automations on the page of a bot follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/bots/BotUpcomingSection.tsx
//   src/renderer/src/components/bots/BotUpcomingRows.tsx
//   src/renderer/src/components/bots/bot-upcoming-copy.ts
//   src/renderer/src/components/automations/authoring/AutomationSchedulePicker.tsx
//   src/renderer/src/components/automations/authoring/automation-draft-model.ts
//   src/main/bots/bot-automations-removal.ts
//   src/shared/automation-event-triggers.ts (at commit f1b33602821c, as is pausing from the row)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The automations of a bot, those that run in its home: listed with their next time, made, changed and paused from
//! its page, started by time or by an event, and removed with it.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use orcxide_core::Bot;

mod webhooks;
pub(super) use webhooks::Card;

use super::Workbench;
use super::bot_page::BotPage;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::settings::switch;
use super::sidebar::small;
use crate::automations::{Automation, Outcome, ResultsTo, RunsIn, Schedule, Store};
use crate::cli::automation::{add, change, logins};
use crate::github::Trigger;
use crate::i18n::{tr, trf};
use crate::webhook;

/// As many as the page lists before it points to the page of all automations.
const SHOWN: usize = 5;
pub(super) const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// One automation, as the page says it.
pub(super) struct Row {
    automation: Automation,
    /// When it runs next, or on what.
    when: String,
    /// Its last run did not happen.
    failed: bool,
    next: Option<i64>,
    /// The terminal of its latest run, when that one ran in one.
    terminal: Option<u64>,
    /// The recent calls of a webhook, the newest last.
    calls: Vec<crate::automations::Line>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cadence {
    Hourly,
    Daily,
    Weekdays,
    Weekly,
    Custom,
}

impl Cadence {
    pub(super) const ALL: [Self; 5] = [
        Self::Hourly,
        Self::Daily,
        Self::Weekdays,
        Self::Weekly,
        Self::Custom,
    ];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Hourly => "Hourly",
            Self::Daily => "Daily",
            Self::Weekdays => "Weekdays",
            Self::Weekly => "Weekly",
            Self::Custom => "Custom cron",
        }
    }
}

/// How many of `STARTS` are offered before the rest is asked for.
const FIRST: usize = 5;

/// What starts an automation, as the form offers it; none is a schedule.
const STARTS: [Option<Trigger>; 29] = [
    None,
    Some(Trigger::Issue),
    Some(Trigger::PullRequest),
    Some(Trigger::ChecksFailed),
    Some(Trigger::Webhook),
    Some(Trigger::Merged),
    Some(Trigger::PrClosed),
    Some(Trigger::IssueClosed),
    Some(Trigger::Comment),
    Some(Trigger::ReviewComment),
    Some(Trigger::Review),
    Some(Trigger::ChecksPassed),
    Some(Trigger::Labeled),
    Some(Trigger::DeployFinished),
    Some(Trigger::SecurityAlert),
    Some(Trigger::LinearAssigned),
    Some(Trigger::LinearCreated),
    Some(Trigger::LinearMoved),
    Some(Trigger::Mentioned),
    Some(Trigger::ReviewRequested),
    Some(Trigger::Assigned),
    Some(Trigger::PrReady),
    Some(Trigger::Conflicted),
    Some(Trigger::ChecksFinished),
    Some(Trigger::PrPushed),
    Some(Trigger::WorkflowFinished),
    Some(Trigger::LinearMentioned),
    Some(Trigger::MailReceived),
    Some(Trigger::MeetingSoon),
];

/// The cadence, day, time and minute that say these five fields; anything else is written as it is.
pub(super) fn said_by(cron: &str) -> (Cadence, usize, String, String) {
    let custom = (Cadence::Custom, 1, "09:00".to_owned(), "0".to_owned());
    let words: Vec<&str> = cron.split_whitespace().collect();
    let [minute, hour, "*", "*", day] = words[..] else {
        return custom;
    };
    let Ok(minute) = minute.parse::<u8>() else {
        return custom;
    };
    if hour == "*" && day == "*" {
        return (Cadence::Hourly, 1, "09:00".to_owned(), minute.to_string());
    }
    let Ok(hour) = hour.parse::<u8>() else {
        return custom;
    };
    let time = format!("{hour:02}:{minute:02}");
    let weekly = day.parse::<usize>().ok().filter(|&d| d < WEEKDAYS.len());
    match (day, weekly) {
        ("*", _) => (Cadence::Daily, 1, time, "0".to_owned()),
        ("1-5", _) => (Cadence::Weekdays, 1, time, "0".to_owned()),
        (_, Some(day)) => (Cadence::Weekly, day, time, "0".to_owned()),
        _ => custom,
    }
}

/// An automation that is being written.
pub(super) struct Form {
    /// The name of the one that is changed; none for a new one.
    editing: Option<String>,
    start: Option<Trigger>,
    /// Events of people who cannot write to the repository count too.
    anyone: bool,
    /// The logins that alone may start it, and those that never may.
    from: Entity<InputState>,
    except_from: Entity<InputState>,
    /// "Only when": what an event has to have.
    contains: Entity<InputState>,
    label: Entity<InputState>,
    subject: Entity<InputState>,
    /// Where it listens: repositories or Linear teams, and Linear projects.
    within: Entity<InputState>,
    projects: Entity<InputState>,
    /// Of mail, the addresses it went to; of a meeting, the minutes before it.
    to: Entity<InputState>,
    minutes: Entity<InputState>,
    /// It runs a single time, on the first event.
    once: bool,
    /// All that can start it are shown, not only the first ones.
    more: bool,
    name: Entity<InputState>,
    prompt: Entity<TextareaState>,
    cadence: Cadence,
    /// The day of a weekly one, Sunday being 0.
    day: usize,
    time: Entity<InputState>,
    minute: Entity<InputState>,
    cron: Entity<InputState>,
    runs_in: RunsIn,
    results_to: ResultsTo,
    /// The channel they go to, and the Linear issue as it is written.
    channel: Option<String>,
    issue: Entity<InputState>,
}

/// The five fields of cron for what the form says; `time` is `HH:MM`, `minute` that of an hourly one.
pub(super) fn cron(
    cadence: Cadence,
    day: usize,
    time: &str,
    minute: &str,
    custom: &str,
) -> Option<String> {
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
    let event = automation.on;
    let next = match event {
        Some(_) => None,
        None => Schedule::parse(&automation.schedule)
            .ok()
            .and_then(|schedule| schedule.next(now, zone)),
    }
    .or_else(|| automation.wait_due())
    .filter(|_| !automation.paused);
    let time = |at: i64| Timestamp::from_second(at).map(|at| zone.to_datetime(at));
    let when = match (&event, next.map(time).zip(Some(time(now)))) {
        _ if automation.paused => tr("Paused").to_owned(),
        _ if let Some(once) = automation.once => match once.by.map(time).zip(Some(time(now))) {
            Some((Ok(by), Ok(now))) => trf("Until {}", &[&at_words(by, now)]),
            _ => tr("No deadline").to_owned(),
        },
        (Some(_), _) => automation.on.map_or_default(|on| tr(on.words()).to_owned()),
        (None, Some((Ok(at), Ok(now)))) => at_words(at, now),
        _ => tr("Never").to_owned(),
    };
    Row {
        automation,
        when,
        failed,
        next,
        terminal: None,
        calls: Vec::new(),
    }
}

// Ported from `src/renderer/src/components/automations/details/automation-wont-fire.ts` of Orca
// (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see
// licenses/orca-MIT.txt.
/// Whether nothing can start the automation: its events come from mail or a calendar, and Google is off for its
/// bot (Orca's `automationWontFire`).
const fn unheard(on: Option<Trigger>, paused: bool, google: bool) -> bool {
    !google && !paused && matches!(on, Some(Trigger::MailReceived | Trigger::MeetingSoon))
}

/// Say on each row that will not run what it lacks.
pub(super) fn mark_unheard(rows: &mut [Row], google: bool) {
    for row in rows {
        if unheard(row.automation.on, row.automation.paused, google) {
            row.when = trf("Won’t run: needs the {} connector", &["Google"]);
        }
    }
}

/// What the header of a bot says while its own chat is quiet: the automation that runs in one of the `working`
/// terminals, else what runs next.
// As `botQuietLine` of `src/renderer/src/components/bots/panel/BotPanelHeader.tsx` of Orca
// (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see
// licenses/orca-MIT.txt.
pub(super) fn quiet_line(rows: &[Row], working: &[u64], now: i64, zone: &TimeZone) -> String {
    let running = rows
        .iter()
        .find(|row| row.terminal.is_some_and(|t| working.contains(&t)));
    if let Some(row) = running {
        return trf("Running {}", &[&row.automation.name]);
    }
    let next = rows
        .iter()
        .filter_map(|row| Some((row.next?, row.automation.name.as_str())))
        .min();
    let at = |at: i64| Timestamp::from_second(at).map(|at| zone.to_datetime(at));
    let Some((Ok(next), Ok(now), name)) = next.map(|(next, name)| (at(next), at(now), name)) else {
        return tr("Idle").to_owned();
    };
    let time = next.strftime("%R").to_string();
    let when = if next.date() == now.date() {
        time
    } else if now.date().tomorrow().is_ok_and(|day| day == next.date()) {
        trf("tomorrow {}", &[&time])
    } else {
        next.strftime("%F %R").to_string()
    };
    trf("Idle · next {} · {}", &[&when, name])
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
            let hook = automation.on == Some(Trigger::Webhook);
            let name = automation.name.clone();
            let terminal = last.and_then(|run| match run.outcome {
                Outcome::Started(terminal) => Some(terminal),
                _ => None,
            });
            let mut row = row(automation, failed, now, &zone);
            row.terminal = terminal;
            if hook {
                row.calls = store.calls(&name).unwrap_or_default();
            }
            row
        })
        .collect();
    rows.sort_by_key(|row| {
        (
            row.automation.paused,
            !row.failed,
            row.next.unwrap_or(i64::MAX),
        )
    });
    Ok(rows)
}

/// A row that every bot has, which stands among its automations by `rank`.
pub(super) struct BuiltIn {
    /// Failed 0, running 1, with a next run 2 and that run, with none 3, paused 4.
    pub(super) rank: (u8, i64),
    pub(super) element: AnyElement,
}

fn rank_of(row: &Row) -> (u8, i64) {
    let rank = match (row.automation.paused, row.failed, row.next) {
        (true, ..) => 4,
        (false, true, _) => 0,
        (false, false, Some(_)) => 2,
        (false, false, None) => 3,
    };
    (rank, row.next.unwrap_or(i64::MAX))
}

/// What the row of a routine of the bot shows.
pub(super) struct BuiltInRow {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    pub(super) mark: AnyElement,
    pub(super) on: bool,
    /// When it comes next, at the end of the row.
    pub(super) next: Option<String>,
    /// What shows over the row under the pointer.
    pub(super) actions: Div,
    /// What it is in, over the facts of its card.
    pub(super) said: Option<String>,
    pub(super) facts: Vec<String>,
}

/// What shows over the end of the row `group` while the pointer is on it.
pub(super) fn row_actions(
    group: &'static str,
    action: impl IntoElement,
    menu: impl IntoElement,
    cx: &App,
) -> Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .flex()
        .items_center()
        .gap_1()
        .pl_1()
        .pr_1p5()
        .rounded_r_sm()
        .bg(cx.theme().sidebar_accent)
        .invisible()
        .group_hover(group, Styled::visible)
        .child(action)
        .child(menu)
}

/// A one-line row with a hover card, which a press opens.
pub(super) fn built_in_row(
    shown: BuiltInRow,
    open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let (muted, over) = (cx.theme().muted_foreground, cx.theme().sidebar_accent);
    let id = shown.id;
    let (said, facts) = (shown.said, shown.facts);
    let row = div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .group(id)
        .relative()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .hover(move |row| row.bg(over))
        .child(
            div()
                .flex_none()
                .w_4()
                .flex()
                .justify_center()
                .child(shown.mark),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(!shown.on, |name| name.text_color(muted))
                .child(shown.name),
        )
        .children(
            shown
                .next
                .map(|next| div().flex_none().text_xs().text_color(muted).child(next)),
        )
        .child(shown.actions)
        .on_click(open);
    let card = HoverCard::new(SharedString::from(format!("{id}-card")))
        .trigger_style(StyleRefinement::default().w_full().flex_none())
        .trigger(row)
        .content(move |_, _, cx| {
            let muted = cx.theme().muted_foreground;
            div()
                .flex()
                .flex_col()
                .gap_1()
                .w(px(280.))
                .children(said.clone().map(|line| div().child(line)))
                .children(
                    facts
                        .iter()
                        .map(|fact| div().text_color(muted).child(fact.clone())),
                )
        });
    card.into_any_element()
}

/// What an event has to have, and whether only the first one counts.
struct OnlyWhen<'a> {
    contains: &'a str,
    label: &'a str,
    subject: &'a str,
    within: &'a str,
    projects: &'a str,
    to: &'a str,
    minutes: &'a str,
}

impl<'a> OnlyWhen<'a> {
    /// The options of `--on` that say it.
    fn options(&self, start: Option<Trigger>, once: bool, options: &mut Vec<&'a str>) {
        let filtered = start.is_some_and(|on| on != Trigger::Webhook);
        let threads = start.is_some_and(|on| !on.is_google());
        if once && start.is_some() {
            options.push("--once");
        }
        if filtered && !self.contains.is_empty() {
            options.extend(["--contains", self.contains]);
        }
        if start == Some(Trigger::MailReceived) && !self.to.is_empty() {
            options.extend(["--to", self.to]);
        }
        if start == Some(Trigger::MeetingSoon) && !self.minutes.is_empty() {
            options.extend(["--minutes", self.minutes]);
        }
        let labelled = matches!(start, Some(Trigger::Labeled | Trigger::MailReceived));
        if labelled && !self.label.is_empty() {
            options.extend(["--label", self.label]);
        }
        if filtered && threads && !self.subject.is_empty() {
            options.extend(["--subject", self.subject]);
        }
        if filtered && start != Some(Trigger::MailReceived) && !self.within.is_empty() {
            options.extend(["--in", self.within]);
        }
        if start.is_some_and(Trigger::is_linear) && !self.projects.is_empty() {
            options.extend(["--project", self.projects]);
        }
    }
}

/// What stands in the empty sender field: of GitHub, who is then listened to; nothing for mail, where no one who can
/// write is meant.
fn senders_hint(start: Option<Trigger>) -> &'static str {
    if start == Some(Trigger::MailReceived) {
        ""
    } else {
        tr("Anyone who can write")
    }
}

/// `--from` and `--except-from`: addresses for mail, logins for what is of GitHub.
fn senders<'a>(
    start: Option<Trigger>,
    from: &'a str,
    except_from: &'a str,
    options: &mut Vec<&'a str>,
) -> Result<(), String> {
    if start == Some(Trigger::MailReceived) && !from.is_empty() {
        options.extend(["--from", from]);
    }
    if start.is_some_and(Trigger::is_github) {
        let wrong = |_| tr("That is not a GitHub username.").to_owned();
        logins(from).map_err(wrong)?;
        logins(except_from).map_err(wrong)?;
        options.extend(["--from", from, "--except-from", except_from]);
    }
    Ok(())
}

/// The options that say where the results go.
fn results_options(
    results_to: ResultsTo,
    runs_in: RunsIn,
    start: Option<Trigger>,
) -> &'static [&'static str] {
    match results_to {
        ResultsTo::Thread if runs_in == RunsIn::New && start.is_some_and(Trigger::has_thread) => {
            &["--results-to", "thread"]
        }
        ResultsTo::None => &["--results-to", "none"],
        ResultsTo::React => &["--let-react"],
        _ => &[],
    }
}

/// `--results-to` for a place outside this computer.
fn sent_to(results_to: ResultsTo, named: Option<&str>) -> Option<String> {
    let named = named.unwrap_or_default();
    match results_to {
        ResultsTo::Owner => Some("owner".to_owned()),
        ResultsTo::Channel => Some(format!("channel:{named}")),
        ResultsTo::Linear => Some(format!("linear:{named}")),
        _ => None,
    }
}

/// What the form says.
struct Written {
    editing: Option<String>,
    name: String,
    prompt: String,
    start: Option<Trigger>,
    anyone: bool,
    from: String,
    except_from: String,
    contains: String,
    label: String,
    subject: String,
    within: String,
    projects: String,
    to: String,
    minutes: String,
    once: bool,
    schedule: Option<String>,
    runs_in: RunsIn,
    results_to: ResultsTo,
    send_to: Option<String>,
}

impl Written {
    /// Keep it as an automation of the bot; for a webhook, the command that calls it.
    fn keep(self, store: Option<&Store>, bot: &Bot) -> Result<Option<String>, String> {
        let Self {
            editing,
            name,
            prompt,
            start,
            anyone,
            from,
            except_from,
            contains,
            label,
            subject,
            within,
            projects,
            to,
            minutes,
            once,
            schedule,
            runs_in,
            results_to,
            send_to,
        } = self;
        if name.is_empty() {
            return Err(tr("Give it a name.").to_owned());
        }
        // It is an argument of the agent: with a `-` in front it would be taken for an option.
        if prompt.is_empty() || prompt.starts_with('-') {
            return Err(tr("Write a prompt that does not start with a dash.").to_owned());
        }
        let from_github = start.is_some_and(Trigger::is_github);
        if from_github && bot.settings.project.is_none() {
            return Err(tr(
                "Choose a project in the bot’s settings: events are those of its repository.",
            )
            .to_owned());
        }
        if start == Some(Trigger::Webhook)
            && !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(tr("The name of a webhook is letters, digits, - and _.").to_owned());
        }
        let store = store.ok_or_else(|| tr("The automations cannot be kept here.").to_owned())?;
        let all = store.automations()?;
        if Some(&name) != editing.as_ref() && all.iter().any(|a| a.name == name) {
            return Err(tr("Another automation already has that name.").to_owned());
        }
        // What runs is the bot, whatever is named here.
        let agent = bot.settings.agent.split(':').next();
        let agent = if agent == Some("codex") {
            "codex"
        } else {
            "claude"
        };
        let mut options = vec!["--agent", agent, "--prompt", &prompt];
        let schedule = if let Some(on) = start {
            on.name().to_owned()
        } else {
            let schedule = schedule.ok_or_else(|| tr("Give a time as HH:MM.").to_owned())?;
            Schedule::parse(&schedule)?;
            schedule
        };
        let option = if start.is_some() {
            "--on"
        } else {
            "--schedule"
        };
        options.extend([option, &schedule]);
        let only = OnlyWhen {
            contains: &contains,
            label: &label,
            subject: &subject,
            within: &within,
            projects: &projects,
            to: &to,
            minutes: &minutes,
        };
        only.options(start, once, &mut options);
        let once = once && start.is_some();
        // A wait reports in the Home Chat.
        let runs_in = if once { RunsIn::Chat } else { runs_in };
        if runs_in == RunsIn::Chat {
            options.extend(["--runs-in", "chat"]);
        }
        options.extend(results_options(results_to, runs_in, start));
        let sent = sent_to(results_to, send_to.as_deref()).filter(|_| runs_in == RunsIn::New);
        if let Some(sent) = &sent {
            options.extend(["--results-to", sent]);
        }
        if anyone && from_github {
            options.push("--anyone");
        }
        senders(start, &from, &except_from, &mut options)?;
        match &editing {
            Some(old) => change(store, &bot.home, old, &name, &options)?,
            None => add(store, &bot.home, &name, &options)?,
        }
        calling(store, &name)
    }
}

/// The command that calls the webhook of the automation `name`; none when it has none.
fn calling(store: &Store, name: &str) -> Result<Option<String>, String> {
    let token = store.automations()?.into_iter().find(|a| a.name == name);
    Ok(token.and_then(|a| a.token).map(|token| {
        let port = webhook::port();
        format!(
            "curl -X POST -H 'Authorization: Bearer {token}' http://127.0.0.1:{port}/hooks/{name}"
        )
    }))
}

impl Workbench {
    /// Open the form for a new automation, or with `was` to change that one.
    fn write_automation(
        &mut self,
        was: Option<Automation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let schedule = was.as_ref().map_or("0 9 * * 1-5", |a| a.schedule.as_str());
        let (cadence, day, at, past) = said_by(schedule);
        let mut field = |value: String, placeholder: &'static str| {
            let input = Self::enter_input(Self::create_automation, window, cx);
            input.update(cx, |input, cx| {
                input.set_value(value, window, cx);
                input.set_placeholder(placeholder, window, cx);
            });
            input
        };
        let name = was.as_ref().map_or_default(|a| a.name.clone());
        let custom = if cadence == Cadence::Custom {
            schedule.to_owned()
        } else {
            String::new()
        };
        let name = field(name, tr("Name"));
        let (time, minute) = (field(at, "HH:MM"), field(past, "0–59"));
        let custom = field(custom, "0 9 * * 1-5");
        let listed = |list: Option<&Vec<String>>| list.map_or_default(|list| list.join(", "));
        let on = was.as_ref().and_then(|a| a.on);
        let from = field(listed(was.as_ref().map(|a| &a.from)), senders_hint(on));
        let except_from = field(listed(was.as_ref().map(|a| &a.except_from)), tr("Nobody"));
        let of = |read: fn(&Automation) -> Option<&String>| {
            was.as_ref().and_then(read).cloned().unwrap_or_default()
        };
        let contains = field(of(|a| a.contains.as_ref()), "");
        let label = field(of(|a| a.label.as_ref()), "");
        let subject = field(of(|a| a.subject.as_ref()), "owner/repo#1");
        let within = field(
            listed(was.as_ref().map(|a| &a.places.within)),
            "owner/repo, ENG",
        );
        let projects = field(listed(was.as_ref().map(|a| &a.places.projects)), "");
        let to = field(listed(was.as_ref().map(|a| &a.places.to)), "");
        let before = was.as_ref().and_then(|a| a.places.minutes);
        let minutes = field(before.map_or_default(|m| m.to_string()), "10");
        let linear = was.as_ref().filter(|a| a.results_to == ResultsTo::Linear);
        let issue = field(
            linear.and_then(|a| a.send_to.clone()).unwrap_or_default(),
            "ENG-123",
        );
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder(tr("Set up an automation that "))
        });
        if let Some(was) = &was {
            let said = was.prompt.clone();
            prompt.update(cx, |input, cx| input.set_value(said, window, cx));
        }
        name.update(cx, |input, cx| input.focus(window, cx));
        let form = Form {
            runs_in: was.as_ref().map_or_default(|a| a.runs_in),
            results_to: was.as_ref().map_or_default(|a| a.results_to),
            channel: was
                .as_ref()
                .filter(|a| a.results_to == ResultsTo::Channel)
                .and_then(|a| a.send_to.clone()),
            issue,
            from,
            except_from,
            contains,
            label,
            subject,
            within,
            projects,
            to,
            minutes,
            once: false,
            more: was
                .as_ref()
                .is_some_and(|a| STARTS.iter().skip(FIRST).any(|&start| start == a.on)),
            start: was.as_ref().and_then(|a| a.on),
            anyone: was.as_ref().is_some_and(|a| a.anyone),
            editing: was.map(|a| a.name),
            name,
            prompt,
            cadence,
            day,
            time,
            minute,
            cron: custom,
        };
        if let Some(page) = self.page_mut() {
            page.form = Some(form);
            page.webhook = None;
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
        let schedule = cron(
            form.cadence,
            form.day,
            &value(&form.time),
            &value(&form.minute),
            &value(&form.cron),
        );
        let written = Written {
            editing: form.editing.clone(),
            name: value(&form.name),
            prompt: form.prompt.read(cx).value().trim().to_owned(),
            start: form.start,
            anyone: form.anyone,
            from: value(&form.from),
            except_from: value(&form.except_from),
            contains: value(&form.contains),
            label: value(&form.label),
            subject: value(&form.subject),
            within: value(&form.within),
            projects: value(&form.projects),
            to: value(&form.to),
            minutes: value(&form.minutes),
            once: form.once,
            schedule,
            runs_in: form.runs_in,
            results_to: form.results_to,
            send_to: if form.results_to == ResultsTo::Linear {
                Some(value(&form.issue))
            } else {
                form.channel.clone()
            },
        };
        let (bot, store) = (bot.clone(), self.bots.automations.as_ref());
        let had_hook = written.editing.as_ref().is_some_and(|old| {
            page.automations.iter().flatten().any(|row| {
                row.automation.name == *old && row.automation.on == Some(Trigger::Webhook)
            })
        });
        match written.keep(store, &bot) {
            Ok(command) => {
                self.close_automation_form(window, cx);
                if let Some(page) = self.page_mut() {
                    page.webhook = command.filter(|_| !had_hook);
                }
            }
            Err(problem) => {
                if let Some(page) = self.page_mut() {
                    page.problem = Some(problem);
                }
            }
        }
        self.read_bot_page(cx);
        cx.notify();
    }

    pub(super) fn pause_automation(&mut self, name: &str, paused: bool, cx: &mut Context<Self>) {
        let now = Timestamp::now().as_second();
        let kept = self.bots.automations.as_ref();
        let kept = kept.map(|store| store.pause(name, paused, now));
        self.read_bot_page(cx);
        if let (Some(Err(error)), Some(page)) = (kept, self.page_mut()) {
            page.problem = Some(error);
        }
        cx.notify();
    }

    fn ask_automation_deletion(
        &mut self,
        name: String,
        lines: [String; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.prefs.confirmations.automations {
            self.delete_automation(&name, cx);
            return;
        }
        let title = trf("Delete {}?", &[&name]);
        let lines = lines.into_iter().map(Line::Item).collect();
        let delete = Choice::new("delete-automation", "Delete", true, move |this, _, cx| {
            this.delete_automation(&name, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx)
            .skippable("confirmations.automations");
        self.ask_confirmation(confirmation, window, cx);
    }

    /// A wait that is cancelled never wakes the bot: it is always asked first.
    fn ask_wait_cancel(
        &mut self,
        name: String,
        lines: [String; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = trf("Cancel waiting for {}?", &[&name]);
        let lines = lines.into_iter().map(Line::Item).collect();
        let cancel = Choice::new("cancel-wait", "Cancel waiting", true, move |this, _, cx| {
            this.delete_automation(&name, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![cancel], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn delete_automation(&mut self, name: &str, cx: &mut Context<Self>) {
        let removed = self.bots.automations.as_ref().map(|store| {
            store.change(|all| {
                all.retain(|a| a.name != name);
                Ok(())
            })
        });
        self.read_bot_page(cx);
        if let (Some(Err(error)), Some(page)) = (removed, self.page_mut()) {
            page.problem = Some(error);
        }
    }

    /// The section of the home of a bot that lists its automations, among them "Tidy memory" and "Look around",
    /// failed first, then what runs, then by what comes next, and the paused ones last.
    pub(super) fn bot_automations_section(
        bot: &Bot,
        page: &BotPage,
        mut built_in: Vec<BuiltIn>,
        cx: &Context<Self>,
    ) -> Div {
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
                        this.write_automation(None, window, cx);
                    })),
            );
        let section = div().flex().flex_col().gap_1().child(heading);
        built_in.sort_by_key(|row| row.rank);
        let rows = match &page.automations {
            Ok(rows) => rows,
            Err(error) => {
                return section
                    .children(built_in.into_iter().map(|row| row.element))
                    .child(div().text_xs().text_color(muted).child(error.clone()));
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
        let mut built_in = built_in.into_iter().peekable();
        let mut ordered = Vec::new();
        for (at, row) in listed {
            let rank = rank_of(row);
            while let Some(own) = built_in.next_if(|own| own.rank <= rank) {
                ordered.push(own.element);
            }
            ordered.push(Self::automation_row(at, row, cx).into_any_element());
        }
        ordered.extend(built_in.map(|own| own.element));
        section.children(empty).children(ordered).children(more)
    }

    fn automation_row(at: usize, row: &Row, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let action = |id: &'static str, icon: IconName, said: &'static str| {
            small((id, at), icon)
                .debug_selector(move || format!("{id}-{at}"))
                .text_color(muted)
                .tooltip(move |window, cx| Tooltip::new(tr(said)).build(window, cx))
        };
        let automation = &row.automation;
        let waits = automation.once.is_some();
        let run = automation.name.clone();
        let started = automation
            .on
            .map_or_else(|| automation.schedule.clone(), |on| on.name().to_owned());
        let lines = [started, automation.prompt.clone()];
        let (name, paused) = (automation.name.clone(), automation.paused);
        let gone = automation.name.clone();
        let was = automation.clone();
        let said = div()
            .id(("automation", at))
            .debug_selector(move || format!("automation-{at}"))
            .flex_1()
            .min_w_0()
            .cursor_pointer()
            .child(div().truncate().child(automation.name.clone()))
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
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                // A wait is not changed: it is cancelled, and the bot makes another.
                if !waits {
                    this.write_automation(Some(was.clone()), window, cx);
                }
            }));
        let (icon, word) = if paused {
            (IconName::CirclePlay, "Resume")
        } else {
            (IconName::Pause, "Pause")
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .child(said)
            .child(
                action("run-automation", IconName::Play, "Run now").on_click(cx.listener(
                    move |_, _, window, cx| Self::automation("run", run.clone(), window, cx),
                )),
            )
            .child(action("pause-automation", icon, word).on_click(
                cx.listener(move |this, _, _, cx| this.pause_automation(&name, !paused, cx)),
            ))
            .child(
                action(
                    "delete-automation",
                    IconName::Trash,
                    if waits { "Cancel waiting" } else { "Delete" },
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if waits {
                        this.ask_wait_cancel(gone.clone(), lines.clone(), window, cx);
                    } else {
                        this.ask_automation_deletion(gone.clone(), lines.clone(), window, cx);
                    }
                })),
            )
    }

    /// The command that calls a new webhook, which is shown only now.
    pub(super) fn webhook_note(command: &str, cx: &Context<Self>) -> Div {
        let copied = command.to_owned();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .debug_selector(|| "webhook-command".to_owned())
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr(
                        "This calls it from this computer. It is shown only now.",
                    )),
            )
            .child(div().text_xs().child(command.to_owned()))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_1()
                    .child(
                        button("copy-webhook", tr("Copy"), false, cx).on_click(cx.listener(
                            move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            },
                        )),
                    )
                    .child(
                        button("close-webhook", tr("Done"), false, cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(page) = this.page_mut() {
                                    page.webhook = None;
                                    cx.notify();
                                }
                            },
                        )),
                    ),
            )
    }

    /// A choice of the form.
    fn chip(
        id: (&'static str, usize),
        label: &'static str,
        chosen: bool,
        cx: &App,
    ) -> Stateful<Div> {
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
    }

    /// Change the form that is open.
    fn set_form(&mut self, set: impl FnOnce(&mut Form), cx: &mut Context<Self>) {
        if let Some(form) = self.page_mut().and_then(|page| page.form.as_mut()) {
            set(form);
        }
        cx.notify();
    }

    /// The sender field says what leaving it empty allows, which differs for mail.
    fn hint_senders(
        &mut self,
        start: Option<Trigger>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.page_mut().and_then(|page| page.form.as_mut()) {
            let hint = senders_hint(start);
            form.from.update(cx, |input, cx| {
                input.set_placeholder(hint, window, cx);
            });
        }
    }

    /// When a scheduled one runs.
    fn schedule_fields(form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let cadences = Cadence::ALL.into_iter().enumerate().map(|(at, cadence)| {
            let chosen = cadence == form.cadence;
            Self::chip(("cadence", at), cadence.label(), chosen, cx).on_click(
                cx.listener(move |this, _, _, cx| this.set_form(|form| form.cadence = cadence, cx)),
            )
        });
        let days = (form.cadence == Cadence::Weekly).then(|| {
            let days = WEEKDAYS.into_iter().enumerate().map(|(day, name)| {
                Self::chip(("day", day), name, day == form.day, cx).on_click(
                    cx.listener(move |this, _, _, cx| this.set_form(|form| form.day = day, cx)),
                )
            });
            div().flex().flex_wrap().gap_1().children(days)
        });
        let (label, input) = match form.cadence {
            Cadence::Hourly => (tr("Minute"), &form.minute),
            Cadence::Custom => (tr("Custom cron"), &form.cron),
            _ => (tr("Time"), &form.time),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().flex_wrap().gap_1().children(cadences))
            .children(days)
            .child(div().text_xs().text_color(muted).child(label))
            .child(Input::new(input).small())
    }

    /// Who may start one that waits for an event.
    fn event_fields(form: &Form, trigger: Trigger, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| div().text_xs().text_color(muted).child(tr(text));
        let once = div()
            .id("run-once")
            .debug_selector(|| "run-once".to_owned())
            .flex()
            .justify_between()
            .items_center()
            .cursor_pointer()
            .child(tr("Run once"))
            .child(switch(form.once, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_form(|form| form.once = !form.once, cx);
            }));
        // What runs once is not changed later, so only a new one is offered it.
        let once = form.editing.is_none().then_some(once);
        if trigger == Trigger::Webhook {
            return div().flex().flex_col().gap_1().children(once).child(note(
                "Something on this computer calls it; what is sent along is not read.",
            ));
        }
        if trigger.is_google() {
            return Self::google_fields(trigger, once, form);
        }
        let only = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(note("Only when"))
            .child(note("The text contains"))
            .child(Input::new(&form.contains).small())
            .children((trigger == Trigger::Labeled).then(|| note("Label")))
            .children((trigger == Trigger::Labeled).then(|| Input::new(&form.label).small()))
            .child(note(if trigger.is_linear() {
                "It is about this issue"
            } else {
                "It is about this issue or pull request"
            }))
            .child(Input::new(&form.subject).small())
            .child(note(if trigger.is_linear() {
                "In these teams (keys)"
            } else {
                "In these repositories, not only the project’s"
            }))
            .child(Input::new(&form.within).small())
            .children(trigger.is_linear().then(|| note("In these projects")))
            .children(
                trigger
                    .is_linear()
                    .then(|| Input::new(&form.projects).small()),
            );
        let events = div().flex().flex_col().gap_1().children(once);
        if trigger.is_linear() {
            return events
                .child(note(
                    "Events of the Linear of ORCXIDE_LINEAR_API_KEY. Your own changes start nothing.",
                ))
                .child(only);
        }
        events
            .child(note(
                "Events of the repository of the bot’s project, asked with gh.",
            ))
            .child(only)
            .child(
                div()
                    .id("anyone")
                    .debug_selector(|| "anyone".to_owned())
                    .flex()
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .child(tr("Also from people who cannot write to it"))
                    .child(switch(form.anyone, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_form(|form| form.anyone = !form.anyone, cx);
                    })),
            )
            .child(note("Only from (GitHub usernames)"))
            .child(Input::new(&form.from).small())
            .child(note("Never from (GitHub usernames)"))
            .child(Input::new(&form.except_from).small())
    }

    /// The places outside this computer that results can go to.
    fn result_places(channels: &[String], form: &Form, cx: &Context<Self>) -> Vec<AnyElement> {
        let linear = (ResultsTo::Linear, None, tr("A Linear issue").to_owned());
        let places = channels.iter().map(|name| {
            if name == crate::result_places::OWNER {
                (ResultsTo::Owner, None, tr("Me").to_owned())
            } else {
                (ResultsTo::Channel, Some(name.clone()), name.clone())
            }
        });
        let chips = places
            .chain([linear])
            .enumerate()
            .map(|(at, (to, named, said))| {
                let chosen =
                    form.results_to == to && (to != ResultsTo::Channel || form.channel == named);
                button(("results-to-place", at), said, chosen, cx)
                    .debug_selector(move || format!("results-to-place-{at}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let named = named.clone();
                        this.set_form(
                            |form| {
                                form.results_to = to;
                                form.channel = named;
                            },
                            cx,
                        );
                    }))
                    .into_any_element()
            });
        chips.collect()
    }

    /// What a rule of Gmail or Calendar can be narrowed by.
    fn google_fields(trigger: Trigger, once: Option<impl IntoElement>, form: &Form) -> Div {
        let note = |text: &'static str| div().text_xs().child(tr(text));
        let fields: &[(&'static str, &Entity<InputState>)] = if trigger == Trigger::MailReceived {
            &[
                ("From (addresses or domains)", &form.from),
                ("To", &form.to),
                ("The subject contains", &form.contains),
                ("Label", &form.label),
            ]
        } else {
            &[
                ("Minutes before", &form.minutes),
                ("Calendar", &form.within),
                ("The title contains", &form.contains),
            ]
        };
        let fields = fields.iter().flat_map(|(label, input)| {
            [
                note(label).into_any_element(),
                Input::new(input).small().into_any_element(),
            ]
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(once)
            .child(note(
                "The Google account that this bot uses; `orcxide google bot` turns it on.",
            ))
            .children(fields)
    }

    /// Where its runs happen and where their results go.
    fn target_fields(bot: &Bot, channels: &[String], form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let titled = |title: &'static str| div().text_xs().text_color(muted).child(title);
        let chat = trf("{}'s Chat", &[&bot.name]);
        let choice = |id: &'static str, said: String, chosen: bool| {
            button(id, said, chosen, cx).debug_selector(move || id.to_owned())
        };
        let runs = [
            (
                RunsIn::New,
                "runs-in-new",
                tr("A new conversation each time").to_owned(),
            ),
            (RunsIn::Chat, "runs-in-chat", chat.clone()),
        ]
        .map(|(runs_in, id, said)| {
            choice(id, said, form.runs_in == runs_in).on_click(
                cx.listener(move |this, _, _, cx| this.set_form(|form| form.runs_in = runs_in, cx)),
            )
        });
        let results = [
            (ResultsTo::Chat, "results-to-chat", chat),
            (ResultsTo::None, "results-to-none", tr("Nowhere").to_owned()),
        ]
        .map(|(to, id, said)| {
            // The bot's Chat is where they go with and without a reaction.
            let chat = |to| matches!(to, ResultsTo::Chat | ResultsTo::React);
            let chosen = form.results_to == to || chat(form.results_to) && chat(to);
            choice(id, said, chosen).on_click(cx.listener(move |this, _, _, cx| {
                // Choosing what is chosen keeps whether the bot reacts.
                if !chosen {
                    this.set_form(|form| form.results_to = to, cx);
                }
            }))
        });
        let thread = (form.runs_in == RunsIn::New && form.start.is_some_and(Trigger::has_thread))
            .then(|| {
                let chosen = form.results_to == ResultsTo::Thread;
                let said = tr("The event's thread").to_owned();
                choice("results-to-thread", said, chosen).on_click(cx.listener(|this, _, _, cx| {
                    this.set_form(|form| form.results_to = ResultsTo::Thread, cx);
                }))
            });
        let elsewhere =
            (form.runs_in == RunsIn::New).then(|| Self::result_places(channels, form, cx));
        let issue = (form.results_to == ResultsTo::Linear && form.runs_in == RunsIn::New)
            .then(|| Input::new(&form.issue).small());
        // A run in the Chat itself has left its result there for the bot.
        let react = (matches!(form.results_to, ResultsTo::Chat | ResultsTo::React)
            && form.runs_in == RunsIn::New)
            .then(|| {
                div()
                    .id("let-react")
                    .debug_selector(|| "let-react".to_owned())
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(trf("Let {} react", &[&bot.name]))
                            .child(switch(form.results_to == ResultsTo::React, cx)),
                    )
                    .child(div().text_xs().text_color(muted).child(trf(
                        "Each result starts a turn so {} can act on it.",
                        &[&bot.name],
                    )))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_form(
                            |form| {
                                form.results_to = if form.results_to == ResultsTo::React {
                                    ResultsTo::Chat
                                } else {
                                    ResultsTo::React
                                };
                            },
                            cx,
                        );
                    }))
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(titled(tr("Runs in")))
            .child(div().flex().flex_wrap().gap_1().children(runs))
            .child(titled(tr("Send results to")))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(results)
                    .children(thread)
                    .children(elsewhere.into_iter().flatten()),
            )
            .children(issue)
            .children(react)
    }

    /// The form of a new automation, in place of the home of the bot's page.
    pub(super) fn automation_form(
        bot: &Bot,
        page: &BotPage,
        form: &Form,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let shown = if form.more { STARTS.len() } else { FIRST };
        let more = (!form.more).then(|| {
            Self::chip(("start", STARTS.len()), "More events", false, cx)
                .debug_selector(|| "start-more".to_owned())
                .on_click(cx.listener(|this, _, _, cx| this.set_form(|form| form.more = true, cx)))
        });
        let starts = STARTS
            .into_iter()
            .take(shown)
            .enumerate()
            .map(|(at, start)| {
                let name = start.map_or("Schedule", Trigger::words);
                Self::chip(("start", at), name, start == form.start, cx).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.set_form(|form| form.start = start, cx);
                        this.hint_senders(start, window, cx);
                    },
                ))
            });
        let titled = |title: &'static str| div().text_xs().text_color(muted).child(title);
        let confirm = if form.editing.is_some() {
            "Save"
        } else {
            "Create"
        };
        div()
            .id("automation-form")
            .overflow_y_scroll()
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
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(
                        if form.editing.is_some() {
                            tr("Edit automation")
                        } else {
                            tr("New automation")
                        },
                    )),
            )
            .child(titled(tr("Name")))
            .child(Input::new(&form.name).small())
            .child(titled(tr("Prompt")))
            .child(Textarea::new(&form.prompt))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(starts)
                    .children(more),
            )
            .child(form.start.map_or_else(
                || Self::schedule_fields(form, cx),
                |trigger| Self::event_fields(form, trigger, cx),
            ))
            .children(
                (!(form.once && form.start.is_some()))
                    .then(|| Self::target_fields(bot, &page.channels, form, cx)),
            )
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
                        button("create-automation", tr(confirm), true, cx)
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
    #[test]
    fn a_quiet_bot_says_what_runs_or_what_is_next() {
        let zone = jiff::tz::TimeZone::UTC;
        let made = |name: &str, next, terminal| super::Row {
            automation: serde_json::from_value(serde_json::json!({
                "name": name, "schedule": "", "agent": "claude", "directory": "/h", "prompt": "p",
                "precheck": null, "grace_minutes": 0, "reuse": false, "since": 0,
            }))
            .expect("an automation"),
            when: String::new(),
            failed: false,
            next,
            terminal,
            calls: Vec::new(),
        };
        let rows = [
            made("Triage", Some(72_000), Some(4)),
            made("Look", Some(3600), None),
        ];
        assert_eq!(super::quiet_line(&rows, &[4], 0, &zone), "Running Triage");
        assert_eq!(
            super::quiet_line(&rows, &[], 0, &zone),
            "Idle · next 01:00 · Look"
        );
        assert_eq!(super::quiet_line(&[], &[], 0, &zone), "Idle");
    }

    use super::{Cadence, Trigger, cron, said_by, unheard};

    #[test]
    fn a_bot_without_google_does_not_run_on_mail_or_meetings() {
        assert!(unheard(Some(Trigger::MailReceived), false, false));
        assert!(unheard(Some(Trigger::MeetingSoon), false, false));
        assert!(!unheard(Some(Trigger::MailReceived), false, true));
        assert!(!unheard(Some(Trigger::MailReceived), true, false));
        assert!(!unheard(Some(Trigger::Issue), false, false));
        assert!(!unheard(None, false, false));
    }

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

    #[test]
    fn a_kept_schedule_is_read_back_into_the_form() {
        for (cadence, day) in [
            (Cadence::Hourly, 1),
            (Cadence::Daily, 1),
            (Cadence::Weekdays, 1),
            (Cadence::Weekly, 3),
        ] {
            let written = cron(cadence, day, "09:05", "30", "").expect("fields");
            let (read, on, time, minute) = said_by(&written);
            assert_eq!(cron(read, on, &time, &minute, ""), Some(written));
            assert_eq!(read, cadence);
        }
        assert_eq!(said_by("*/5 * * * *").0, Cadence::Custom);
        assert_eq!(said_by("0 9 1 * *").0, Cadence::Custom);
    }
}
