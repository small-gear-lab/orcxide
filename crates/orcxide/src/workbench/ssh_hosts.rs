// The form of a host, its operations and the wording follow Orca (https://github.com/stablyai/orca), commit
// 5958ef38f8c1:
//   src/renderer/src/components/settings/ssh/targets/SshTargetForm.tsx
//   src/renderer/src/components/settings/ssh/targets/SshTargetDestructiveActions.tsx
//   src/renderer/src/components/ssh-host-form/SshHostAdvancedFields.tsx
//   src/renderer/src/components/sidebar/host-admission/ssh/AddRemoteHostSshConfigPicker.tsx
//   src/renderer/src/components/sidebar/project-admission/dialog/AddRepoRemoteStep.tsx
// and, for the hosts that were removed, at commit 219953a35ee6:
//   src/renderer/src/components/settings/ssh/targets/SshRestoreRemovedHostsDialog.tsx
//   src/main/ssh/targets/removed-ssh-target-tombstone-retention.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Adding, changing and removing SSH hosts and the repositories on them, in the window.
//!
//! They are written into the configuration of the user, and the rest of the file is left as it is. Nothing is
//! written on a host, and `~/.ssh/config` is only read.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::ssh_hosts;
use serde::Serialize;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::dialog::button;
use super::settings::{managed, read_document, save_document};
use super::sidebar::small;
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::remotes::{Remote, clean, quoted};
use crate::ssh_target::{Draft, Part, SshTarget};

const HOSTS: &str = "ssh_hosts";
const PROJECTS: &str = "remotes";
const REMOVED: &str = "removed_ssh_hosts";
/// The most removed names that are remembered, as in Orca.
const REMEMBERED: usize = 50;

/// A test of a connection: its number and, once it is done, what came of it.
type Tested = (u64, Option<Result<(), String>>);

/// What is typed into the dialog that is open.
pub(super) enum HostForm {
    /// The connections of the hosts.
    Connections {
        focus: FocusHandle,
        /// The added hosts that are picked to be removed.
        picked: BTreeSet<String>,
        /// The host that was clicked last, where a range starts.
        anchor: Option<String>,
    },
    /// What the relay of a host keeps.
    Left {
        host: String,
        /// Nothing while the host is asked.
        found: Option<Result<Vec<orcxide_daemon::relay::Left>, String>>,
        /// Tells the answer to this question from that to an earlier one.
        ticket: u64,
        focus: FocusHandle,
    },
    Host {
        /// The label of the host that is changed; a new one without.
        editing: Option<String>,
        fields: Vec<(Part, Entity<InputState>, Subscription)>,
        /// The switches that are off.
        switches: Switches,
        /// The names of `~/.ssh/config`, to fill the form with.
        configured: Vec<String>,
        /// Of those, the ones whose host was removed and is not back.
        removed: Vec<String>,
        /// The test that was asked last, and what it said once it did.
        tested: Option<(u64, Option<Result<(), String>>)>,
        error: Option<String>,
    },
    Worktree {
        remote: Remote,
        name: Entity<InputState>,
        /// The branch or commit to start from; the default branch when empty.
        start: Entity<InputState>,
        choices: Box<environment::HostChoices>,
        /// The task, issue or review that it is made for.
        item: Option<Box<items::ForHost>>,
        /// Set while the host works on it.
        waiting: Option<u64>,
        error: Option<String>,
        _events: [Subscription; 2],
    },
    Project {
        host: String,
        path: Entity<InputState>,
        /// Set while the project is to be cloned; `path` is then the folder to clone into.
        clone: Option<clone::Fields>,
        browse: Option<browse::Browse>,
        /// Set while the host is asked about the path.
        waiting: Option<u64>,
        error: Option<String>,
        _events: Subscription,
    },
}

/// The name of a field, and what stands in it while it is empty.
fn words(part: Part) -> (&'static str, &'static str) {
    match part {
        Part::Label => (tr("Label"), tr("My server")),
        Part::Host => (
            tr("Host or alias *"),
            tr("server, deploy@server:2222, ssh://server"),
        ),
        Part::Username => (tr("Username"), tr("deploy")),
        Part::Port => (tr("Port"), "22"),
        Part::IdentityFile => (
            tr("Identity file"),
            tr("~/.ssh/id_ed25519 (leave empty for SSH agent)"),
        ),
        Part::JumpHost => (tr("Jump Host"), tr("bastion.example.com")),
        Part::ProxyCommand => (
            tr("Proxy Command"),
            tr("e.g. cloudflared access ssh --hostname %h"),
        ),
    }
}

/// The switches of the form of a host that are off.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Switches {
    no_connection_reuse: bool,
    no_reconnect_on_launch: bool,
}

const fn value_of(draft: &mut Draft, part: Part) -> &mut String {
    match part {
        Part::Label => &mut draft.label,
        Part::Host => &mut draft.host,
        Part::Port => &mut draft.port,
        Part::Username => &mut draft.username,
        Part::IdentityFile => &mut draft.identity_file,
        Part::JumpHost => &mut draft.jump_host,
        Part::ProxyCommand => &mut draft.proxy_command,
    }
}

