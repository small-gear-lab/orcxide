// The list of accounts, the choice of the one that is used, adding, signing in and removing, and their words follow
// Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/accounts/claude/accounts-pane-claude-section.tsx
//   src/renderer/src/components/settings/accounts/codex/accounts-pane-codex-section.tsx
//   src/renderer/src/components/settings/accounts/accounts-pane-removal-dialogs.tsx
//   src/renderer/src/components/settings/accounts/add-account.tsx
//   src/main/claude-accounts/sign-in/claude-login-session.ts
//   src/main/codex-accounts/login/codex-login-session.ts
// the usage of each account, the order by dragging and the search, at commit e00f8a7b6:
//   src/renderer/src/components/settings/accounts/account-card-usage.tsx
//   src/renderer/src/components/settings/accounts/sortable-account-rows.tsx
//   src/renderer/src/components/settings/accounts/account-filter.ts
// the switcher of the usage card, at commit e00f8a7b6:
//   src/renderer/src/components/status-bar/accounts/AccountSwitchList.tsx
//   src/renderer/src/components/status-bar/accounts/AccountSwitchRowItem.tsx
// and the e-mail address of a sign-in, at commit 482c3f763:
//   src/main/claude-accounts/sign-in/claude-account-folder.ts
//   src/main/codex-accounts/credentials/codex-auth-identity.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The accounts of Claude Code, Codex, `OpenCode`, Devin and Muse. Each has a directory of its own, in which the agent keeps its sign-in;
//! orcxide makes the directory and runs the sign-in of the agent. Of what the agent keeps it reads whose the sign-in
//! is, and nothing of it is written or sent anywhere.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::SpawnOptions;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::rates::{Provider, UsageState};
use super::settings::{Section, managed, read_document, save_document};
use crate::account_kinds;
use crate::account_sharing::{Sharing, SystemHomes};
use crate::cli::accounts::{directory_of, identity, identity_file, ours};
use crate::config::{Account, Config, Percentage};
use crate::i18n::{tr, trf};
use crate::launch::Launch;
use orcxide_core::Roots;

/// The file in which an agent keeps its sign-in; only whether it is there is looked at.
fn credential_file(agent: &str) -> &'static str {
    account_kinds::kind(agent).map_or(".credentials.json", |kind| kind.credential)
}

/// What was read of the files of the sign-ins, each with the time it was written.
type Read = BTreeMap<PathBuf, (SystemTime, Option<String>)>;

#[derive(Default)]
pub(super) struct Accounts {
    /// So that a file is read again only when it has changed.
    read: RefCell<Read>,
    /// Where the directories of added accounts are made.
    pub(super) home: Option<PathBuf>,
    /// The usual folders of the agents, which the accounts share with.
    system: Option<SystemHomes>,
    pub(super) form: Option<Form>,
    said: Option<SharedString>,
    /// The spent accounts, as `agent:name`, of which it was said that there is none to switch to.
    stuck: BTreeSet<String>,
    pub(super) agy: super::agy_accounts::AgyShown,
}

/// The dialog that names an account.
pub(super) struct Form {
    pub(super) agent: &'static str,
    /// The one that is renamed; a new one without it.
    renamed: Option<String>,
    pub(super) name: Entity<InputState>,
}

/// What is done to the list in the file.
pub(super) enum Edit<'a> {
    Add(&'a Account),
    Rename(&'a str),
    Remove,
    /// Make it the one new sessions use; the usual sign-in without a name.
    Select,
    /// Put it where the account of the same agent with this name is.
    Move(&'a str),
    /// Have automatic switching pass over it, or no longer.
    Pause(bool),
}

/// What the sign-in that the CLI itself has is, as `components/settings/accounts/cli-login-hint.ts` of Orca
/// (<https://github.com/stablyai/orca>), commit e00f8a7b6, says it. Copyright (c) 2026 Lovecast Inc., MIT License:
/// see `licenses/orca-MIT.txt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliLogin {
    SignedOut,
    /// Whether it is kept too cannot be told.
    Untold,
    Saved,
    NotSaved,
}

impl CliLogin {
    /// `whose` it is, beside the sign-ins `kept` as accounts.
    fn of(signed_out: bool, whose: Option<&str>, kept: &[Option<String>]) -> Self {
        if signed_out {
            return Self::SignedOut;
        }
        if kept.is_empty() {
            return Self::NotSaved;
        }
        match whose {
            None => Self::Untold,
            Some(whose) if kept.iter().any(|k| k.as_deref() == Some(whose)) => Self::Saved,
            Some(_) => Self::NotSaved,
        }
    }

    fn said(self) -> &'static str {
        match self {
            Self::SignedOut => tr("This machine's login, signed out"),
            Self::Untold => tr("This machine's login"),
            Self::Saved => tr("This machine's login, also saved in orcxide"),
            Self::NotSaved => tr("This machine's login, not saved in orcxide"),
        }
    }

    /// The button on its row, which adds an account.
    const fn button(self) -> Option<&'static str> {
        match self {
            Self::SignedOut => Some("Sign in"),
            Self::NotSaved => Some("Add to orcxide"),
            Self::Untold | Self::Saved => None,
        }
    }
}

/// An account that is dragged to another place in its list.
#[derive(Clone)]
struct Dragged {
    agent: &'static str,
    name: String,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .border_1()
            .border_color(cx.theme().border)
            .child(self.name.clone())
    }
}

/// Move the account `name` of `agent` to the place of `to`, keeping where each table stands in the file.
fn reorder(list: &mut ArrayOfTables, agent: &str, name: &str, to: &str) {
    let holds = |table: &Table, key, text| table.get(key).and_then(Item::as_str) == Some(text);
    let mut tables: Vec<Table> = list.iter().cloned().collect();
    let at = |tables: &[Table], name| {
        tables
            .iter()
            .position(|t| holds(t, "agent", agent) && holds(t, "name", name))
    };
    let (Some(from), Some(to)) = (at(&tables, name), at(&tables, to)) else {
        return;
    };
    let places: Vec<_> = tables.iter().map(Table::position).collect();
    let moved = tables.remove(from);
    tables.insert(to, moved);
    list.clear();
    for (mut table, place) in tables.into_iter().zip(places) {
        table.set_position(place);
        list.push(table);
    }
}

