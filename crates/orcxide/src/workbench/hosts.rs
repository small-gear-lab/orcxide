//! What is on SSH hosts: the worktrees of the repositories there, and the agents and shells started there.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::find_command;

use super::Workbench;
use crate::i18n::tr;
use crate::launch::Launch;
use crate::remotes::Remote;
use crate::status::{claude_hooks, codex_hooks};

/// Runs `ssh`, and offers to run it again when the connection is lost, which `ssh` tells with 255.
const RECONNECT: &str = r#"ssh=$1; shift; while :; do "$ssh" -o ServerAliveInterval=15 -o ServerAliveCountMax=3 "$@"; code=$?; [ $code -eq 255 ] || exit $code; printf '\nThe connection was lost. Press Enter to connect again, or Ctrl+D to stop. '; read -r _ || exit $code; done"#;

/// The worktrees of each remote repository, or why they are not known.
pub(super) type Listed = Vec<Result<Vec<(String, Option<String>)>, String>>;

/// The `ssh` of `arguments`, kept up in one terminal.
pub(super) fn kept_up(name: String, ssh: &std::path::Path, arguments: Vec<String>) -> Launch {
    let mut all = vec![
        "-c".to_owned(),
        RECONNECT.to_owned(),
        "orcxide".to_owned(),
        ssh.to_string_lossy().into_owned(),
    ];
    all.extend(arguments);
    Launch {
        directory: None,
        id: None,
        key: None,
        name,
        program: "sh".into(),
        arguments: all,
        environment: Vec::new(),
        mcp_servers: Vec::new(),
        prompt: None,
    }
}

/// The command a hook on a host runs: it says the state to this terminal, as a title that is not shown.
fn told(state: &str) -> String {
    format!(r#"printf '\033]0;orcxide-status:{state}\007' > "$SSH_TTY""#)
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
    fn ssh(&self) -> Option<PathBuf> {
        let search = self
            .agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        find_command("ssh", &search)
    }

    /// Ask the hosts for their worktrees, aside.
    pub(super) fn read_hosts(&self, window: &Window, cx: &Context<Self>) {
        let Some(ssh) = self.ssh().filter(|_| !self.remotes.is_empty()) else {
            return;
        };
        let remotes = self.remotes.clone();
        let asked = cx.background_spawn(async move {
            remotes
                .iter()
                .map(|remote| remote.worktrees(&ssh))
                .collect()
        });
        cx.spawn_in(window, async move |this, cx| {
            let listed: Listed = asked.await;
            let _ = this.update(cx, |this, cx| {
                this.hosts = listed;
                cx.notify();
            });
        })
        .detach();
    }

    /// A shell in the worktree `path` of a remote repository.
    fn open_on_host(
        &mut self,
        remote: &Remote,
        path: &str,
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
        let name = format!("{}:{path}", remote.host);
        self.start_agent(kept_up(name, &ssh, there.shell()), window, cx);
    }

    /// The repositories on hosts with their worktrees, under the projects of the sidebar.
    pub(super) fn host_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let mut rows = Vec::new();
        for (number, remote) in self.remotes.iter().enumerate() {
            let name = remote.repository.file_name().unwrap_or_default();
            rows.push(
                div()
                    .px_3()
                    .pt_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(format!("{} · {}", name.to_string_lossy(), remote.host))
                    .into_any_element(),
            );
            let note = |text: SharedString| {
                div()
                    .px_4()
                    .text_xs()
                    .text_color(muted)
                    .child(text)
                    .into_any_element()
            };
            match self.hosts.get(number) {
                None => rows.push(note(tr("Working…").into())),
                Some(Err(error)) => rows.push(note(error.clone().into())),
                Some(Ok(worktrees)) => {
                    for (place, (path, branch)) in worktrees.iter().enumerate() {
                        let label = branch.clone().unwrap_or_else(|| path.clone());
                        let (remote, path) = (remote.clone(), path.clone());
                        rows.push(
                            div()
                                .id(("host-worktree", number * 1000 + place))
                                .mx_2()
                                .px_2()
                                .py_1()
                                .rounded_lg()
                                .cursor_pointer()
                                .hover(|row| row.bg(cx.theme().sidebar_accent))
                                .truncate()
                                .child(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_on_host(&remote, &path, window, cx);
                                }))
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        rows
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
        std::fs::write(&ssh, script).unwrap();
        std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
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
}
