//! The Integrations section of Settings: a card for each service that says whether it is connected, the forms that
//! connect Linear and Jira, and the API budgets.
//!
//! The cards and their words follow Orca (<https://github.com/stablyai/orca>, commit 482c3f7633df):
//! src/renderer/src/components/settings/integrations/ and src/renderer/src/components/integrations/.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use crate::config::TasksConfig;
use crate::github::trackers::Tracker;
use crate::i18n::{tr, trf};
use crate::integrations::{self, Bucket, Client, Jira, SignIn};

type Budget = Result<Vec<Bucket>, String>;

/// The forges that are asked over HTTP, and the variables that connect each, any one set of them.
const FORGES: [(&str, &[&[&str]]); 3] = [
    (
        "Bitbucket",
        &[
            &["ORCXIDE_BITBUCKET_ACCESS_TOKEN"],
            &["ORCXIDE_BITBUCKET_EMAIL", "ORCXIDE_BITBUCKET_API_TOKEN"],
        ],
    ),
    (
        "Azure DevOps",
        &[
            &["ORCXIDE_AZURE_DEVOPS_TOKEN"],
            &["ORCXIDE_AZURE_DEVOPS_ACCESS_TOKEN"],
        ],
    ),
    ("Gitea", &[&["ORCXIDE_GITEA_URL", "ORCXIDE_GITEA_TOKEN"]]),
];

#[derive(Default)]
pub(super) struct Integrations {
    /// The file of the sign-ins of the trackers that were typed into the window.
    file: Option<PathBuf>,
    /// The sources that the Tasks view lists.
    pub(super) sources: TasksConfig,
    github: Option<Client>,
    gitlab: Option<Client>,
    github_budget: Option<Budget>,
    gitlab_budget: Option<Budget>,
    /// The fields that connect a tracker, while they are filled in.
    pub(super) form: Option<Form>,
    said: Option<SharedString>,
    /// The sign-ins with their tokens, as last read; the keyring is never asked while the window is drawn.
    kept: integrations::Kept,
    /// Why tokens that are still in the file could not be moved to the keyring.
    unmoved: Vec<(Tracker, String)>,
    reading: bool,
    /// Tells the last reading from those before.
    read: u64,
}

pub(super) struct Form {
    pub(super) tracker: Tracker,
    /// The site, the email and the token of Jira; the key alone of Linear.
    pub(super) fields: Vec<(&'static str, Entity<InputState>)>,
    checking: bool,
    problem: Option<SharedString>,
}

const fn name_of(tracker: Tracker) -> &'static str {
    match tracker {
        Tracker::Linear => "Linear",
        Tracker::Jira => "Jira",
    }
}

/// How long until the budget is whole again.
fn until_reset(reset: u64, now: u64) -> String {
    let minutes = reset.saturating_sub(now).div_ceil(60);
    trf("resets in {} min", &[&minutes.to_string()])
}

fn budget_line(bucket: &Bucket, now: u64) -> String {
    let mut said = format!("{}: {} / {}", bucket.name, bucket.remaining, bucket.limit);
    if let Some(reset) = bucket.reset {
        said = format!("{said} · {}", until_reset(reset, now));
    }
    said
}

/// One service: its name, what it is for, how it stands, and what is done about it.
fn card(name: &'static str, what: &'static str, state: &str, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let id = name.to_owned();
    div()
        .debug_selector(move || format!("integration-{id}"))
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .rounded_xl()
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().font_weight(FontWeight::MEDIUM).child(name))
                .child(div().text_color(muted).child(state.to_owned())),
        )
        .child(div().text_color(muted).child(tr(what)))
}

impl Workbench {
    /// Whether a source of tasks is connected and listed, as far as it is known; none while it is still asked.
    pub(super) fn task_source_connected(&self) -> Option<bool> {
        let state = &self.settings.integrations;
        let env = self.tracker_variables();
        let tracker =
            env("ORCXIDE_LINEAR_API_KEY").is_some() || env("ORCXIDE_JIRA_API_TOKEN").is_some();
        if tracker {
            return Some(true);
        }
        let (github, gitlab) = (state.github?, state.gitlab?);
        Some(
            !state.reading
                && (github == Client::Connected && state.sources.github
                    || gitlab == Client::Connected && state.sources.gitlab),
        )
    }

    /// Where the sign-ins that the window keeps are.
    pub fn set_integrations_file(
        &mut self,
        file: Option<PathBuf>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.settings.integrations.file = file;
        self.read_tokens(window, cx);
    }