fn said_of_sharing(warnings: Vec<String>) {
    for warning in warnings {
        eprintln!("orcxide: account sharing: {warning}");
    }
}

fn agents_table(document: &mut DocumentMut) -> Result<&mut Table, String> {
    let agents = document.entry("agents").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    agents
        .as_table_mut()
        .ok_or_else(|| trf("{} is not a table", &["agents"]))
}

/// Change the accounts of `agent` in the file, and leave the rest.
fn store(file: &Path, agent: &str, name: Option<&str>, edit: &Edit<'_>) -> Result<(), String> {
    let mut document = read_document(file)?;
    let agents = agents_table(&mut document)?;
    let chosen = agents
        .get("selected")
        .and_then(|selected| selected.get(agent))
        .and_then(Item::as_str)
        .map(str::to_owned);
    let holds = |table: &Table, key, text| table.get(key).and_then(Item::as_str) == Some(text);
    if let Some(name) = name {
        let paused = match edit {
            Edit::Pause(on) => Some(on.then_some(name)),
            Edit::Rename(new) => Some(Some(*new)),
            Edit::Remove => Some(None),
            _ => None,
        };
        if let Some(kept) = paused {
            note_paused(agents, agent, name, kept, matches!(edit, Edit::Pause(_)))?;
        }
    }
    let list = agents
        .entry("accounts")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| trf("{} is not a table", &["agents.accounts"]))?;
    let at = name.and_then(|name| {
        list.iter()
            .position(|t| holds(t, "agent", agent) && holds(t, "name", name))
    });
    // The new choice, when it changes: `Some(None)` is the usual sign-in.
    let choice = match edit {
        Edit::Add(account) => {
            let mut table = Table::new();
            table.insert("agent", value(&account.agent));
            table.insert("name", value(&account.name));
            table.insert(
                "directory",
                value(account.directory.to_string_lossy().as_ref()),
            );
            list.push(table);
            None
        }
        Edit::Rename(new) => {
            if let Some(table) = at.and_then(|at| list.get_mut(at)) {
                table.insert("name", value(*new));
            }
            (chosen.as_deref() == name).then_some(Some(*new))
        }
        Edit::Remove => {
            if let Some(at) = at {
                list.remove(at);
            }
            (chosen.as_deref() == name).then_some(None)
        }
        Edit::Select => Some(name),
        Edit::Pause(_) => None,
        Edit::Move(to) => {
            if let Some(name) = name {
                reorder(list, agent, name, to);
            }
            None
        }
    };
    if let Some(choice) = choice {
        let selected = agents
            .entry("selected")
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| trf("{} is not a table", &["agents.selected"]))?;
        match choice {
            Some(name) => {
                selected.insert(agent, value(name));
            }
            None => {
                selected.remove(agent);
            }
        }
    }
    save_document(file, &document)
}

/// Take `agent:name` out of the accounts that are passed over, and put `agent:kept` there when it was among them,
/// or when it is `asked` for.
fn note_paused(
    agents: &mut Table,
    agent: &str,
    name: &str,
    kept: Option<&str>,
    asked: bool,
) -> Result<(), String> {
    if !asked && !agents.contains_key("paused_accounts") {
        return Ok(());
    }
    let list = agents
        .entry("paused_accounts")
        .or_insert_with(|| value(Array::new()))
        .as_array_mut()
        .ok_or_else(|| trf("{} is not a list", &["agents.paused_accounts"]))?;
    let entry = format!("{agent}:{name}");
    let was = list.iter().any(|v| v.as_str() == Some(&entry));
    list.retain(|v| v.as_str() != Some(&entry));
    if let Some(kept) = kept.filter(|_| asked || was) {
        list.push(format!("{agent}:{kept}"));
    }
    Ok(())
}

/// What can be told of an account that could be switched to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Candidate {
    Ready,
    Unusable,
    /// Its usage has not been answered yet.
    Unknown,
}

/// The first of `names`, in the order of the list, that is ready: the order of the accounts is their priority. None
/// while an earlier one is not yet known, or when none is.
pub(super) fn next_account<'a>(
    names: &[&'a str],
    mut told: impl FnMut(&str) -> Candidate,
) -> Option<&'a str> {
    for name in names {
        match told(name) {
            Candidate::Ready => return Some(name),
            Candidate::Unusable => {}
            Candidate::Unknown => return None,
        }
    }
    None
}

/// Why there is no account to switch to, as `automatic-switch-reason.ts` of Orca
/// (<https://github.com/stablyai/orca>), commit f1b33602821c, says and orders it. Copyright (c) 2026 Lovecast Inc., MIT
/// License: see `licenses/orca-MIT.txt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stuck {
    /// Another account is out of usage too.
    Spent,
    /// The usage of one could not be read.
    Unchecked,
    Paused,
    SignedOut,
}

impl Stuck {
    /// The reason for the ways in which the other accounts were passed over: the first one, in the order above.
    fn reason(passed: &BTreeSet<Self>) -> &'static str {
        match passed.first() {
            Some(Self::Spent) => "All saved {} accounts are out of usage.",
            Some(Self::Unchecked) => "Couldn't check the other {} accounts.",
            Some(Self::Paused) => {
                "{} is out of usage and your other accounts are paused. Resume one in Settings to switch."
            }
            Some(Self::SignedOut) => {
                "{} is out of usage. Your other accounts need signing in again before orcxide can switch."
            }
            None => {
                "{} is out of usage. orcxide couldn't find another saved account of it to switch to."
            }
        }
    }
}

fn word(id: &'static str, at: usize, said: &'static str) -> Stateful<Div> {
    div()
        .id((id, at))
        .debug_selector(move || format!("{id}-{at}"))
        .px_1()
        .cursor_pointer()
        .child(tr(said))
}