/// The list `key` of the file, made when it is not there.
fn tables<'a>(document: &'a mut DocumentMut, key: &str) -> Result<&'a mut ArrayOfTables, String> {
    let item = document
        .as_table_mut()
        .entry(key)
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()));
    // Written in one line, it is turned into tables.
    if item.is_array() {
        match std::mem::take(item).into_array_of_tables() {
            Ok(tables) => *item = Item::ArrayOfTables(tables),
            Err(other) => *item = other,
        }
    }
    item.as_array_of_tables_mut()
        .ok_or_else(|| trf("{} is not a list", &[key]))
}

fn table_of(value: &impl Serialize) -> Result<Table, String> {
    let text = toml::to_string(value).map_err(|error| error.to_string())?;
    let document: DocumentMut = text.parse().map_err(|error| format!("{error}"))?;
    Ok(document.as_table().clone())
}

fn text<'a>(table: &'a Table, key: &str) -> Option<&'a str> {
    table.get(key).and_then(Item::as_str)
}

fn is_project(table: &Table, remote: &Remote) -> bool {
    text(table, "host") == Some(remote.host.as_str())
        && text(table, "repository").map(Path::new) == Some(&remote.repository)
}

/// Take the entries out of the list `key` that `gone` says.
fn drop_entries(
    document: &mut DocumentMut,
    key: &str,
    gone: impl Fn(&Table) -> bool,
) -> Result<(), String> {
    let list = tables(document, key)?;
    list.retain(|table| !gone(table));
    if list.is_empty() {
        document.remove(key);
    }
    Ok(())
}

/// Put `target` into the file, in place of the one labelled `editing`, whose repositories follow a new label.
fn put_host(
    document: &mut DocumentMut,
    editing: Option<&str>,
    target: &SshTarget,
) -> Result<(), String> {
    let new = table_of(target)?;
    // A host that is added again is not a removed one any more.
    note_removed(document, &[], &[&target.label, &target.host]);
    let list = tables(document, HOSTS)?;
    let found = editing.and_then(|label| {
        list.iter()
            .position(|table| text(table, "label") == Some(label))
    });
    match found.and_then(|at| list.get_mut(at)) {
        Some(table) => {
            let mut new = new;
            *new.decor_mut() = table.decor().clone();
            new.set_position(table.position());
            *table = new;
        }
        None => list.push(new),
    }
    if let Some(old) = editing.filter(|old| *old != target.label)
        && document.contains_key(PROJECTS)
    {
        for table in tables(document, PROJECTS)?.iter_mut() {
            if text(table, "host") == Some(old) {
                table["host"] = toml_edit::value(target.label.as_str());
            }
        }
    }
    Ok(())
}

/// Remember the names of `gone` as removed, and no longer those of `back`.
fn note_removed(document: &mut DocumentMut, gone: &[&str], back: &[&str]) {
    let listed = document.get(REMOVED).and_then(Item::as_array);
    let listed = listed
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str());
    let mut names: Vec<String> = listed
        .filter(|name| !back.contains(name) && !gone.contains(name))
        .map(str::to_owned)
        .collect();
    for name in gone {
        if !names.iter().any(|other| other == name) {
            names.push((*name).to_owned());
        }
    }
    let over = names.len().saturating_sub(REMEMBERED);
    names.drain(..over);
    if names.is_empty() {
        document.remove(REMOVED);
    } else {
        let names: toml_edit::Array = names.into_iter().collect();
        document[REMOVED] = toml_edit::value(names);
    }
}

/// The terminals of a host that are about to be closed, in this window and in the others.
pub(in crate::workbench) struct Going {
    own: Vec<crate::layout::Id>,
    others: Vec<(super::windows::Other, Vec<crate::layout::Id>)>,
    sessions: Vec<(crate::remotes::Reach, String)>,
}

