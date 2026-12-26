//! What is on SSH hosts: the worktrees of the repositories there, and the agents and shells started there.

use gpui_kit::component::input::TextareaState;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{Worktree, find_command, list_with};

use super::Workbench;
use super::sidebar::small;
use super::ssh_hosts::{HostDraft, HostForm, HostKey, HostView, Links, Tab};
use crate::i18n::tr;
use crate::launch::Launch;
use crate::layout::Id;
use crate::relay::{self, Relay};
use crate::remotes::{Over, Reach, Remote, clean};
use crate::saved::OnHost;
use crate::ssh_target::SshTarget;
use crate::status::{claude_hooks, codex_hooks};
use crate::terminal_view::HostFiles;

/// Runs `ssh`, and offers to run it again when the connection is lost, which `ssh` tells with 255.
/// Before each connection, `$before` is run: it puts the relay on the host.
const RECONNECT: &str = r#"ssh=$1; before=$2; shift 2; while :; do [ -z "$before" ] || eval "$before"; "$ssh" -o ServerAliveInterval=15 -o ServerAliveCountMax=3 "$@"; code=$?; [ $code -eq 255 ] || exit $code; printf '\nThe connection was lost. Press Enter to connect again, or Ctrl+D to stop. '; read -r _ || exit $code; done"#;

/// The worktrees of each remote repository, or why they are not known.
pub(super) type Listed = Vec<(Remote, Result<Vec<Worktree>, String>)>;

/// What the window knows of SSH hosts.
#[derive(Default)]
pub(super) struct Hosts {
    /// The SSH hosts that were added.
    pub(super) targets: Vec<SshTarget>,
    /// What they told of their worktrees.
    pub(super) listed: Listed,
    pub(super) form: Option<HostForm>,
    /// The connections to the hosts.
    pub(super) links: Links,
    /// The files of hosts as they are edited.
    pub(super) drafts: BTreeMap<HostKey, HostDraft>,
    /// The messages of commits that are being written, for each workspace.
    pub(super) messages: BTreeMap<HostKey, Entity<TextareaState>>,
    /// What is copied to hosts to keep their terminals there.
    pub(super) relay: Option<Relay>,
    /// The workspace on a host whose files or changes are read.
    pub(super) view: Option<HostView>,
}

/// The `ssh` of `arguments`, kept up in one terminal.
pub(super) fn kept_up(name: String, ssh: &Path, arguments: Vec<String>) -> Launch {
    let mut all = vec![
        "-c".to_owned(),
        RECONNECT.to_owned(),
        "orcxide".to_owned(),
        ssh.to_string_lossy().into_owned(),
        String::new(),
    ];
    all.extend(arguments);
    Launch {
        directory: None,
        id: None,
        key: None,
        name,
        program: "sh".into(),
        arguments: all,
        head: 0,
        environment: Vec::new(),
        mcp_servers: Vec::new(),
        prompt: None,
        host: None,
    }
}

/// [`kept_up`] for the terminal of a host that was added, or of a remote repository.
pub(super) fn on_host(host: OnHost, name: String, ssh: &Path, arguments: Vec<String>) -> Launch {
    Launch {
        host: Some(host),
        ..kept_up(name, ssh, arguments)
    }
}

/// The command a hook on a host runs: it says to this terminal, as titles that are not shown, where the conversation
/// is, which its standard input names, and the state.
fn told(state: &str) -> String {
    format!(
        r#"p=$(sed -n 's/.*"transcript_path"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | tail -n 1); [ -z "$p" ] || printf '\033]0;orcxide-transcript:%s\007' "$p" > "$SSH_TTY"; printf '\033]0;orcxide-status:{state}\007' > "$SSH_TTY""#
    )
}

/// What makes the agent `program` on a host say what it does.
pub(super) fn hooks(program: &str) -> Vec<String> {
    match program {
        "claude" => {
            let settings = serde_json::json!({ "hooks": claude_hooks(told) });
            vec!["--settings".to_owned(), settings.to_string()]
        }
        "codex" => codex_hooks(told),
        _ => Vec::new(),
    }
}