impl Workbench {
    pub fn set_accounts_home(&mut self, home: Option<PathBuf>) {
        self.settings.accounts.home = home;
    }

    /// Have the accounts share history and settings with the usual folders of their agents.
    pub fn set_system_homes(&mut self, system: Option<SystemHomes>, cx: &Context<Self>) {
        self.settings.accounts.system = system;
        self.share_with_accounts(cx);
    }

    fn accounts_sharing(&self) -> Option<Sharing> {
        Some(Sharing {
            accounts: self.settings.accounts.home.clone()?,
            system: self.settings.accounts.system.clone()?,
        })
    }

    /// Bring every account up to what it shares, aside.
    pub(super) fn share_with_accounts(&self, cx: &Context<Self>) {
        let Some(sharing) = self.accounts_sharing() else {
            return;
        };
        let accounts = self.agents.accounts.clone();
        let history = self.agents.codex_share_history;
        cx.background_spawn(async move {
            for account in accounts {
                said_of_sharing(sharing.prepare(&account, history));
            }
        })
        .detach();
    }

    /// Before an agent of an account starts, so that it finds what the account shares.
    pub(super) fn share_before_start(&self, launch: &Launch) {
        if let Some(places) = self.hook_places.as_ref().filter(|_| launch.host.is_none()) {
            account_kinds::hooks_of_account(places, launch, &self.agents);
        }
        let Some(sharing) = self.accounts_sharing().filter(|_| launch.host.is_none()) else {
            return;
        };
        let started = self.agents.accounts.iter().filter(|account| {
            Account::variable(&account.agent).is_some_and(|variable| {
                launch
                    .environment
                    .iter()
                    .any(|(name, value)| name == variable && Path::new(value) == account.directory)
            })
        });
        for account in started {
            said_of_sharing(sharing.prepare(account, self.agents.codex_share_history));
        }
    }

    /// The places to list sessions from: an account that shares the usual history would list it twice.
    pub(super) fn distinct_history(&self) -> Vec<(Option<String>, Roots)> {
        let sharing = self.accounts_sharing();
        let mut places = self.session_places();
        if let Some(sharing) = sharing.filter(|_| places.iter().any(|(name, _)| name.is_none())) {
            let shared: Vec<&Account> = self
                .agents
                .accounts
                .iter()
                .filter(|account| sharing.shares_history(account))
                .collect();
            places.retain(|(name, roots)| {
                !shared.iter().any(|account| {
                    name.as_ref() == Some(&account.name)
                        && (roots.claude == account.directory || roots.codex == account.directory)
                })
            });
        }
        places
    }

    /// The account to go on with a session of the usual history in: the one that new sessions use, when it
    /// shares that history.
    pub(super) fn account_sharing_history(&self, agent: &str) -> Option<String> {
        let name = self.agents.selected.get(agent)?;
        let account = self.account(agent, name)?;
        self.accounts_sharing()?
            .shares_history(account)
            .then(|| name.clone())
    }

    /// Select the account of `agent` as the user did, and have its running agents follow.
    pub(super) fn choose_account(
        &mut self,
        agent: &'static str,
        name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let before = self.agents.selected.get(agent).cloned();
        let done = self.put_account(agent, name, &Edit::Select, cx);
        if done {
            let after = name.map(str::to_owned);
            self.follow_account(agent, (before, after), false, window, cx);
        }
        done
    }

    /// Change the accounts in the file and in what is started from now on. Says whether it is done.
    fn put_account(
        &mut self,
        agent: &str,
        name: Option<&str>,
        edit: &Edit<'_>,
        cx: &mut Context<Self>,
    ) -> bool {
        cx.notify();
        let Some(files) = self.settings_files() else {
            return false;
        };
        let fixed = ["agents.accounts", "agents.selected"]
            .iter()
            .any(|key| managed(&files.managed, key));
        let done = if fixed {
            Err(tr("Fixed by the administrator").to_owned())
        } else {
            store(&files.user, agent, name, edit)
                .and_then(|()| Config::load_from(Some(&files.user), &files.managed))
        };
        match done {
            Ok(config) => {
                self.agents.accounts = config.agents.accounts;
                self.agents.selected = config.agents.selected;
                self.agents.paused_accounts = config.agents.paused_accounts;
                self.settings.accounts.said = None;
                true
            }
            Err(error) => {
                self.settings.accounts.said = Some(error.into());
                false
            }
        }
    }