impl Workbench {
    /// Open the form of a host: an empty one, or that of the host labelled `editing`.
    pub(super) fn ask_host(
        &mut self,
        editing: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = editing.and_then(|label| self.hosts.targets.iter().find(|t| t.label == label));
        let mut draft = target.map_or_else(Draft::new, Draft::of);
        let fields: Vec<_> = Part::ALL
            .into_iter()
            .map(|part| {
                let value = value_of(&mut draft, part).clone();
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(words(part).1)
                        .default_value(value)
                });
                let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.save_host(window, cx);
                    }
                });
                (part, input, events)
            })
            .collect();
        let home = self.ssh_home.as_deref().filter(|_| editing.is_none());
        let configured = home.map_or_else(Vec::new, ssh_hosts);
        let removed = self.removed_among(&configured);
        self.hosts.form = Some(HostForm::Host {
            tested: None,
            editing: target.map(|t| t.label.clone()),
            switches: Switches {
                no_connection_reuse: draft.no_connection_reuse,
                no_reconnect_on_launch: draft.no_reconnect_on_launch,
            },
            fields,
            configured,
            removed,
            error: None,
        });
        self.focus_host_form(window, cx);
        cx.notify();
    }

    /// Ask for the path of a repository on the host labelled `host`.
    pub(super) fn ask_host_project(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = cx.new(|cx| InputState::new(window, cx).placeholder(tr("/home/user/project")));
        let events = cx.subscribe_in(&path, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.add_host_project(window, cx);
            }
        });
        self.hosts.form = Some(HostForm::Project {
            clone: None,
            browse: None,
            host: host.to_owned(),
            path,
            waiting: None,
            error: None,
            _events: events,
        });
        self.focus_host_form(window, cx);
        cx.notify();
    }

    /// Give the keys to the dialog of a host, when there is one.
    pub(super) fn focus_host_form(&self, window: &mut Window, cx: &mut App) -> bool {
        let input = match &self.hosts.form {
            // The host is what a new one needs.
            Some(HostForm::Host { fields, .. }) => fields
                .iter()
                .find(|(part, ..)| *part == Part::Host)
                .map(|(_, input, _)| input),
            Some(HostForm::Project { path, .. }) => Some(path),
            Some(HostForm::Worktree { name, .. }) => Some(name),
            Some(HostForm::Left { focus, .. } | HostForm::Connections { focus, .. }) => {
                focus.focus(window, cx);
                return true;
            }
            None => None,
        };
        let Some(input) = input.cloned() else {
            return false;
        };
        input.update(cx, |input, cx| input.focus(window, cx));
        true
    }

    pub(super) fn close_host_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hosts.form = None;
        // A preset that was made or edited there goes with its dialog.
        self.sidebar.preset = None;
        self.focus_active(window, cx);
    }

    /// Fill the form with a host of `~/.ssh/config`.
    fn take_configured(&self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(HostForm::Host { fields, .. }) = &self.hosts.form else {
            return;
        };
        for (part, input, _) in fields {
            if matches!(part, Part::Label | Part::Host) {
                input.update(cx, |input, cx| input.set_value(name.to_owned(), window, cx));
            }
        }
    }

    /// The names of `configured` whose host was removed and is not there again.
    fn removed_among(&self, configured: &[String]) -> Vec<String> {
        let Some(files) = self.settings.files.as_ref() else {
            return Vec::new();
        };
        let config = Config::load_from(Some(&files.user), &files.managed);
        let removed = config.map(|config| config.removed_ssh_hosts);
        let removed = removed.unwrap_or_default();
        (self.new_configured(configured, &[]).into_iter())
            .map(|target| target.label)
            .filter(|name| removed.contains(name))
            .collect()
    }

    /// The names of `~/.ssh/config` that are not hosts yet, as hosts; without those of `but`.
    fn new_configured(&self, configured: &[String], but: &[String]) -> Vec<SshTarget> {
        let mut new: Vec<SshTarget> = Vec::new();
        for name in configured.iter().filter(|name| !but.contains(name)) {
            let mut draft = Draft::new();
            draft.label.clone_from(name);
            draft.host.clone_from(name);
            let Ok(target) = draft.target() else {
                continue;
            };
            let mut known = self.hosts.targets.iter().chain(&new);
            if !known.any(|other| other.label == target.label || other.same_endpoint(&target)) {
                new.push(target);
            }
        }
        new
    }

    /// Add every one of them at once, as "Add all" of the list of `~/.ssh/config` of Orca does.
    fn add_configured(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(HostForm::Host {
            configured,
            removed,
            ..
        }) = &self.hosts.form
        else {
            return;
        };
        let new = self.new_configured(configured, removed);
        self.add_hosts(&new, window, cx);
    }

    /// Ask before the hosts that were removed are added again, naming them.
    fn ask_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(HostForm::Host { removed, .. }) = &self.hosts.form else {
            return;
        };
        let removed = removed.clone();
        let count = removed.len().to_string();
        let mut lines = vec![Line::Text(
            tr("Restore removed ~/.ssh/config hosts in Settings and all host pickers.").to_owned(),
        )];
        lines.extend(removed.iter().cloned().map(Line::Text));
        let restore = Choice::new("restore", "Restore", false, move |this, window, cx| {
            let new = this.new_configured(&removed, &[]);
            this.add_hosts(&new, window, cx);
        });
        let ticket = self.next_id();
        let title = trf("Restore {} removed hosts?", &[&count]);
        let asked = Confirmation::new(title, lines, vec![restore], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Add `new` and put the dialog away.
    fn add_hosts(&mut self, new: &[SshTarget], window: &mut Window, cx: &mut Context<Self>) {
        let added = self.change_hosts(
            |document| {
                new.iter()
                    .try_for_each(|target| put_host(document, None, target))
            },
            window,
            cx,
        );
        match added {
            Ok(()) => self.close_host_form(window, cx),
            Err(why) => {
                if let Some(HostForm::Host { error, .. }) = &mut self.hosts.form {
                    *error = Some(why);
                    cx.notify();
                }
            }
        }
    }

    /// Change the hosts in the file of the user, and take what it says then.
    fn change_hosts(
        &mut self,
        change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let files = self
            .settings
            .files
            .clone()
            .ok_or_else(|| tr("There is no settings file to write to").to_owned())?;
        if managed(&files.managed, HOSTS) || managed(&files.managed, PROJECTS) {
            return Err(tr("set by the administrator").to_owned());
        }
        let mut document = read_document(&files.user)?;
        change(&mut document)?;
        save_document(&files.user, &document)?;
        let config = Config::load_from(Some(&files.user), &files.managed)?;
        for other in self.other_windows(cx) {
            let (hosts, remotes) = (config.ssh_hosts.clone(), config.remotes.clone());
            cx.defer(move |cx| {
                other.workbench.update(cx, |this, cx| {
                    this.set_hosts(hosts, remotes);
                    cx.notify();
                });
            });
        }
        self.set_hosts(config.ssh_hosts, config.remotes);
        self.read_hosts(window, cx);
        cx.notify();
        Ok(())
    }

    /// The host that the form describes.
    fn typed_host(&self, cx: &App) -> Result<SshTarget, String> {
        let Some(HostForm::Host {
            fields, switches, ..
        }) = &self.hosts.form
        else {
            return Err(String::new());
        };
        let mut draft = Draft::new();
        draft.no_connection_reuse = switches.no_connection_reuse;
        draft.no_reconnect_on_launch = switches.no_reconnect_on_launch;
        for (part, input, _) in fields {
            *value_of(&mut draft, *part) = input.read(cx).value().to_string();
        }
        draft.target().map_err(|(_, why)| why)
    }

    fn save_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(HostForm::Host { editing, .. }) = &self.hosts.form else {
            return;
        };
        let editing = editing.clone();
        let typed = self.typed_host(cx);
        let saved = typed.and_then(|target| {
            let taken = self.hosts.targets.iter().any(|other| {
                Some(&other.label) != editing.as_ref()
                    && (other.label == target.label || other.same_endpoint(&target))
            });
            if taken {
                return Err(tr("That SSH host is already in orcxide.").to_owned());
            }
            let renamed = (editing.clone(), target.label.clone());
            self.change_hosts(
                |document| put_host(document, editing.as_deref(), &target),
                window,
                cx,
            )?;
            // Terminals that are open on it stay with it, in whichever window they are.
            if let (Some(old), new) = renamed {
                self.rename_host_of_tabs(&old, &new);
                for other in self.other_windows(cx) {
                    let (old, new) = (old.clone(), new.clone());
                    cx.defer(move |cx| {
                        other.workbench.update(cx, |this, cx| {
                            this.rename_host_of_tabs(&old, &new);
                            cx.notify();
                        });
                    });
                }
            }
            Ok(())
        });
        match saved {
            Ok(()) => self.close_host_form(window, cx),
            Err(why) => {
                if let Some(HostForm::Host { error, .. }) = &mut self.hosts.form {
                    *error = Some(why);
                }
                cx.notify();
            }
        }
    }

    fn project_failed(&mut self, why: String, cx: &mut Context<Self>) {
        if let Some(
            HostForm::Project { error, waiting, .. } | HostForm::Worktree { error, waiting, .. },
        ) = &mut self.hosts.form
        {
            *error = Some(why);
            *waiting = None;
        }
        cx.notify();
    }

    /// Ask the host whether the typed path is in a repository, and list it then.
    fn add_host_project(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(HostForm::Project { clone: Some(_), .. }) = &self.hosts.form {
            self.clone_on_host(window, cx);
            return;
        }
        let ticket = self.next_id();
        let Some(HostForm::Project {
            host,
            path,
            waiting: waiting @ None,
            error,
            ..
        }) = &mut self.hosts.form
        else {
            return;
        };
        let host = host.clone();
        let typed = PathBuf::from(path.read(cx).value().trim());
        let asked = Remote {
            host: host.clone(),
            repository: typed.clone(),
            forward: Vec::new(),
        };
        if let Err(why) = asked.check() {
            *error = Some(why);
            cx.notify();
            return;
        }
        *error = None;
        *waiting = Some(ticket);
        cx.notify();
        let Some(ssh) = self.ssh() else {
            self.project_failed(tr("ssh is not installed").to_owned(), cx);
            return;
        };
        let reach = self.reach(&host);
        let command = format!(
            "git -C {} rev-parse --show-toplevel",
            quoted(&typed.to_string_lossy())
        );
        let looking = cx.background_spawn(async move { reach.run(&ssh, &command) });
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Cancelled, or another dialog by now.
                let still = matches!(
                    &this.hosts.form,
                    Some(HostForm::Project { waiting, .. }) if *waiting == Some(ticket)
                );
                if !still {
                    return;
                }
                let added = found.and_then(|said| {
                    let top = String::from_utf8(said)
                        .map_err(|_| tr("The path is not UTF-8").to_owned())?;
                    let top = top.strip_suffix('\n').unwrap_or(&top);
                    this.list_remote(&host, top.into(), window, cx)
                });
                match added {
                    Ok(()) => this.close_host_form(window, cx),
                    Err(why) => this.project_failed(why, cx),
                }
            });
        })
        .detach();
    }

    /// Add the repository at `path` on the host labelled `host` to the projects.
    fn list_remote(
        &mut self,
        host: &str,
        path: PathBuf,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let remote = Remote {
            host: host.to_owned(),
            repository: path,
            forward: Vec::new(),
        };
        remote.check()?;
        let listed = self
            .remotes
            .iter()
            .any(|r| r.host == remote.host && r.repository == remote.repository);
        if listed {
            return Err(tr("That project is already listed").to_owned());
        }
        let entry = table_of(&remote)?;
        self.change_hosts(
            |document| {
                tables(document, PROJECTS)?.push(entry);
                Ok(())
            },
            window,
            cx,
        )
    }

    /// The terminals that are on the host labelled `host`, or in one workspace of it, and the names of their tabs.
    fn terminals_on(
        &self,
        host: &str,
        directory: Option<&Path>,
        cx: &App,
    ) -> (Vec<crate::layout::Id>, Vec<String>) {
        let mut panes = Vec::new();
        let mut names = Vec::new();
        for workspace in &self.workspaces {
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let there = tab.host.as_ref().is_some_and(|place| {
                    place.host == host
                        && directory.is_none_or(|d| place.directory.as_deref() == Some(d))
                });
                if !there {
                    continue;
                }
                let title = self.tab_title(tab, index, cx);
                let of_tab = tab.layout.panes();
                names.extend(of_tab.iter().map(|_| title.clone()));
                panes.extend(of_tab);
            }
        }
        (panes, names)
    }

    fn rename_host_of_tabs(&mut self, old: &str, new: &str) {
        let tabs = self.workspaces.iter_mut().flat_map(|w| &mut w.tabs);
        for place in tabs.filter_map(|tab| tab.host.as_mut()) {
            if place.host == old {
                new.clone_into(&mut place.host);
            }
        }
    }

    /// The names of the terminals of [`Self::terminals_on`] in this window and in the others.
    pub(in crate::workbench) fn terminals_anywhere_on(
        &self,
        host: &str,
        directory: Option<&Path>,
        cx: &App,
    ) -> Vec<String> {
        let (_, mut names) = self.terminals_on(host, directory, cx);
        for other in self.other_windows(cx) {
            let there = other.workbench.read(cx);
            names.extend(there.terminals_on(host, directory, cx).1);
        }
        names
    }

    /// The terminals of [`Self::terminals_on`] of every window, to be ended and closed once what names them is gone:
    /// their sessions on the host are found while the host is still known.
    pub(in crate::workbench) fn going_on_host(
        &self,
        host: &str,
        directory: Option<&Path>,
        cx: &App,
    ) -> Going {
        let own = self.terminals_on(host, directory, cx).0;
        let mut sessions = self.sessions_in(&own);
        let mut others = Vec::new();
        for other in self.other_windows(cx) {
            let there = other.workbench.read(cx);
            let panes = there.terminals_on(host, directory, cx).0;
            if panes.is_empty() {
                continue;
            }
            sessions.extend(there.sessions_in(&panes));
            others.push((other, panes));
        }
        Going {
            own,
            others,
            sessions,
        }
    }

    pub(in crate::workbench) fn close_going(
        &mut self,
        going: Going,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_sessions(going.sessions);
        for (other, panes) in going.others {
            cx.defer(move |cx| {
                let _ = other.window.update(cx, |_, window, cx| {
                    other.workbench.update(cx, |this, cx| {
                        this.close_terminals(panes, window, cx);
                    });
                });
            });
        }
        self.close_terminals(going.own, window, cx);
    }

    /// Close the terminals of what was removed.
    fn close_terminals(
        &mut self,
        panes: Vec<crate::layout::Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for pane in panes {
            self.close_pane(pane, window, cx);
        }
    }

    /// Ask before a host is removed, naming what goes with it.
    pub(super) fn ask_host_removal(
        &mut self,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let projects: Vec<String> = self
            .remotes
            .iter()
            .filter(|r| r.host == label)
            .map(|r| r.repository.display().to_string())
            .collect();
        let terminals = self.terminals_anywhere_on(label, None, cx);
        let mut lines = vec![
            Line::Text(label.to_owned()),
            Line::Text(
                tr("This will remove the target and end any active remote terminals.").to_owned(),
            ),
        ];
        lines.extend(listed("Projects that leave the list: {}", &projects));
        lines.extend(listed(
            "Terminals and agents that will be closed: {}",
            &terminals,
        ));
        lines.push(Line::Text(
            tr("Files on the host and ~/.ssh/config stay as they are.").to_owned(),
        ));
        let label = label.to_owned();
        let remove = Choice::new("remove", "Remove", true, move |this, window, cx| {
            this.remove_host(&label, window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Remove SSH target").to_owned();
        let asked = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn remove_host(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        // While the host is still known.
        let going = self.going_on_host(label, None, cx);
        let named = self.hosts.targets.iter().find(|host| host.label == label);
        let host = named.map(|target| target.host.clone());
        // Only a name of `~/.ssh/config` can come back with "Add all".
        let mut configured = self.ssh_home.as_deref().map_or_else(Vec::new, ssh_hosts);
        configured.retain(|name| name == label || host.as_ref() == Some(name));
        let removed = self.change_hosts(
            |document| {
                let gone: Vec<&str> = configured.iter().map(String::as_str).collect();
                note_removed(document, &gone, &[]);
                drop_entries(document, HOSTS, |table| text(table, "label") == Some(label))?;
                drop_entries(document, PROJECTS, |table| {
                    text(table, "host") == Some(label)
                })
            },
            window,
            cx,
        );
        if let Err(why) = removed {
            self.sidebar.report(why);
            return;
        }
        self.close_going(going, window, cx);
        self.forget_browser_of(label, window, cx);
    }

    /// Ask before a repository of a host leaves the list.
    fn ask_project_removal(&mut self, remote: Remote, window: &mut Window, cx: &mut Context<Self>) {
        let name = remote.repository.display().to_string();
        let lines = vec![
            Line::Text(format!("{} · {name}", remote.host)),
            Line::Text(tr("It leaves the list. Its files on the host stay.").to_owned()),
        ];
        let forget = Choice::new("remove", "Remove", true, move |this, window, cx| {
            let removed = this.change_hosts(
                |document| drop_entries(document, PROJECTS, |table| is_project(table, &remote)),
                window,
                cx,
            );
            if let Err(why) = removed {
                this.sidebar.report(why);
            }
        });
        let ticket = self.next_id();
        let title = tr("Remove Project").to_owned();
        let asked = Confirmation::new(title, lines, vec![forget], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    pub(super) fn hosts_heading(cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_4()
            .pt_2()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("SSH hosts")),
            )
            .child(
                small("add-host", IconName::Plus)
                    .debug_selector(|| "add-host".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.ask_host(None, window, cx))),
            )
            .into_any_element()
    }

    /// A host that was added: a right click changes or removes it.
    pub(super) fn host_row(number: usize, target: &SshTarget, cx: &Context<Self>) -> AnyElement {
        let workbench = cx.weak_entity();
        let label = target.label.clone();
        let (added, removed) = (label.clone(), label.clone());
        div()
            .id(("host", number))
            .debug_selector(move || format!("host-{number}"))
            .flex()
            .items_center()
            .gap_1()
            .mx_2()
            .px_2()
            .py_1()
            .rounded_lg()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(div().flex_1().truncate().child(target.label.clone()))
            .child(Self::left_button(
                number,
                "host-terminals",
                target.label.clone(),
                cx,
            ))
            .child(
                small(("host-project", number), IconName::Plus)
                    .debug_selector(move || format!("host-project-{number}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_host_project(&added, window, cx);
                    })),
            )
            .child(
                small(("host-remove", number), IconName::X)
                    .debug_selector(move || format!("host-remove-{number}"))
                    .text_color(cx.theme().muted_foreground)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_host_removal(&removed, window, cx);
                    })),
            )
            .context_menu(move |menu, _, _| {
                let entry = |name: &'static str,
                             run: fn(&mut Self, &str, &mut Window, &mut Context<Self>)| {
                    let (workbench, label) = (workbench.clone(), label.clone());
                    PopupMenuItem::new(tr(name)).on_click(move |_, window, cx| {
                        // The window may be gone by then.
                        let _ = workbench.update(cx, |this, cx| run(this, &label, window, cx));
                    })
                };
                menu.item(entry("Connect", |this, label, window, cx| {
                    this.connect_host(label, window, cx);
                }))
                .item(entry("Disconnect", |this, label, window, cx| {
                    this.ask_disconnect_host(label, window, cx);
                }))
                .separator()
                .item(entry("Open project on SSH host", Self::ask_host_project))
                .item(entry("Edit…", |this, label, window, cx| {
                    this.ask_host(Some(label), window, cx);
                }))
                .separator()
                .item(entry("Remove…", Self::ask_host_removal))
            })
            .into_any_element()
    }

    /// The heading of a repository on a host.
    pub(super) fn host_project_row(
        number: usize,
        remote: &Remote,
        cx: &Context<Self>,
    ) -> AnyElement {
        let name = remote.repository.file_name().unwrap_or_default();
        let (gone, added) = (remote.clone(), remote.clone());
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .pt_2()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(format!("{} · {}", name.to_string_lossy(), remote.host)),
            )
            .child(Self::left_button(
                number,
                "host-project-terminals",
                remote.host.clone(),
                cx,
            ))
            .child(
                small(("host-worktree-add", number), IconName::Plus)
                    .debug_selector(move || format!("host-worktree-add-{number}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_host_worktree(added.clone(), window, cx);
                    })),
            )
            .child(
                small(("host-project-remove", number), IconName::X)
                    .debug_selector(move || format!("host-project-remove-{number}"))
                    .text_color(cx.theme().muted_foreground)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_project_removal(gone.clone(), window, cx);
                    })),
            )
            .into_any_element()
    }

    /// The title of the dialog of a host, and its content.
    pub(super) fn host_form_view(&self, cx: &Context<Self>) -> Option<(&'static str, AnyElement)> {
        Some(match self.hosts.form.as_ref()? {
            HostForm::Connections { focus, picked, .. } => self.connections_view(focus, picked, cx),
            HostForm::Left {
                host, found, focus, ..
            } => Self::left_view(host, found.as_ref(), focus, cx),
            HostForm::Host {
                editing,
                switches,
                fields,
                configured,
                removed,
                tested,
                error,
            } => {
                let title = if editing.is_some() {
                    tr("Edit SSH host")
                } else {
                    tr("Add SSH host")
                };
                let content = self.host_fields(
                    editing.is_some(),
                    *switches,
                    fields,
                    (configured, removed),
                    (tested.as_ref(), error.as_ref()),
                    cx,
                );
                (title, content)
            }
            HostForm::Worktree {
                remote,
                name,
                start,
                choices,
                item,
                waiting,
                error,
                ..
            } => {
                let creating = waiting.is_some();
                let fields = (remote, name, start);
                let item = item.as_deref();
                let content =
                    self.host_worktree_form(fields, choices, item, creating, error.as_ref(), cx);
                (tr("Create a workspace"), content)
            }
            HostForm::Project {
                host,
                path,
                clone,
                browse,
                waiting,
                error,
                ..
            } => {
                if let Some(fields) = clone {
                    let place = (host.as_str(), path, browse.as_ref());
                    let cloning = waiting.is_some();
                    let content = Self::host_clone_form(place, fields, cloning, error.as_ref(), cx);
                    return Some((tr("Open project on SSH host"), content));
                }
                let label = if waiting.is_some() {
                    tr("Adding...")
                } else {
                    tr("Add SSH project")
                };
                let confirm = button("confirm", label, true, cx)
                    .debug_selector(|| "host-project-save".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.add_host_project(window, cx);
                    }));
                let open = button("browse", tr("Browse remote filesystem"), false, cx)
                    .debug_selector(|| "host-browse".to_owned())
                    .on_click(cx.listener({
                        let path = path.clone();
                        move |this, _, window, cx| {
                            let typed = path.read(cx).value().trim().to_owned();
                            this.browse_host(&typed, window, cx);
                        }
                    }));
                let mut content = vec![
                    dim(
                        tr("Enter the path to a Git repository on the SSH host."),
                        cx,
                    ),
                    div().font_weight(FontWeight::MEDIUM).child(host.clone()),
                    dim(tr("Host path"), cx),
                    div().child(Input::new(path)),
                    div()
                        .flex()
                        .gap_2()
                        .child(open)
                        .child(Self::clone_switch(true, cx)),
                ];
                content.extend(browse.as_ref().map(|browse| Self::browse_view(browse, cx)));
                let content = Self::host_dialog(content, error.as_ref(), confirm, cx);
                (tr("Open project on SSH host"), content)
            }
        })
    }

    /// The content of a dialog of a host, closed by Escape, with what went wrong and its buttons.
    /// The dialog of a new workspace of the repository `remote`.
    fn host_worktree_form(
        &self,
        (remote, name, start): (&Remote, &Entity<InputState>, &Entity<InputState>),
        choices: &environment::HostChoices,
        item: Option<&items::ForHost>,
        creating: bool,
        error: Option<&String>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = if creating {
            tr("Creating...")
        } else {
            tr("Create")
        };
        let confirm = button("confirm", label, true, cx)
            .debug_selector(|| "host-worktree-save".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                this.add_host_worktree(window, cx);
            }));
        let repository = clean(&remote.repository.display().to_string());
        let mut content = vec![
            dim_text(format!("{} · {repository}", remote.host), cx),
            div().children(self.run_on_of_remote(remote, cx)),
            div().children(item.map(|item| Self::host_item_line(item, cx))),
            div().child(Input::new(name)),
            dim(tr("Start from"), cx),
            div().child(Input::new(start)),
        ];
        content.extend(Self::host_base_choices(start, choices, cx));
        content.extend(Self::host_setup_section(choices, cx));
        content.push(self.host_sparse_section(choices, cx));
        Self::host_dialog(content, error, confirm, cx)
    }

    fn host_dialog(
        content: Vec<Div>,
        error: Option<&String>,
        confirm: Stateful<Div>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let cancel = button("cancel", tr("Cancel"), false, cx)
            .on_click(cx.listener(|this, _, window, cx| this.close_host_form(window, cx)));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_h_0()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_host_form(window, cx);
                }
            }))
            .children(content)
            .children(error.map(|error| div().text_color(cx.theme().danger).child(error.clone())))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .child(confirm),
            )
            .into_any_element()
    }

    fn host_fields(
        &self,
        editing: bool,
        switches: Switches,
        fields: &[(Part, Entity<InputState>, Subscription)],
        (configured, removed): (&[String], &[String]),
        (tested, error): (Option<&Tested>, Option<&String>),
        cx: &Context<Self>,
    ) -> AnyElement {
        let about = if editing {
            tr("Update connection details for this machine. Changes apply on next connect.")
        } else {
            tr("Add a persistent machine you can log into over SSH.")
        };
        let mut content = vec![dim(about, cx)];
        let unadded = self.new_configured(configured, removed).len();
        let removed = removed.len();
        if !configured.is_empty() {
            let names = configured.iter().enumerate().map(|(at, name)| {
                let taken = name.clone();
                button("configured", name.clone(), false, cx)
                    .id(("configured", at))
                    .debug_selector(move || format!("configured-{at}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.take_configured(&taken, window, cx);
                    }))
            });
            content.push(dim(tr("Choose from ~/.ssh/config"), cx));
            content.push(
                div().child(
                    div()
                        .id("configured-hosts")
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .max_h_24()
                        .overflow_y_scroll()
                        .children(names),
                ),
            );
            if unadded > 0 {
                let label = trf("Add all ({})", &[&unadded.to_string()]);
                content.push(
                    div().flex().child(
                        button("add-all-configured", label, false, cx)
                            .debug_selector(|| "add-all-configured".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_configured(window, cx);
                            })),
                    ),
                );
            }
            if removed > 0 {
                let label = trf("Restore removed hosts ({})…", &[&removed.to_string()]);
                content.push(
                    div().flex().child(
                        button("restore-removed-hosts", label, false, cx)
                            .debug_selector(|| "restore-removed-hosts".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask_restore(window, cx);
                            })),
                    ),
                );
            }
        }
        content.extend(fields.iter().map(|(part, input, _)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(120.)).flex_none().child(words(*part).0))
                .child(div().flex_1().child(Input::new(input)))
        }));
        content.push(Self::host_switch(
            "host-reuse",
            tr("Reuse SSH connection for faster setup"),
            tr("Uses OpenSSH multiplexing when available. Turn off for hosts with custom SSH restrictions."),
            !switches.no_connection_reuse,
            |switches| switches.no_connection_reuse = !switches.no_connection_reuse,
            cx,
        ));
        content.push(Self::host_switch(
            "host-reconnect",
            tr("Reconnect on launch"),
            tr("When off, orcxide leaves this host disconnected at launch until you connect it."),
            !switches.no_reconnect_on_launch,
            |switches| switches.no_reconnect_on_launch = !switches.no_reconnect_on_launch,
            cx,
        ));
        let test = button("test", tr("Test connection"), false, cx)
            .debug_selector(|| "host-test".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                let target = this.typed_host(cx);
                this.test_host(target, window, cx);
            }));
        content.push(div().flex().child(test));
        content.extend(Self::tested_line(tested, cx));
        let label = if editing {
            tr("Save changes")
        } else {
            tr("Add host")
        };
        let confirm = button("confirm", label, true, cx)
            .debug_selector(|| "host-save".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.save_host(window, cx)));
        Self::host_dialog(content, error, confirm, cx)
    }
}