impl Workbench {
    pub(super) fn ssh(&self) -> Option<PathBuf> {
        let search = self
            .agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        find_command("ssh", &search)
    }

    pub fn set_relay(&mut self, relay: Option<Relay>) {
        self.hosts.relay = relay;
    }

    /// Have the terminal of `launch`, when it is one of a host, live in the relay of that host, in the session of
    /// `key` or in a new one.
    pub(super) fn keep_on_host(&mut self, launch: &mut Launch, key: Option<String>) {
        let number = self.next_id();
        // The connection of a terminal is shared with what asks the host, unless it forwards ports, which the
        // shared one would keep open.
        if let Some(place) = &launch.host
            && !launch.arguments.iter().any(|argument| argument == "-L")
            && (self.reach(&place.host).options.iter())
                .any(|option| option.starts_with("ControlPath="))
        {
            let shared = ["-o".to_owned(), "ControlMaster=auto".to_owned()];
            launch.arguments.splice(5..5, shared);
        }
        let (Some(relay), Some(place)) = (&self.hosts.relay, &mut launch.host) else {
            return;
        };
        let key = key.unwrap_or_else(|| {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            format!("{:x}-{number:x}", now.map_or(0, |since| since.as_nanos()))
        });
        let reach = self.reach(&place.host);
        // The script of `kept_up`: its name, `ssh`, what is run before, the arguments of `ssh`. The last of those is
        // the command of the host; a plain shell of it has none, and ends in the destination.
        let ssh = Path::new(&launch.arguments[3]);
        launch.arguments[4] = relay.deploy(&reach, ssh);
        let plain = place.directory.is_none();
        let command = if plain {
            if !launch.arguments.iter().any(|argument| argument == "-t") {
                launch.arguments.insert(5, "-t".to_owned());
            }
            r#"exec "${SHELL:-/bin/sh}" -l"#.to_owned()
        } else {
            launch.arguments.pop().unwrap_or_default()
        };
        launch
            .arguments
            .push(relay.keeping(&key, &launch.name, &command));
        place.session = Some(key);
    }

    /// What opens the terminal of `place` again that was called `name`, in the session it was in; nothing when the
    /// host is no longer listed.
    pub(super) fn again_on_host(&mut self, place: &OnHost, name: &str) -> Option<Launch> {
        let same =
            |other: &OnHost| (&other.host, &other.directory) == (&place.host, &place.directory);
        let mut offered = self.chores().into_iter();
        let found = offered.find(|l| l.host.as_ref().is_some_and(same) && l.name == name);
        // A shell of a worktree is not among what is offered: it is made as when it was first opened.
        let mut launch = found.or_else(|| {
            let directory = place.directory.as_ref()?;
            let remote = self.remotes.iter().find(|r| r.host == place.host)?;
            let there = Remote {
                repository: directory.clone(),
                ..remote.clone()
            };
            let reach = self.reach(&place.host);
            let place = OnHost {
                session: None,
                ..place.clone()
            };
            Some(on_host(
                place,
                name.to_owned(),
                &self.ssh()?,
                there.shell(&reach),
            ))
        })?;
        self.keep_on_host(&mut launch, place.session.clone());
        Some(launch)
    }

    /// Tell the terminals of hosts where they are, so that files given to them are copied there.
    pub(super) fn mark_host_panes(&self, cx: &mut Context<Self>) {
        let Some(ssh) = self.ssh() else {
            return;
        };
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        for (place, tab) in tabs.filter_map(|tab| Some((tab.host.as_ref()?, tab))) {
            let files = HostFiles {
                reach: self.reach(&place.host),
                ssh: ssh.clone(),
                directory: place.directory.clone(),
            };
            for pane in tab.layout.panes() {
                if let Some(pane) = self.panes.get(&pane) {
                    pane.view
                        .update(cx, |view, _| view.host = Some(files.clone()));
                }
            }
        }
    }

    /// The sessions of hosts whose tabs go when `panes` are closed.
    pub(super) fn sessions_in(&self, panes: &[Id]) -> Vec<(Reach, String)> {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.filter(|tab| tab.layout.panes().iter().all(|pane| panes.contains(pane)))
            .filter_map(|tab| {
                let place = tab.host.as_ref()?;
                let reach = self.reach(&place.host);
                Some((reach, place.session.clone()?))
            })
            .collect()
    }