    pub(super) fn open_account_form(
        &mut self,
        agent: &'static str,
        renamed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = renamed.clone().unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(old));
        self.settings.accounts.said = None;
        self.settings.accounts.form = Some(Form {
            agent,
            renamed,
            name,
        });
        self.focus_account_form(window, cx);
        cx.notify();
    }

    /// Give the keys to the dialog, when it is open.
    pub(super) fn focus_account_form(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(form) = &self.settings.accounts.form else {
            return false;
        };
        form.name.update(cx, |name, cx| name.focus(window, cx));
        true
    }

    fn close_account_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.accounts.form = None;
        self.settings.accounts.said = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn save_account_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.settings.accounts.form else {
            return;
        };
        let (agent, renamed) = (form.agent, form.renamed.clone());
        let name = form.name.read(cx).value().trim().to_owned();
        if renamed.as_ref() == Some(&name) {
            self.close_account_form(window, cx);
            return;
        }
        let done = match renamed {
            _ if self.account(agent, &name).is_some() => {
                Err(trf("{} has an account {} already", &[agent, &name]))
            }
            Some(_) if name.is_empty() => Err(tr("An account needs a name").to_owned()),
            Some(old) => Ok(self.put_account(agent, Some(&old), &Edit::Rename(&name), cx)),
            None => self.add_account(agent, &name, window, cx),
        };
        match done {
            Ok(true) => self.close_account_form(window, cx),
            Ok(false) => {}
            Err(error) => {
                self.settings.accounts.said = Some(error.into());
                cx.notify();
            }
        }
    }

    /// The directory of the account of `agent` that is called `name`.
    pub(super) fn account_directory(&self, agent: &str, name: &str) -> Option<PathBuf> {
        self.account(agent, name).map(|a| a.directory.clone())
    }

    fn account(&self, agent: &str, name: &str) -> Option<&Account> {
        let accounts = self.agents.accounts.iter();
        accounts
            .into_iter()
            .find(|a| a.agent == agent && a.name == name)
    }

    /// Make the directory, keep the account and sign it in.
    fn add_account(
        &mut self,
        agent: &str,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        let home = self.settings.accounts.home.as_deref();
        let home = home.ok_or_else(|| tr("there is no home directory").to_owned())?;
        let directory = directory_of(home, agent, name)?;
        // A directory that is there holds what is not known here, perhaps another sign-in.
        if directory.symlink_metadata().is_ok() {
            return Err(trf(
                "{} is there already",
                &[&directory.display().to_string()],
            ));
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .map_err(|error| error.to_string())?;
        let account = Account {
            agent: agent.to_owned(),
            name: name.to_owned(),
            directory,
        };
        if !self.put_account(agent, None, &Edit::Add(&account), cx) {
            // Still empty.
            let _ = fs::remove_dir(&account.directory);
            return Ok(false);
        }
        if let Some(sharing) = self.accounts_sharing() {
            said_of_sharing(sharing.prepare(&account, self.agents.codex_share_history));
        }
        self.sign_in(&account, window, cx);
        Ok(true)
    }

    /// Run the sign-in of the agent in a tab, with the directory of the account.
    pub(super) fn sign_in(
        &mut self,
        account: &Account,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sign_in_agent(&account.agent, Some(&account.directory), window, cx);
    }

    /// Run the sign-in of `agent` in a tab; with the directory of an account, or as the system is set up.
    pub(super) fn sign_in_agent(
        &mut self,
        kind: &str,
        directory: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let search = self
            .agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let Some(&account_kinds::Kind {
            id, title, login, ..
        }) = account_kinds::kind(kind)
        else {
            return;
        };
        let program = match account_kinds::sign_in_program(id, &search) {
            Ok(program) => program,
            Err(why) => {
                self.settings.accounts.said = Some(trf(why, &[title]).into());
                cx.notify();
                return;
            }
        };
        // The shell stays, so that what the sign-in said can be read.
        // Tests set their own, so as not to run the shell of whoever runs them.
        let shell = self.shell.as_ref().map_or_else(
            || std::env::var("SHELL").unwrap_or_else(|_| "sh".to_owned()),
            |(shell, _)| shell.clone(),
        );
        let set = directory.map(|directory| account_kinds::sign_in_environment(id, directory));
        let set = set.into_iter().flatten();
        let mut arguments: Vec<String> =
            set.map(|(name, value)| format!("{name}={value}")).collect();
        arguments.extend([
            "sh".to_owned(),
            "-c".to_owned(),
            r#"shell=$1; shift; "$@"; exec "$shell""#.to_owned(),
            "orcxide".to_owned(),
            shell,
            program.to_string_lossy().into_owned(),
        ]);
        arguments.extend(login.iter().map(ToString::to_string));
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("env".to_owned(), arguments)),
            working_directory: None,
        };
        self.overlay = None;
        let beside = self.active_pane();
        self.open_tab(options, beside, window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.name = Some(trf("Sign in with {}", &[title]));
        }
        self.remember();
    }

    /// Ask before an account is removed, naming what goes with it.
    pub(super) fn ask_to_remove_account(
        &mut self,
        account: Account,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = account.directory.display().to_string();
        let deletes = ours(self.settings.accounts.home.as_deref(), &account);
        let mut lines = vec![Line::Text(account.name.clone())];
        let shared = self.accounts_sharing().is_some_and(|sharing| {
            sharing.shares_history(&account) && !sharing.keeps_own_history(&account)
        });
        if deletes && shared {
            lines.push(Line::Warning(tr("This account’s folder is deleted, including its sign-in and MCP logins. This cannot be undone. The history it shares stays in the agent’s own folder.").to_owned()));
        } else if deletes {
            lines.push(Line::Warning(tr("This account’s folder is deleted, including its sign-in, MCP logins and past sessions. This cannot be undone.").to_owned()));
        } else {
            lines.push(Line::Text(
                tr("The folder was not made by orcxide and stays on disk.").to_owned(),
            ));
        }
        lines.push(Line::Item(directory));
        let selected = self.agents.selected.get(&account.agent);
        if selected == Some(&account.name) {
            lines.push(Line::Text(
                tr("New sessions use the system default.").to_owned(),
            ));
        }
        let title = tr(if account.agent == "codex" {
            "Remove Codex Account?"
        } else {
            "Remove Claude Account?"
        });
        let remove = Choice::new(
            "confirm-remove-account",
            "Remove account",
            true,
            move |this, _, cx| this.remove_account(&account, cx),
        );
        let asked = Confirmation::new(title.to_owned(), lines, vec![remove], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Once the selected account of `provider` has reached a limit, select the next one that is not paused, is
    /// signed in and has usage left. As "Switch accounts automatically" of Orca, for what is started from now on.
    pub(super) fn switch_spent_account(
        &mut self,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = provider.id();
        if !self.switches(agent) || Provider::of_accounts(agent) != Some(provider) {
            return;
        }
        let Some(selected) = self.selected_account(provider).map(str::to_owned) else {
            return;
        };
        let told = format!("{agent}:{selected}");
        let state = self.account_usage_state(provider, &selected);
        if state == UsageState::Spent {
            self.cool_down(agent, &selected, self.spent_until(provider, &selected));
        }
        if state != UsageState::Spent {
            // It is said again the next time this account is spent.
            self.settings.accounts.stuck.remove(&told);
            return;
        }
        let mut passed = BTreeSet::new();
        let resting =
            |a: &Account| a.agent == agent && a.name != selected && self.paused(agent, &a.name);
        if self.agents.accounts.iter().any(resting) {
            passed.insert(Stuck::Paused);
        }
        let others: Vec<(String, PathBuf)> = self
            .agents
            .accounts
            .iter()
            .filter(|a| a.agent == agent && a.name != selected)
            .filter(|a| !self.paused(agent, &a.name))
            .map(|a| (a.name.clone(), a.directory.clone()))
            .collect();
        let names: Vec<&str> = others.iter().map(|o| o.0.as_str()).collect();
        let mut ask = false;
        let next = next_account(&names, |name| {
            let signed_in = others
                .iter()
                .any(|o| o.0 == name && o.1.join(credential_file(agent)).exists());
            if !signed_in {
                passed.insert(Stuck::SignedOut);
                return Candidate::Unusable;
            }
            if self.cooling(agent, name) {
                passed.insert(Stuck::Spent);
                return Candidate::Unusable;
            }
            match self.account_usage_state(provider, name) {
                UsageState::Left => Candidate::Ready,
                UsageState::Spent => {
                    passed.insert(Stuck::Spent);
                    Candidate::Unusable
                }
                UsageState::Failed => {
                    passed.insert(Stuck::Unchecked);
                    Candidate::Unusable
                }
                UsageState::Unknown => {
                    ask = true;
                    Candidate::Unknown
                }
            }
        })
        .map(str::to_owned);
        if ask {
            self.refresh_usage(provider, false, window, cx);
        }
        if next.is_none() && !ask && self.settings.accounts.stuck.insert(told) {
            let title = account_kinds::kind(agent).map_or(agent, |kind| kind.title);
            self.sidebar.report(trf(Stuck::reason(&passed), &[title]));
        }
        if let Some(next) = next
            && self.put_account(agent, Some(&next), &Edit::Select, cx)
        {
            self.sidebar.report(trf(
                "{} reached its usage limit. Switched to {}.",
                &[&selected, &next],
            ));
            self.follow_account(agent, (Some(selected), Some(next)), true, window, cx);
        }
    }

    /// Whether the accounts of `agent` are switched automatically, as `automatic-account-switching.ts` of Orca
    /// (<https://github.com/stablyai/orca>), commit f1b33602821c, decides it. Copyright (c) 2026 Lovecast Inc., MIT
    /// License: see `licenses/orca-MIT.txt`.
    pub(super) fn switches(&self, agent: &str) -> bool {
        self.agents.auto_switch && !self.agents.auto_switch_off.iter().any(|off| off == agent)
    }

    /// Switch the accounts of `agent` automatically, or not, while the other agents' are.
    fn set_switches(&mut self, agent: &str, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut off = self.agents.auto_switch_off.clone();
        off.retain(|other| other != agent);
        if !on {
            off.push(agent.to_owned());
        }
        let off: toml_edit::Array = off.iter().map(String::as_str).collect();
        self.put_setting("agents.auto_switch_off", Some(off.into()), window, cx);
    }

    fn paused(&self, agent: &str, name: &str) -> bool {
        let entry = format!("{agent}:{name}");
        self.agents.paused_accounts.contains(&entry)
    }

    fn remove_account(&mut self, account: &Account, cx: &mut Context<Self>) {
        let deletes = ours(self.settings.accounts.home.as_deref(), account);
        let name = Some(account.name.as_str());
        if !self.put_account(&account.agent, name, &Edit::Remove, cx) || !deletes {
            return;
        }
        // A link is removed, not what it leads to.
        let removed = match account.directory.symlink_metadata() {
            Ok(found) if found.is_symlink() => fs::remove_file(&account.directory),
            Ok(_) => fs::remove_dir_all(&account.directory),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
        if let Err(error) = removed {
            self.settings.accounts.said = Some(error.to_string().into());
        }
    }

    /// The title of the dialog, and its content.
    pub(super) fn account_form_view(
        &self,
        cx: &Context<Self>,
    ) -> Option<(&'static str, AnyElement)> {
        let form = self.settings.accounts.form.as_ref()?;
        let provider = account_kinds::kind(form.agent)?.title;
        let (title, confirm) = if form.renamed.is_some() {
            (tr("Rename"), tr("Save").to_owned())
        } else {
            (tr("Add account"), trf("Sign in with {}", &[provider]))
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.close_account_form(window, cx);
                    }
                    "enter" => {
                        cx.stop_propagation();
                        this.save_account_form(window, cx);
                    }
                    _ => {}
                }
            }))
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("Name")))
            .child(Input::new(&form.name))
            .children(self.settings.accounts.said.clone())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("account-cancel", tr("Cancel"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_account_form(window, cx)),
                    ))
                    .child(button("account-save", confirm, true, cx).on_click(
                        cx.listener(|this, _, window, cx| this.save_account_form(window, cx)),
                    )),
            );
        Some((title, body.into_any_element()))
    }

    /// Whose the sign-in of `agent` in `directory` is.
    fn signed_in_as(&self, agent: &str, directory: &Path) -> Option<String> {
        let file = identity_file(agent, directory);
        let written = fs::metadata(&file).and_then(|m| m.modified()).ok()?;
        let mut read = self.settings.accounts.read.borrow_mut();
        if let Some((_, said)) = read.get(&file).filter(|(at, _)| *at == written) {
            return said.clone();
        }
        let said = identity(agent, &fs::read_to_string(&file).ok()?);
        read.insert(file, (written, said.clone()));
        said
    }

    /// The section of the settings.
    pub(super) fn account_cards(&self, sought: &str, cx: &Context<Self>) -> Option<Div> {
        let cards: Vec<Div> = account_kinds::KINDS
            .iter()
            .enumerate()
            .filter(|(_, account_kinds::Kind { id: agent, .. })| {
                Self::sought_all(agent, sought)
                    || self
                        .agents
                        .accounts
                        .iter()
                        .any(|a| a.agent == *agent && self.sought_account(a, sought))
            })
            .map(|(at, kind)| self.provider_card(at, kind.id, kind.title, sought, cx))
            .collect();
        let agy = self.agy_card(sought, cx);
        (!cards.is_empty() || agy.is_some()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_6()
                .children(
                    self.settings
                        .accounts
                        .said
                        .clone()
                        .filter(|_| self.settings.accounts.form.is_none()),
                )
                .children(cards)
                .children(agy)
        })
    }

    /// Whether the accounts of `agent` are switched, while switching is on. Orca offers it where there are accounts
    /// to switch between.
    fn switching_choice(
        &self,
        at: usize,
        agent: &'static str,
        cx: &Context<Self>,
    ) -> Option<Checkbox> {
        let accounts = self.agents.accounts.iter().filter(|a| a.agent == agent);
        (self.agents.auto_switch && accounts.count() > 1).then(|| {
            Checkbox::new(("account-switching", at))
                .label(tr("Switch accounts automatically"))
                .checked(self.switches(agent))
                .on_click(cx.listener(move |this, on: &bool, window, cx| {
                    this.set_switches(agent, *on, window, cx);
                }))
        })
    }

    fn provider_card(
        &self,
        at: usize,
        agent: &'static str,
        title: &'static str,
        sought: &str,
        cx: &Context<Self>,
    ) -> Div {
        let selected = self.agents.selected.get(agent);
        let used = selected.filter(|name| self.account(agent, name).is_some());
        // Where the usual sign-in of the other agents is kept is theirs to say.
        let usual = self.session_roots.as_ref().and_then(|roots| match agent {
            "codex" => Some(roots.codex.clone()),
            "claude" => Some(roots.claude.clone()),
            _ => None,
        });
        let whose = usual
            .as_ref()
            .and_then(|folder| self.signed_in_as(agent, folder));
        let signed_out = whose.is_none()
            && usual.is_some_and(|folder| !folder.join(credential_file(agent)).exists());
        let kept: Vec<Option<String>> = self
            .agents
            .accounts
            .iter()
            .filter(|a| a.agent == agent)
            .map(|a| self.signed_in_as(agent, &a.directory))
            .collect();
        let login = CliLogin::of(signed_out, whose.as_deref(), &kept);
        let add_login = login.button().map(|said| {
            word("account-cli-add", at, said).on_click(cx.listener(move |this, _, window, cx| {
                this.open_account_form(agent, None, window, cx);
            }))
        });
        let sharing = self.accounts_sharing();
        let apart = |account: &Account| {
            sharing
                .as_ref()
                .is_some_and(|sharing| sharing.keeps_own_history(account))
        };
        let system = Self::account_row(
            at * 100,
            agent,
            (None, whose, false),
            (used.is_none(), self.account_usage_line(agent, None)),
            Some(login.said()),
            cx,
        );
        let mut rows = vec![system.children(add_login)];
        let all = Self::sought_all(agent, sought);
        let accounts = self
            .agents
            .accounts
            .iter()
            .filter(|a| a.agent == agent && (all || self.sought_account(a, sought)));
        if !all {
            rows.clear();
        }
        rows.extend(accounts.enumerate().map(|(n, account)| {
            let on = used == Some(&account.name);
            let whose = self.signed_in_as(agent, &account.directory);
            let usage = self.account_usage_line(agent, Some(&account.name));
            let number = at * 100 + n + 1;
            let name = &account.name;
            let pause = self.pause_word(number, agent, name, cx);
            let row = (Some(account), whose, apart(account));
            Self::account_row(number, agent, row, (on, usage), None, cx).children(pause)
        }));
        let add = button("account-add", tr("Add account"), false, cx)
            .id(("account-add", at))
            .debug_selector(move || format!("account-add-{agent}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_account_form(agent, None, window, cx);
            }));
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
                            .child(trf("{} accounts", &[title])),
                    )
                    .child(add),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .children(rows),
            )
            .children(self.switching_choice(at, agent, cx))
    }

    /// "Pause" or "Resume" on the row of an account, while accounts are switched automatically.
    fn pause_word(
        &self,
        at: usize,
        agent: &'static str,
        name: &str,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.switches(agent) {
            return None;
        }
        let paused = self.paused(agent, name);
        let (said, hint) = if paused {
            ("Resume", "Resume automatic switching")
        } else {
            ("Pause", "Pause from automatic switching")
        };
        let name = name.to_owned();
        Some(
            word("account-pause", at, said)
                .tooltip(move |window, cx| Tooltip::new(tr(hint)).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.put_account(agent, Some(&name), &Edit::Pause(!paused), cx);
                })),
        )
    }

    /// One account of the list on the usage card.
    fn switch_row(
        &self,
        at: usize,
        provider: Provider,
        account: Option<&Account>,
        active: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let agent = provider.id();
        let muted = cx.theme().muted_foreground;
        let name = account.map(|account| account.name.as_str());
        let label = name.map_or_else(|| tr("System default").to_owned(), str::to_owned);
        let detail = match account {
            Some(account) if !account.directory.join(credential_file(agent)).exists() => {
                Some(tr("Needs sign-in").to_owned())
            }
            Some(account) => self.signed_in_as(agent, &account.directory),
            None => None,
        };
        let chosen = name.map(str::to_owned);
        div()
            .id(("account-switch", at))
            .debug_selector(move || format!("account-switch-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .px_1()
            .py_1()
            .rounded_md()
            .when(active, |row| row.bg(cx.theme().muted))
            .when(!active, |row| {
                row.cursor_pointer()
                    .hover(|row| row.bg(cx.theme().muted))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.choose_account(agent, chosen.as_deref(), window, cx) {
                            this.refresh_usage(provider, false, window, cx);
                        }
                    }))
            })
            .child(
                div()
                    .w_4()
                    .flex_none()
                    .children(active.then(|| Icon::new(IconName::Check).size_3p5())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(label))
                    .children(detail.map(|d| div().truncate().text_color(muted).child(d))),
            )
            .children(
                self.usage_summary(provider, name)
                    .map(|said| div().flex_none().child(said)),
            )
    }

    /// The accounts on the usage card, one of which new sessions use.
    pub(super) fn account_switcher(&self, provider: Provider, cx: &Context<Self>) -> Option<Div> {
        let agent = provider.id();
        if provider == Provider::Antigravity {
            return self.agy_switcher(cx);
        }
        Provider::of_accounts(agent)?;
        let muted = cx.theme().muted_foreground;
        let selected = self.selected_account(provider);
        let added: Vec<&Account> = self
            .agents
            .accounts
            .iter()
            .filter(|account| account.agent == agent)
            .collect();
        let heading = match self.rates.shown.percentage {
            Percentage::Used => tr("Used"),
            Percentage::Remaining => tr("Left"),
        };
        let rows: Vec<_> = std::iter::once(None)
            .chain(added.iter().copied().map(Some))
            .enumerate()
            .map(|(at, account)| {
                let active = account.map(|a| a.name.as_str()) == selected;
                self.switch_row(at, provider, account, active, cx)
            })
            .collect();
        let manage = if added.is_empty() {
            tr("Add another account…")
        } else {
            tr("Manage Accounts…")
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .when(!added.is_empty(), |list| {
                    list.child(
                        div()
                            .flex()
                            .justify_between()
                            .text_color(muted)
                            .child(tr("Accounts"))
                            .child(heading),
                    )
                    .children(rows)
                })
                .children(
                    self.settings
                        .accounts
                        .said
                        .clone()
                        .map(|said| div().text_color(cx.theme().danger).child(said)),
                )
                .child(
                    div()
                        .id("account-manage")
                        .debug_selector(|| "account-manage".to_owned())
                        .px_1()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|this| this.bg(cx.theme().muted))
                        .child(manage)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.rates.open = None;
                            this.open_settings_at(Section::Accounts, window, cx);
                        })),
                ),
        )
    }

    /// Whether the whole card of `agent` is what is sought.
    fn sought_all(agent: &str, sought: &str) -> bool {
        agent.contains(sought) || tr("Accounts").to_lowercase().contains(sought)
    }

    fn sought_account(&self, account: &Account, sought: &str) -> bool {
        account.name.to_lowercase().contains(sought)
            || self
                .signed_in_as(&account.agent, &account.directory)
                .is_some_and(|whose| whose.to_lowercase().contains(sought))
    }

    fn account_usage_line(&self, agent: &str, name: Option<&str>) -> Option<String> {
        let provider = Provider::of_accounts(agent)?;
        let said = self.usage_summary(provider, name)?;
        Some(match self.rates.shown.percentage {
            Percentage::Used => format!("{} {said}", tr("Used")),
            Percentage::Remaining => format!("{} {said}", tr("Left")),
        })
    }

    /// The system default, or one of the accounts.
    fn account_row(
        at: usize,
        agent: &'static str,
        (account, whose, apart): (Option<&Account>, Option<String>, bool),
        (used, usage): (bool, Option<String>),
        login: Option<&'static str>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let name = account.map_or_else(
            || tr("System default").to_owned(),
            |account| account.name.clone(),
        );
        let said = account.map_or_else(
            // The first row of a card tells more of it with `login`.
            || login.map_or_default(str::to_owned),
            |account| {
                if account.directory.join(credential_file(agent)).exists() {
                    account.directory.display().to_string()
                } else {
                    tr("Needs sign-in").to_owned()
                }
            },
        );
        let chosen = account.map(|a| a.name.clone());
        let whose = whose.map(|whose| {
            div()
                .debug_selector(move || format!("account-email-{at}"))
                .truncate()
                .text_color(muted)
                .child(whose)
        });
        let row = div()
            .id(("account-row", at))
            .debug_selector(move || format!("account-row-{at}"))
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(name)
                    .children(whose)
                    .child(div().truncate().text_color(muted).child(said))
                    .children(apart.then(|| {
                        div()
                            .debug_selector(move || format!("account-own-history-{at}"))
                            .text_color(muted)
                            .child(tr("Keeps its own history, which is not shared."))
                    }))
                    .children(usage.map(|usage| {
                        div()
                            .debug_selector(move || format!("account-usage-{at}"))
                            .child(usage)
                    })),
            )
            .child(if used {
                div()
                    .text_color(muted)
                    .child(tr("Active"))
                    .into_any_element()
            } else {
                word("account-use", at, "Use")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_account(agent, chosen.as_deref(), window, cx);
                    }))
                    .into_any_element()
            });
        row.when_some(account.cloned(), |row, account| {
            let (signed, renamed, removed) = (account.clone(), account.name.clone(), account);
            let dragged = Dragged {
                agent,
                name: renamed.clone(),
            };
            let target = renamed.clone();
            row.cursor_grab()
                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                .drag_over::<Dragged>(|row, _, _, cx| row.bg(cx.theme().muted))
                .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                    if dragged.agent == agent {
                        let name = Some(dragged.name.as_str());
                        this.put_account(agent, name, &Edit::Move(&target), cx);
                    }
                }))
                .child(word("account-sign-in", at, "Sign in").on_click(
                    cx.listener(move |this, _, window, cx| this.sign_in(&signed, window, cx)),
                ))
                .child(word("account-rename", at, "Rename").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.open_account_form(agent, Some(renamed.clone()), window, cx);
                    },
                )))
                .child(word("account-remove", at, "Remove").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_to_remove_account(removed.clone(), window, cx);
                    },
                )))
        })
    }
}