impl Workbench {
    /// A switch of the form of a host, with the line that says what it does.
    fn host_switch(
        id: &'static str,
        label: &'static str,
        help: &'static str,
        on: bool,
        flip: fn(&mut Switches),
        cx: &Context<Self>,
    ) -> Div {
        let toggle = Checkbox::new(id)
            .label(label)
            .checked(on)
            .on_click(cx.listener(move |this, _: &bool, _, cx| {
                if let Some(HostForm::Host { switches, .. }) = &mut this.hosts.form {
                    flip(switches);
                    cx.notify();
                }
            }));
        div()
            .debug_selector(move || id.to_owned())
            .flex()
            .flex_col()
            .child(toggle)
            .child(dim(help, cx))
    }
}

/// A line that explains.
fn dim(text: &'static str, cx: &App) -> Div {
    div().text_color(cx.theme().muted_foreground).child(text)
}

fn dim_text(text: String, cx: &App) -> Div {
    div().text_color(cx.theme().muted_foreground).child(text)
}

mod browse;
mod clone;
mod commit;
mod connect;
mod download;
mod edit;
mod environment;
pub use environment::{carry_over, hooks_of};
mod files;
pub(in crate::workbench) mod items;
mod left;
mod remove_many;
mod viewer;
mod worktrees;

pub(super) use environment::{HostAsked, HostChoices};

pub(super) use connect::{Link, Links};
pub(super) use edit::{Draft as HostDraft, Key as HostKey};
pub(super) use viewer::{HostView, Tab, host_files};

#[cfg(test)]
mod tests;
