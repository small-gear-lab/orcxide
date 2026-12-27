// The detected and forwarded ports of an SSH host, the dialog of a forward and their wording follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/ports/ssh-ports-panel.tsx
//   src/renderer/src/components/right-sidebar/ports/ssh-port-forward-dialog.tsx
//   src/renderer/src/components/right-sidebar/ports/ssh-detected-port-row.tsx
//   src/renderer/src/components/right-sidebar/ports/ssh-forwarded-port-row.tsx
//   src/renderer/src/components/right-sidebar/ports/port-forward-remote-host.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Ports of an SSH host: what listens there, and the forwards to this machine that the window holds. A forward is
//! an `ssh -N -L` of its own, which ends with the window or when it is removed.

use std::io::{ErrorKind, Read as _};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::listening;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::ports::{action, heading, url_of};
use crate::i18n::{tr, trf};
use crate::remotes::{Reach, clean};

/// Where a host lists what listens on it.
const LISTENING: &str = "cat /proc/net/tcp /proc/net/tcp6";

/// How often a host is asked again while its ports are shown.
const AGAIN: Duration = Duration::from_secs(15);

/// What listens on a host, the host of each and its port, or why it is not known.
type Found = Result<Vec<(String, u16)>, String>;

/// A port of a host that is reached on this machine.
pub(super) struct Forward {
    id: u64,
    host: String,
    local: u16,
    remote_host: String,
    remote: u16,
    label: String,
    ssh: Child,
    /// What `ssh` said when it ended.
    ended: Option<String>,
}

impl Forward {
    fn check(&mut self) {
        if self.ended.is_none()
            && let Ok(Some(status)) = self.ssh.try_wait()
        {
            let mut said = String::new();
            if let Some(mut errors) = self.ssh.stderr.take() {
                let _ = errors.read_to_string(&mut said);
            }
            let said = clean(said.trim());
            self.ended = Some(if said.is_empty() {
                status.to_string()
            } else {
                said
            });
        }
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        let _ = self.ssh.kill();
        let _ = self.ssh.wait();
    }
}

/// The forward that is being written.
struct Form {
    host: String,
    /// The forward that is changed; a new one without.
    editing: Option<u64>,
    remote_port: Entity<InputState>,
    local_port: Entity<InputState>,
    remote_host: Entity<InputState>,
    label: Entity<InputState>,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct Forwards {
    held: Vec<Forward>,
    /// The host that was asked, and what listens there: the host of each and its port, or why it is not known.
    detected: Option<(String, Found)>,
    asked: Option<Instant>,
    form: Option<Form>,
    last: u64,
}

impl Forwards {
    /// The port of this computer that reaches the port `remote` of the loopback of `host`.
    pub(super) fn local_port_of(&self, host: &str, remote: u16) -> Option<u16> {
        let found = self.held.iter().find(|forward| {
            forward.host == host
                && forward.remote == remote
                && forward.remote_host == "localhost"
                && forward.ended.is_none()
        });
        found.map(|forward| forward.local)
    }
}

/// A port on the host's loopback or on all its addresses is reached there as `localhost`.
fn remote_host(host: &str) -> &str {
    match host {
        "" | "localhost" | "127.0.0.1" | "::1" | "0.0.0.0" | "::" => "localhost",
        other => other,
    }
}

/// The local port offered for a remote one: a privileged port cannot be opened here without root.
const fn safe_local_port(remote: u16) -> u16 {
    if remote < 1024 {
        remote + 10000
    } else {
        remote
    }
}

fn parse_port(value: &str) -> Option<u16> {
    let value = value.trim();
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| value.parse::<u16>().ok().filter(|&port| port != 0))
        .flatten()
}

/// What listens on a host, from the text of its `/proc/net/tcp` and `tcp6`. The port of `ssh` itself is not offered.
fn detected(table: &str) -> Vec<(String, u16)> {
    let mut found: Vec<(u16, String)> = listening(table)
        .filter(|(_, port, _)| *port != 22)
        .map(|(_, port, host)| (port, remote_host(&host).to_owned()))
        .collect();
    found.sort();
    found.dedup();
    found.into_iter().map(|(port, host)| (host, port)).collect()
}

/// Whether the local port can be opened, said as the dialog says it.
fn free(local: u16) -> Result<(), String> {
    let port = local.to_string();
    match TcpListener::bind(("127.0.0.1", local)) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Err(trf(
            "Port {} requires elevated privileges. Use a local port ≥ 1024.",
            &[&port],
        )),
        Err(_) => Err(trf(
            "Port {} is already in use. Choose a different local port.",
            &[&port],
        )),
    }
}