    /// End those sessions on their hosts: their terminals were closed here.
    pub(super) fn end_sessions(&self, sessions: Vec<(Reach, String)>) {
        let Some(ssh) = self.ssh() else {
            return;
        };
        for (reach, key) in sessions {
            relay::end_aside(&reach, &ssh, &[key]);
        }
    }

    /// Ask the hosts for their worktrees, aside.
    pub(super) fn read_hosts(&self, window: &Window, cx: &Context<Self>) {
        let Some(ssh) = self.ssh().filter(|_| !self.remotes.is_empty()) else {
            return;
        };
        let remotes: Vec<(Remote, Reach)> = self
            .remotes
            .iter()
            .map(|remote| (remote.clone(), self.reach(&remote.host)))
            .collect();
        let asked = cx.background_spawn(async move {
            remotes
                .into_iter()
                .map(|(remote, reach)| {
                    let git = Over {
                        reach,
                        ssh: ssh.clone(),
                    };
                    let listed = list_with(&git, &remote.repository)
                        .map_err(|error| clean(&error.to_string()));
                    (remote, listed)
                })
                .collect()
        });
        cx.spawn_in(window, async move |this, cx| {
            let listed: Listed = asked.await;
            let _ = this.update(cx, |this, cx| {
                this.hosts.listed = listed;
                cx.notify();
            });
        })
        .detach();
    }