#[cfg(test)]
mod stuck_tests {
    use std::collections::BTreeSet;

    use super::Stuck;

    #[test]
    fn the_reason_for_not_switching_is_the_one_that_will_pass_first() {
        let all = [
            Stuck::SignedOut,
            Stuck::Paused,
            Stuck::Unchecked,
            Stuck::Spent,
        ];
        assert!(Stuck::reason(&all.into()).starts_with("All saved"));
        let paused = [Stuck::SignedOut, Stuck::Paused];
        assert!(Stuck::reason(&paused.into()).contains("paused"));
        assert!(Stuck::reason(&BTreeSet::new()).contains("another saved"));
    }
}

#[cfg(test)]
mod tests {
    use super::{Account, Config, Edit, directory_of, identity, identity_file, ours, store};
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use std::path::Path;

    #[test]
    fn the_login_of_the_cli_says_whether_it_is_kept() {
        use super::CliLogin;
        let kept = [Some("a@b.c".to_owned()), None];
        assert_eq!(CliLogin::of(false, Some("a@b.c"), &kept), CliLogin::Saved);
        assert_eq!(
            CliLogin::of(false, Some("x@b.c"), &kept),
            CliLogin::NotSaved
        );
        assert_eq!(CliLogin::of(false, None, &kept), CliLogin::Untold);
        assert_eq!(CliLogin::of(false, None, &[]), CliLogin::NotSaved);
        assert_eq!(CliLogin::of(true, None, &kept), CliLogin::SignedOut);
    }