    /// Move the tokens that are still in the file to the keyring, and read them, off the window.
    pub(super) fn read_tokens(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(file) = self.settings.integrations.file.clone() else {
            return;
        };
        let tools = self.prefs.keyring.0.clone();
        let state = &mut self.settings.integrations;
        state.reading = true;
        state.read += 1;
        let ticket = state.read;
        let reading = cx.background_spawn(async move {
            let unmoved = integrations::move_to_keyring(&file, &tools);
            let trackers = [Tracker::Linear, Tracker::Jira];
            (unmoved, integrations::open(&file, &tools, &trackers))
        });
        cx.spawn_in(window, async move |this, cx| {
            let (unmoved, kept) = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.settings.integrations;
                if state.read != ticket {
                    return;
                }
                state.reading = false;
                state.unmoved = unmoved;
                let changed = state.kept.tokens != kept.tokens;
                state.kept = kept;
                // The list was asked for before the tokens were there.
                if changed && this.overlay == Some(super::Overlay::Tasks) {
                    this.ask_trackers(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The variables of the trackers that the window keeps, under those that are said.
    pub(super) fn kept(&self) -> integrations::Stored {
        self.settings.integrations.kept.tokens.clone()
    }

    /// Ask the clients of GitHub and GitLab how they stand, and what is left of their budgets.
    pub(super) fn check_integrations(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.read_tokens(window, cx);
        self.check_clients(true, cx);
    }

    /// Ask `gh` and `glab` whether they are signed in, and with `budgets` what is left of them.
    pub(super) fn check_clients(&mut self, budgets: bool, cx: &mut Context<Self>) {
        let state = &mut self.settings.integrations;
        state.github = None;
        state.gitlab = None;
        state.github_budget = None;
        state.gitlab_budget = None;
        cx.notify();
        for gitlab in [false, true] {
            let cli = if gitlab {
                self.glab_at(PathBuf::from("/"))
            } else {
                self.gh_at(PathBuf::from("/"))
            };
            let asking = cx.background_spawn(async move {
                let client = integrations::client(&cli);
                let budget = (budgets && client == Client::Connected).then(|| {
                    if gitlab {
                        integrations::gitlab_budget(&cli)
                    } else {
                        integrations::github_budget(&cli)
                    }
                });
                (client, budget)
            });
            cx.spawn(async move |this, cx| {
                let (client, budget) = asking.await;
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.settings.integrations;
                    if gitlab {
                        (state.gitlab, state.gitlab_budget) = (Some(client), budget);
                    } else {
                        (state.github, state.github_budget) = (Some(client), budget);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn client_card(
        name: &'static str,
        what: &'static str,
        program: &'static str,
        client: Option<Client>,
        budget: Option<&Budget>,
        cx: &Context<Self>,
    ) -> Div {
        let state = match client {
            None => tr("Checking…"),
            Some(Client::Connected) => tr("Connected"),
            Some(Client::NotInstalled) => tr("Not installed"),
            Some(Client::NotAuthenticated) => tr("Not authenticated"),
        };
        let next = match client {
            Some(Client::NotInstalled) => Some(trf("Install {} and check again.", &[program])),
            Some(Client::NotAuthenticated) => Some(trf(
                "Run {} in a terminal, then check again.",
                &[&format!("{program} auth login")],
            )),
            _ => None,
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let budget = budget.map(|budget| match budget {
            Ok(buckets) if buckets.is_empty() => vec![tr("No rate-limit headers").to_owned()],
            Ok(buckets) => buckets.iter().map(|b| budget_line(b, now)).collect(),
            Err(problem) => vec![problem.clone()],
        });
        let budget = budget.map(|lines| {
            div()
                .debug_selector(move || format!("budget-{program}"))
                .flex()
                .flex_col()
                .child(div().child(tr("API budget")))
                .children(lines)
        });
        card(name, what, state, cx).children(next).children(budget)
    }

    /// Those that a token of the environment connects, by any one of `ways`.
    fn forge_card(&self, name: &'static str, ways: &[&[&str]], cx: &App) -> Div {
        let set = ways.iter().any(|way| {
            way.iter()
                .all(|variable| self.forge_vars.get(variable).is_some())
        });
        let state = if set {
            tr("Configured")
        } else {
            tr("Not configured")
        };
        let ways: Vec<String> = ways.iter().map(|way| way.join(" + ")).collect();
        card(name, "Pull requests and their checks", state, cx)
            .child(trf("Set {} in the environment.", &[&ways.join(" / ")]))
    }

    fn tracker_card(&self, tracker: Tracker, cx: &Context<Self>) -> Div {
        let name = name_of(tracker);
        let env = self.tracker_variables();
        let token = match tracker {
            Tracker::Linear => "ORCXIDE_LINEAR_API_KEY",
            Tracker::Jira => "ORCXIDE_JIRA_API_TOKEN",
        };
        let state = &self.settings.integrations;
        let file = state.file.as_deref();
        let here = file.is_some_and(|file| integrations::load(file).has(tracker));
        let connected = env(token).is_some();
        let why = |found: &[(Tracker, String)], text: &'static str| {
            found
                .iter()
                .find(|(of, _)| *of == tracker)
                .map(|(_, problem)| trf(text, &[problem]))
        };
        let trouble = here
            .then(|| {
                why(
                    &state.kept.unread,
                    "Its token could not be read from the keyring: {}",
                )
                .or_else(|| {
                    why(
                        &state.unmoved,
                        "Its token is still in a file, not in the keyring: {}",
                    )
                })
            })
            .flatten();
        let state = if connected {
            tr("Connected")
        } else if here && state.reading {
            tr("Checking…")
        } else {
            tr("Not connected")
        };
        let what = match tracker {
            Tracker::Linear => "Browse issues and start workspaces with linked issue details.",
            Tracker::Jira => "Connect Jira Cloud or a self-hosted Jira with an API token.",
        };
        let card = card(name, what, state, cx).children(trouble);
        if let Some(form) = self
            .settings
            .integrations
            .form
            .as_ref()
            .filter(|f| f.tracker == tracker)
        {
            return card.child(Self::tracker_form(form, cx));
        }
        if connected && !here {
            return card.child(trf("Set by {} in the environment.", &[token]));
        }
        let action = if here {
            button("tracker-disconnect", tr("Disconnect"), false, cx)
                .id(("tracker-disconnect", tracker as usize))
                .debug_selector(move || format!("disconnect-{name}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_disconnect(tracker, window, cx);
                }))
        } else {
            button("tracker-connect", tr("Connect"), false, cx)
                .id(("tracker-connect", tracker as usize))
                .debug_selector(move || format!("connect-{name}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_tracker_form(tracker, window, cx);
                }))
        };
        card.child(div().flex().justify_end().child(action))
    }

    fn open_tracker_form(&mut self, tracker: Tracker, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |label: &'static str, hint: &'static str, masked: bool| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(masked));
            (label, input)
        };
        let fields = match tracker {
            Tracker::Linear => vec![field("Personal API key", "lin_api_...", true)],
            Tracker::Jira => vec![
                field("Site URL", "https://example.atlassian.net", false),
                field("Email", "you@example.com", false),
                field("API token", "", true),
            ],
        };
        if let Some((_, input)) = fields.first() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.settings.integrations.said = None;
        self.settings.integrations.form = Some(Form {
            tracker,
            fields,
            checking: false,
            problem: None,
        });
        cx.notify();
    }

    fn tracker_form(form: &Form, cx: &Context<Self>) -> Div {
        let fields = form.fields.iter().map(|(label, input)| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(tr(label))
                .child(Input::new(input))
        });
        let cancel = button("tracker-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
            |this, _, _, cx| {
                this.settings.integrations.form = None;
                cx.notify();
            },
        ));
        let verify = if form.checking {
            tr("Verifying…")
        } else {
            tr("Connect")
        };
        let connect = button("tracker-save", verify, true, cx)
            .debug_selector(|| "tracker-save".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.connect_tracker(window, cx)));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(fields)
            .child(div().child(tr("Kept in the keyring of the desktop.")))
            .children(
                form.problem
                    .clone()
                    .map(|said| div().text_color(cx.theme().danger).child(said)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .child(connect),
            )
    }

    /// Ask the tracker with what was typed, and keep it when the tracker answers.
    fn connect_tracker(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.settings.integrations.form else {
            return;
        };
        if form.checking {
            return;
        }
        let typed: Vec<String> = form
            .fields
            .iter()
            .map(|(_, input)| input.read(cx).value().trim().to_owned())
            .collect();
        if typed.iter().any(String::is_empty) {
            form.problem = Some(tr("This field is required.").into());
            cx.notify();
            return;
        }
        let tracker = form.tracker;
        let sign_in = match (tracker, typed.as_slice()) {
            (Tracker::Linear, [key]) => SignIn::Linear(key.clone()),
            (Tracker::Jira, [url, email, token])
                if url.starts_with("https://") || url.starts_with("http://") =>
            {
                SignIn::Jira(Jira {
                    url: url.trim_end_matches('/').to_owned(),
                    email: email.clone(),
                    token: token.clone(),
                })
            }
            _ => {
                form.problem = Some(tr("The site URL starts with https://").into());
                cx.notify();
                return;
            }
        };
        let Some(file) = self.settings.integrations.file.clone() else {
            return;
        };
        let tools = self.prefs.keyring.0.clone();
        if let Some(form) = &mut self.settings.integrations.form {
            form.checking = true;
            form.problem = None;
        }
        cx.notify();
        let said = self.said_variables();
        let asking = cx.background_spawn(async move {
            // The typed token is checked, not one of the environment.
            let without = move |name: &str| {
                let token = ["ORCXIDE_LINEAR_API_KEY", "ORCXIDE_JIRA_API_TOKEN"];
                (!token.contains(&name)).then(|| said(name)).flatten()
            };
            let env = integrations::layered(without, sign_in.alone());
            integrations::verify(tracker, &env)?;
            integrations::connect(&file, &tools, &sign_in)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.read_tokens(window, cx);
                let state = &mut this.settings.integrations;
                // Given up in the meantime, or another is filled in.
                let Some(form) = state.form.as_mut().filter(|f| f.tracker == tracker) else {
                    return;
                };
                match done {
                    Ok(()) => state.form = None,
                    Err(error) => {
                        form.checking = false;
                        form.problem = Some(error.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_disconnect(&mut self, tracker: Tracker, window: &mut Window, cx: &mut Context<Self>) {
        let name = name_of(tracker);
        let forget = Choice::new("disconnect", "Disconnect", true, move |this, window, cx| {
            this.disconnect_tracker(tracker, window, cx);
        });
        let lines = vec![Line::Text(
            tr("Its token is removed from this computer. Nothing changes at the service.")
                .to_owned(),
        )];
        let ticket = self.next_id();
        let title = trf("Disconnect {}?", &[name]);
        let confirmation = Confirmation::new(title, lines, vec![forget], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn disconnect_tracker(&mut self, tracker: Tracker, window: &Window, cx: &Context<Self>) {
        let Some(file) = self.settings.integrations.file.clone() else {
            return;
        };
        let tools = self.prefs.keyring.0.clone();
        self.settings.integrations.said = None;
        let removing =
            cx.background_spawn(async move { integrations::disconnect(&file, &tools, tracker) });
        cx.spawn_in(window, async move |this, cx| {
            let done = removing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.settings.integrations.said = done.err().map(SharedString::from);
                this.read_tokens(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn integration_cards(&self, sought: &str, cx: &Context<Self>) -> Option<Div> {
        let state = &self.settings.integrations;
        let wanted = |name: &str| {
            sought.is_empty()
                || name.to_lowercase().contains(sought)
                || tr("Integrations").to_lowercase().contains(sought)
        };
        let mut cards: Vec<Div> = Vec::new();
        if wanted("GitHub") {
            cards.push(Self::client_card(
                "GitHub",
                "Pull requests, issues, and checks via the gh CLI.",
                "gh",
                state.github,
                state.github_budget.as_ref(),
                cx,
            ));
        }
        if wanted("GitLab") {
            cards.push(Self::client_card(
                "GitLab",
                "Merge requests, issues, and pipelines via the glab CLI.",
                "glab",
                state.gitlab,
                state.gitlab_budget.as_ref(),
                cx,
            ));
        }
        for (name, ways) in FORGES {
            if wanted(name) {
                cards.push(self.forge_card(name, ways, cx));
            }
        }
        for tracker in [Tracker::Linear, Tracker::Jira] {
            if wanted(name_of(tracker)) {
                cards.push(self.tracker_card(tracker, cx));
            }
        }
        if cards.is_empty() {
            return None;
        }
        let again = button("integrations-check", tr("Re-check"), false, cx)
            .debug_selector(|| "integrations-check".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.check_integrations(window, cx)));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("Integrations")),
                        )
                        .child(again),
                )
                .children(state.said.clone())
                .children(cards),
        )
    }
}