    /// A shell in the worktree `path` of a remote repository.
    pub(super) fn open_on_host(
        &mut self,
        remote: &Remote,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ssh) = self.ssh() else {
            return;
        };
        let there = Remote {
            repository: path.into(),
            ..remote.clone()
        };
        let name = format!("{}:{}", remote.host, clean(&path.to_string_lossy()));
        let reach = self.reach(&remote.host);
        let place = OnHost {
            host: remote.host.clone(),
            directory: Some(there.repository.clone()),
            session: None,
            agent: None,
        };
        let launch = on_host(place, name, &ssh, there.shell(&reach));
        self.start_agent(launch, window, cx);
    }

    /// The hosts that were added, and the repositories on hosts with their worktrees, under the projects of the
    /// sidebar.
    pub(super) fn host_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        if self.hosts.targets.is_empty() && self.remotes.is_empty() {
            return Vec::new();
        }
        let muted = cx.theme().muted_foreground;
        let mut rows = vec![Self::hosts_heading(cx)];
        rows.extend(
            self.hosts
                .targets
                .iter()
                .enumerate()
                .map(|(number, target)| Self::host_row(number, target, cx)),
        );
        for (number, remote) in self.remotes.iter().enumerate() {
            rows.push(Self::host_project_row(number, remote, cx));
            let note = |text: SharedString| {
                div()
                    .px_4()
                    .text_xs()
                    .text_color(muted)
                    .child(text)
                    .into_any_element()
            };
            let listed = self.hosts.listed.iter().find(|(asked, _)| asked == remote);
            match listed.map(|(_, listed)| listed) {
                None => rows.push(note(tr("Working…").into())),
                Some(Err(error)) => rows.push(note(error.clone().into())),
                Some(Ok(worktrees)) => {
                    for (place, worktree) in worktrees.iter().enumerate() {
                        rows.push(Self::host_worktree_row(number, place, remote, worktree, cx));
                    }
                }
            }
        }
        rows
    }

    /// A worktree on a host: a press opens a shell in it. All but the first, the repository itself, can be removed.
    fn host_worktree_row(
        number: usize,
        place: usize,
        remote: &Remote,
        worktree: &Worktree,
        cx: &Context<Self>,
    ) -> AnyElement {
        let path = worktree.path.to_string_lossy();
        let label = clean(worktree.branch.as_deref().unwrap_or(&path));
        let (remote, path) = (remote.clone(), worktree.path.clone());
        let at = number * 1000 + place;
        let view = |id: &'static str, icon, tab: Tab| {
            let (remote, path) = (remote.clone(), path.clone());
            let name = match tab {
                Tab::Files => "host-worktree-files",
                Tab::Changes => "host-worktree-changes",
            };
            small((id, at), icon)
                .debug_selector(move || format!("{name}-{number}-{place}"))
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_host_view(remote.clone(), path.clone(), tab, window, cx);
                }))
        };
        let files = view("host-worktree-files", IconName::Folder, Tab::Files);
        let changes = view("host-worktree-changes", IconName::GitBranch, Tab::Changes);
        let removal = (place > 0).then(|| {
            let (remote, path) = (remote.clone(), path.clone());
            small(("host-worktree-remove", at), IconName::X)
                .debug_selector(move || format!("host-worktree-remove-{number}-{place}"))
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ask_host_worktree_removal(remote.clone(), path.clone(), window, cx);
                }))
        });
        div()
            .id(("host-worktree", at))
            .debug_selector(move || format!("host-worktree-{number}-{place}"))
            .flex()
            .items_center()
            .gap_1()
            .mx_2()
            .px_2()
            .py_1()
            .rounded_lg()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(div().flex_1().truncate().child(label))
            .child(files)
            .child(changes)
            .children(removal)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_on_host(&remote, &path, window, cx);
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{hooks, kept_up};

    use std::process::Command;

    #[test]
    fn a_lost_connection_is_offered_again_and_a_closed_one_is_not() {
        let root = std::env::temp_dir().join(format!("orcxide-hosts-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        // Loses the connection the first time.
        let ssh = root.join("ssh");
        let script = format!(
            "#!/bin/sh\necho ran >> {0}/runs; [ $(wc -l < {0}/runs) -gt 1 ] && exit 3; exit 255\n",
            root.display()
        );
        crate::stand_in::write(&ssh, &script);
        let launch = kept_up("x".to_owned(), &ssh, Vec::new());
        let run = |answers: &str| {
            let _ = std::fs::remove_file(root.join("runs"));
            let mut child = Command::new(&launch.program)
                .args(&launch.arguments)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::io::Write::write_all(&mut child.stdin.take().unwrap(), answers.as_bytes())
                .unwrap();
            let code = child.wait().unwrap().code();
            let runs = std::fs::read_to_string(root.join("runs")).unwrap();
            (code, runs.lines().count())
        };
        assert_eq!(run("\n"), (Some(3), 2));
        assert_eq!(run(""), (Some(255), 1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hooks_on_a_host_write_to_the_terminal_of_the_connection() {
        let claude = hooks("claude");
        assert_eq!(claude[0], "--settings");
        assert!(
            claude[1].contains("orcxide-status:waiting"),
            "{}",
            claude[1]
        );
        assert!(hooks("codex").iter().any(|a| a.contains("SSH_TTY")));
        assert_eq!(hooks("aider"), [] as [String; 0]);
    }

    #[test]
    fn a_hook_on_a_host_says_where_the_conversation_is_and_the_state() {
        let terminal = std::env::temp_dir().join(format!("orcxide-told-{}", std::process::id()));
        let say = |given: &str| {
            // Each title is written to the file anew here; a terminal takes one after the other.
            let command = super::told("done").replace("> \"$SSH_TTY\"", ">> \"$SSH_TTY\"");
            let mut child = std::process::Command::new("sh")
                .args(["-c", &command])
                .env("SSH_TTY", &terminal)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .expect("sh");
            std::io::Write::write_all(&mut child.stdin.take().expect("stdin"), given.as_bytes())
                .expect("given");
            assert!(child.wait().expect("waited").success());
            let said = std::fs::read_to_string(&terminal).expect("said");
            std::fs::remove_file(&terminal).expect("removed");
            said
        };
        assert_eq!(
            say(r#"{"session_id":"a","transcript_path":"/h/u/s.jsonl","cwd":"/w"}"#),
            "\x1b]0;orcxide-transcript:/h/u/s.jsonl\x07\x1b]0;orcxide-status:done\x07"
        );
        assert_eq!(say("{}"), "\x1b]0;orcxide-status:done\x07");
    }
}