    #[test]
    fn the_first_account_that_is_ready_is_switched_to() {
        use super::{Candidate, next_account};
        let told = |name: &str| match name {
            "spent" => Candidate::Unusable,
            "unasked" => Candidate::Unknown,
            _ => Candidate::Ready,
        };
        assert_eq!(next_account(&["spent", "b", "c"], told), Some("b"));
        assert_eq!(next_account(&["unasked", "b"], told), None);
        assert_eq!(next_account(&["spent"], told), None);
    }

    #[test]
    fn a_paused_account_stays_paused_under_its_new_name_and_is_forgotten_with_it() {
        let file =
            std::env::temp_dir().join(format!("orcxide-account-pause-{}.toml", std::process::id()));
        std::fs::write(
            &file,
            "[[agents.accounts]]\nagent = \"claude\"\nname = \"a\"\ndirectory = \"/a\"\n",
        )
        .expect("written");
        let paused = || {
            let config = Config::load_from(Some(&file), Path::new("/nonexistent")).expect("loaded");
            config.agents.paused_accounts
        };
        store(&file, "claude", Some("a"), &Edit::Pause(true)).expect("paused");
        assert_eq!(paused(), ["claude:a"]);
        store(&file, "claude", Some("a"), &Edit::Rename("b")).expect("renamed");
        assert_eq!(paused(), ["claude:b"]);
        store(&file, "claude", Some("b"), &Edit::Remove).expect("removed");
        assert_eq!(paused(), Vec::<String>::new());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn an_account_moves_to_the_place_of_another_of_its_agent() {
        let file =
            std::env::temp_dir().join(format!("orcxide-account-order-{}.toml", std::process::id()));
        std::fs::write(
            &file,
            "# mine\n[[agents.accounts]]\nagent = \"claude\"\nname = \"a\"\ndirectory = \"/a\"\n\n[[agents.accounts]]\nagent = \"codex\"\nname = \"x\"\ndirectory = \"/x\"\n\n[[agents.accounts]]\nagent = \"claude\"\nname = \"b\"\ndirectory = \"/b\"\n",
        )
        .expect("write");
        store(&file, "claude", Some("b"), &Edit::Move("a")).expect("moved");
        let text = std::fs::read_to_string(&file).expect("read");
        let config = Config::parse(&text).expect("config");
        let names: Vec<&str> = config
            .agents
            .accounts
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(names, ["b", "a", "x"], "{text}");
        assert!(text.contains("# mine"), "{text}");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_sign_in_says_whose_it_is() {
        let claude =
            r#"{"oauthAccount":{"emailAddress":"a@example.test","organizationName":"Acme"}}"#;
        assert_eq!(
            identity("claude", claude).as_deref(),
            Some("a@example.test (Acme)")
        );
        let claims = URL_SAFE_NO_PAD.encode(r#"{"email":"b@example.test"}"#);
        let codex = format!(r#"{{"tokens":{{"id_token":"h.{claims}.s"}}}}"#);
        assert_eq!(identity("codex", &codex).as_deref(), Some("b@example.test"));
        for nothing in ["", "{}", r#"{"tokens":{"id_token":"x"}}"#] {
            assert_eq!(identity("codex", nothing), None);
            assert_eq!(identity("claude", nothing), None);
        }
        let usual = Path::new("/nowhere/.claude");
        assert_eq!(
            identity_file("claude", usual),
            Path::new("/nowhere/.claude.json")
        );
        let given = Path::new("/accounts/claude/work");
        assert_eq!(identity_file("claude", given), given.join(".claude.json"));
    }

    #[test]
    fn a_name_cannot_lead_elsewhere_and_only_our_directories_are_deleted() {
        let home = Path::new("/data/accounts");
        assert!(directory_of(home, "claude", "me@work").is_ok());
        for wrong in ["", "..", ".hidden", "a/b", "a\nb"] {
            assert!(directory_of(home, "claude", wrong).is_err(), "{wrong:?}");
        }
        let account = |directory: &str| Account {
            agent: "claude".to_owned(),
            name: "work".to_owned(),
            directory: directory.into(),
        };
        assert!(ours(Some(home), &account("/data/accounts/claude/work")));
        for elsewhere in [
            "/data/accounts/claude",
            "/data/accounts/codex/work",
            "/home/me/.claude",
        ] {
            assert!(!ours(Some(home), &account(elsewhere)), "{elsewhere}");
        }
        assert!(!ours(None, &account("/data/accounts/claude/work")));
    }

    #[test]
    fn the_choice_follows_the_account_and_the_rest_of_the_file_stays() {
        let root = std::env::temp_dir().join(format!("orcxide-accountsui-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let file = root.join("config.toml");
        std::fs::write(&file, "# mine\nautosave = true\n").expect("write");
        let account = Account {
            agent: "claude".to_owned(),
            name: "work".to_owned(),
            directory: "/accounts/work".into(),
        };
        let chosen = || {
            let text = std::fs::read_to_string(&file).expect("read");
            assert!(text.contains("# mine"), "{text}");
            Config::parse(&text).expect("valid").agents.selected
        };
        store(&file, "claude", None, &Edit::Add(&account)).expect("add");
        assert!(chosen().is_empty());
        store(&file, "claude", Some("work"), &Edit::Select).expect("select");
        store(&file, "claude", Some("work"), &Edit::Rename("job")).expect("rename");
        assert_eq!(chosen().get("claude").map(String::as_str), Some("job"));
        store(&file, "claude", Some("job"), &Edit::Remove).expect("remove");
        assert!(chosen().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