fn tunnel(
    ssh: &Path,
    reach: &Reach,
    local: u16,
    remote_host: &str,
    remote: u16,
) -> Result<Child, String> {
    let to = if remote_host.contains(':') {
        format!("[{remote_host}]")
    } else {
        remote_host.to_owned()
    };
    Command::new(ssh)
        .args([
            "-N",
            "-o",
            "BatchMode=yes",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=15",
            "-L",
        ])
        // Only this machine reaches it.
        .arg(format!("127.0.0.1:{local}:{to}:{remote}"))
        .args(&reach.options)
        .arg("--")
        .arg(&reach.destination)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("ssh: {error}"))
}

impl Workbench {
    /// The SSH host that what is shown is on.
    pub(super) fn ssh_host_here(&self) -> Option<String> {
        if let Some(view) = self
            .hosts
            .view
            .as_ref()
            .filter(|_| self.overlay == Some(super::Overlay::Host))
        {
            return Some(view.host().to_owned());
        }
        self.tab()?.host.as_ref().map(|on| on.host.clone())
    }

    /// Ask the host what listens on it, aside; with `due`, only when it was not asked just now.
    pub(super) fn detect_ports(&mut self, due: bool, window: &Window, cx: &Context<Self>) {
        let (Some(host), Some(ssh)) = (self.ssh_host_here(), self.ssh()) else {
            return;
        };
        let forwards = &mut self.usage.ports.ssh;
        let same = forwards
            .detected
            .as_ref()
            .is_some_and(|(of, _)| *of == host);
        if due && same && forwards.asked.is_some_and(|at| at.elapsed() < AGAIN) {
            return;
        }
        if !same {
            forwards.detected = None;
        }
        forwards.asked = Some(Instant::now());
        let reach = self.reach(&host);
        let asking = cx.background_spawn(async move {
            reach
                .run(&ssh, LISTENING)
                .map(|said| detected(&String::from_utf8_lossy(&said)))
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                this.usage.ports.ssh.detected = Some((host, found));
                cx.notify();
            });
        })
        .detach();
    }

    /// Open the form of a forward: one with these values, to add, or to change the forward `editing`.
    fn ask_forward(
        &mut self,
        editing: Option<u64>,
        of: Option<(String, u16)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.ssh_host_here() else {
            return;
        };
        let held = &self.usage.ports.ssh.held;
        let old = editing.and_then(|id| held.iter().find(|forward| forward.id == id));
        let (remote_port, local_port, remote_host, label) = match (old, of) {
            (Some(old), _) => (
                old.remote.to_string(),
                old.local.to_string(),
                old.remote_host.clone(),
                old.label.clone(),
            ),
            (None, Some((host, port))) => (
                port.to_string(),
                safe_local_port(port).to_string(),
                host,
                String::new(),
            ),
            (None, None) => Default::default(),
        };
        let mut field = |value: String, placeholder: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        let form = Form {
            host,
            editing,
            remote_port: field(remote_port, "3000"),
            local_port: field(local_port, tr("Same as remote")),
            remote_host: field(
                if remote_host.is_empty() {
                    "localhost".to_owned()
                } else {
                    remote_host
                },
                "localhost",
            ),
            label: field(label, "dev-server"),
            error: None,
        };
        form.remote_port
            .update(cx, |input, cx| input.focus(window, cx));
        self.usage.ports.ssh.form = Some(form);
        cx.notify();
    }

    fn close_forward_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.usage.ports.ssh.form = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Start the forward that the form says.
    fn submit_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.usage.ports.ssh.form else {
            return;
        };
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let (host, editing) = (form.host.clone(), form.editing);
        let written = text(&form.local_port);
        let remote = parse_port(&text(&form.remote_port));
        let local = if written.is_empty() {
            remote
        } else {
            parse_port(&written)
        };
        let to = text(&form.remote_host);
        let label = text(&form.label);
        match self.start_forward(host, editing, (local, to, remote), label) {
            Ok(()) => self.close_forward_form(window, cx),
            Err(problem) => {
                if let Some(form) = &mut self.usage.ports.ssh.form {
                    form.error = Some(problem);
                }
                cx.notify();
            }
        }
    }

    fn start_forward(
        &mut self,
        host: String,
        editing: Option<u64>,
        (local, to, remote): (Option<u16>, String, Option<u16>),
        label: String,
    ) -> Result<(), String> {
        let remote = remote.ok_or_else(|| tr("Remote port must be 1–65535").to_owned())?;
        let local = local.ok_or_else(|| tr("Local port must be 1–65535").to_owned())?;
        let to = remote_host(&to).to_owned();
        if to.starts_with('-') || to.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(trf("remotes: {} is not a host", &[&format!("{to:?}")]));
        }
        let ssh = self
            .ssh()
            .ok_or_else(|| tr("ssh is not installed").to_owned())?;
        let reach = Reach::of(&host, &self.hosts.targets);
        let held = &mut self.usage.ports.ssh.held;
        // One that is changed lets go of its port first.
        let old = editing
            .and_then(|id| held.iter().position(|forward| forward.id == id))
            .map(|at| held.remove(at));
        drop(old);
        free(local)?;
        let child = tunnel(&ssh, &reach, local, &to, remote)?;
        self.usage.ports.ssh.last += 1;
        let id = self.usage.ports.ssh.last;
        self.usage.ports.ssh.held.push(Forward {
            id,
            host,
            local,
            remote_host: to,
            remote,
            label,
            ssh: child,
            ended: None,
        });
        Ok(())
    }

    /// Ask before a forward is closed: what goes through it is cut.
    fn ask_remove_forward(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let held = &self.usage.ports.ssh.held;
        let Some(forward) = held.iter().find(|forward| forward.id == id) else {
            return;
        };
        let lines = vec![
            Line::Text(format!(
                "127.0.0.1:{} → {}:{}",
                forward.local, forward.remote_host, forward.remote
            )),
            Line::Text(forward.host.clone()),
            Line::Warning(tr("Connections through this forward are closed.").to_owned()),
        ];
        let title = trf(
            "Remove the forward of port {}?",
            &[&forward.local.to_string()],
        );
        let remove = Choice::new("remove-forward", "Remove", true, move |this, _, cx| {
            this.usage.ports.ssh.held.retain(|forward| forward.id != id);
            cx.notify();
        });
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Notice the forwards whose `ssh` ended.
    pub(super) fn check_forwards(&mut self) {
        self.usage
            .ports
            .ssh
            .held
            .iter_mut()
            .for_each(Forward::check);
    }

    fn forwarded_row(at: usize, forward: &Forward, cx: &Context<Self>) -> Div {
        let address = format!("127.0.0.1:{}", forward.local);
        let url = url_of(&address, forward.remote);
        let (host, on_host) = (
            forward.host.clone(),
            url_of(
                &format!("{}:{}", forward.remote_host, forward.remote),
                forward.remote,
            ),
        );
        let copied = address.clone();
        let id = forward.id;
        let name = if forward.label.is_empty() {
            format!(":{} → :{}", forward.local, forward.remote)
        } else {
            format!(
                "{}  :{} → :{}",
                forward.label, forward.local, forward.remote
            )
        };
        let open = action(
            ("forward-open", at),
            IconName::ExternalLink,
            tr("Open in Browser").to_owned(),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_forwarded(&host, &on_host, url.clone(), window, cx);
        }));
        let copy = action(
            ("forward-copy", at),
            IconName::Copy,
            trf("Copy {}", &[&address]),
        )
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
        });
        let edit = action(
            ("forward-edit", at),
            IconName::Pencil,
            tr("Edit").to_owned(),
        )
        .on_click(
            cx.listener(move |this, _, window, cx| this.ask_forward(Some(id), None, window, cx)),
        );
        let remove = action(
            ("forward-remove", at),
            IconName::Trash,
            tr("Remove").to_owned(),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.ask_remove_forward(id, window, cx);
        }));
        div()
            .px_2()
            .py_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().truncate().child(name))
                    .child(open)
                    .child(copy)
                    .child(edit)
                    .child(remove),
            )
            .when_some(forward.ended.clone(), |row, said| {
                row.child(div().text_xs().text_color(cx.theme().danger).child(said))
            })
    }

    /// The forwards of a host and what else listens on it.
    pub(super) fn ssh_ports(&self, host: &str, cx: &Context<Self>) -> Vec<AnyElement> {
        let ssh = &self.usage.ports.ssh;
        let muted = cx.theme().muted_foreground;
        let add = button("forward-add", tr("Forward a Port"), false, cx)
            .debug_selector(|| "forward-add".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.ask_forward(None, None, window, cx)));
        let mut rows = vec![
            div()
                .flex()
                .items_center()
                .justify_between()
                .p_2()
                .child(div().truncate().child(host.to_owned()))
                .child(add)
                .into_any_element(),
        ];
        let held: Vec<&Forward> = ssh.held.iter().filter(|f| f.host == host).collect();
        if !held.is_empty() {
            rows.push(heading(tr("Forwarded").to_owned(), held.len(), cx).into_any_element());
        }
        for (at, forward) in held.iter().enumerate() {
            rows.push(Self::forwarded_row(at, forward, cx).into_any_element());
        }
        let found = ssh.detected.as_ref().filter(|(of, _)| of == host);
        let detected: Vec<(String, u16)> = match found.map(|(_, found)| found) {
            Some(Ok(found)) => found
                .iter()
                .filter(|(to, port)| {
                    !held
                        .iter()
                        .any(|f| f.remote == *port && f.remote_host == *to)
                })
                .cloned()
                .collect(),
            Some(Err(why)) => {
                rows.push(
                    div()
                        .p_2()
                        .text_color(cx.theme().danger)
                        .child(why.clone())
                        .into_any_element(),
                );
                Vec::new()
            }
            None => {
                rows.push(div().p_2().child(tr("Working…")).into_any_element());
                Vec::new()
            }
        };
        if !detected.is_empty() {
            rows.push(heading(tr("Detected").to_owned(), detected.len(), cx).into_any_element());
        }
        for (at, (to, port)) in detected.into_iter().enumerate() {
            let label = format!(":{port}");
            let forward = button(("forward-detected", at), tr("Forward"), false, cx)
                .debug_selector(move || format!("forward-detected-{at}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_forward(None, Some((to.clone(), port)), window, cx);
                }));
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .child(label)
                    .child(forward)
                    .into_any_element(),
            );
        }
        if held.is_empty() && matches!(found, Some((_, Ok(found))) if found.is_empty()) {
            rows.push(
                div()
                    .p_2()
                    .text_color(muted)
                    .child(tr("No forwarded ports"))
                    .child(tr(
                        "Forward a port to access remote services on your local machine.",
                    ))
                    .into_any_element(),
            );
        }
        rows
    }

    /// The dialog of a forward, when it is open.
    pub(super) fn forward_form_view(
        &self,
        cx: &Context<Self>,
    ) -> Option<(&'static str, AnyElement)> {
        let form = self.usage.ports.ssh.form.as_ref()?;
        let editing = form.editing.is_some();
        let (title, said, confirm) = if editing {
            (
                tr("Edit Port Forward"),
                tr("Update the port forwarding configuration."),
                tr("Save"),
            )
        } else {
            (
                tr("Forward a Port"),
                tr("Forward a remote port to your local machine."),
                tr("Forward"),
            )
        };
        let field = |name: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::MEDIUM).child(tr(name)))
                .child(Input::new(input))
        };
        let message = form.error.as_ref().map_or_else(
            || div().child(said),
            |error| div().text_color(cx.theme().danger).child(error.clone()),
        );
        let content = div()
            .flex()
            .flex_col()
            .gap_3()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.close_forward_form(window, cx),
                    "enter" => this.submit_forward(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(message)
            .child(field("Remote Port", &form.remote_port))
            .child(field("Local Port", &form.local_port))
            .child(field("Remote Host", &form.remote_host))
            .child(field("Label (optional)", &form.label))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("forward-cancel", tr("Cancel"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_forward_form(window, cx)),
                    ))
                    .child(
                        button("forward-submit", confirm, true, cx)
                            .debug_selector(|| "forward-submit".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_forward(window, cx);
                            })),
                    ),
            );
        Some((title, content.into_any_element()))
    }
}

#[cfg(test)]
mod tests {
    use super::{detected, parse_port, safe_local_port};

    #[test]
    fn what_a_host_listens_on_is_offered_once_each() {
        let table = "  sl  local_address rem_address st\n\
             0: 00000000:0016 00000000:0000 0A 0:0 0:0 0 0 0 1\n\
             1: 0100007F:0BB8 00000000:0000 0A 0:0 0:0 0 0 0 2\n\
             \x20 sl  local_address rem_address st\n\
             0: 00000000000000000000000000000000:0BB8 00000000000000000000000000000000:0000 0A 0:0 0:0 0 0 0 3\n";
        assert_eq!(detected(table), [("localhost".to_owned(), 3000)]);
    }

    #[test]
    fn ports_are_read_as_orca_reads_them() {
        assert_eq!(safe_local_port(80), 10080);
        assert_eq!(safe_local_port(3000), 3000);
        assert_eq!(parse_port(" 8080 "), Some(8080));
        for wrong in ["", "0", "+1", "70000", "80a"] {
            assert_eq!(parse_port(wrong), None, "{wrong:?}");
        }
    }
}
