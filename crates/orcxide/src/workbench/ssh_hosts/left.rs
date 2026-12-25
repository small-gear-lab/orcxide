// Seeing what a host keeps running and ending it follow Orca (https://github.com/stablyai/orca), commit 482c3f76:
//   src/renderer/src/components/settings/ssh/targets/SshTargetDestructiveActions.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The terminals that the relay of a host keeps: seen in a dialog, and ended after asking.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_daemon::relay::Left;

use super::{HostForm, Workbench, dim};
use crate::i18n::tr;
use crate::relay;
use crate::remotes::{Reach, clean};
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::dialog::button;

/// What a terminal that is left is called.
fn told(left: &Left) -> String {
    clean(&left.label)
}

impl Workbench {
    /// Ask a host what its relay keeps, and show it.
    pub(super) fn show_left(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        self.hosts.form = Some(HostForm::Left {
            host: host.to_owned(),
            found: None,
            ticket,
            focus: cx.focus_handle(),
        });
        self.focus_host_form(window, cx);
        cx.notify();
        let reach = Reach::of(host, &self.hosts.targets);
        let ssh = self.ssh();
        let asked = cx.background_spawn(async move {
            let ssh = ssh.ok_or_else(|| tr("ssh is not installed").to_owned())?;
            relay::list(&reach, &ssh)
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(HostForm::Left {
                    found,
                    ticket: wanted,
                    ..
                }) = &mut this.hosts.form
                    && *wanted == ticket
                {
                    *found = Some(answer);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Ask before the terminals `ending` of a host are stopped.
    pub(super) fn ask_end_left(
        &mut self,
        host: String,
        ending: &[Left],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let names: Vec<String> = ending.iter().map(told).collect();
        let mut lines = vec![Line::Text(host.clone())];
        lines.extend(listed("Terminals that will be ended: {}", &names));
        lines.push(Line::Warning(
            tr("What runs in them is stopped, and their output is lost.").to_owned(),
        ));
        let keys: Vec<String> = ending.iter().map(|left| left.key.clone()).collect();
        let end = Choice::new("end", "End", true, move |this, window, cx| {
            this.end_left(host.clone(), keys.clone(), window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Terminate sessions").to_owned();
        self.hosts.form = None;
        let asked = Confirmation::new(title, lines, vec![end], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn end_left(&self, host: String, keys: Vec<String>, window: &Window, cx: &Context<Self>) {
        let reach = Reach::of(&host, &self.hosts.targets);
        let ssh = self.ssh();
        let ending = cx.background_spawn(async move {
            let ssh = ssh.ok_or_else(|| tr("ssh is not installed").to_owned())?;
            relay::end(&reach, &ssh, &keys)
        });
        cx.spawn_in(window, async move |this, cx| {
            let ended = ending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(why) = ended {
                    this.sidebar.report(clean(&why));
                }
                // What is left now.
                this.show_left(&host, window, cx);
            });
        })
        .detach();
    }

    /// The content of the dialog.
    pub(super) fn left_view(
        host: &str,
        found: Option<&Result<Vec<Left>, String>>,
        focus: &FocusHandle,
        cx: &Context<Self>,
    ) -> (&'static str, AnyElement) {
        let muted = cx.theme().muted_foreground;
        let mut content = vec![dim(
            tr("These keep running on the host while no window shows them."),
            cx,
        )];
        let mut all = None;
        match found {
            None => content.push(dim(tr("Loading…"), cx)),
            Some(Err(why)) => {
                content.push(div().text_color(cx.theme().danger).child(clean(why)));
            }
            Some(Ok(left)) if left.is_empty() => {
                content.push(dim(tr("No terminals are kept on this host."), cx));
            }
            Some(Ok(left)) => {
                let rows = left.iter().enumerate().map(|(at, one)| {
                    let (host, one) = (host.to_owned(), one.clone());
                    let state = if one.shown {
                        tr("Connected")
                    } else {
                        tr("Not shown")
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(told(&one)))
                        .child(div().text_color(muted).child(state))
                        .child(
                            button(("end-left", at), tr("End"), false, cx)
                                .debug_selector(move || format!("end-left-{at}"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let one = std::slice::from_ref(&one);
                                    this.ask_end_left(host.clone(), one, window, cx);
                                })),
                        )
                });
                content.push(
                    div().child(
                        div()
                            .id("left-terminals")
                            .flex()
                            .flex_col()
                            .gap_1()
                            .max_h_96()
                            .overflow_y_scroll()
                            .children(rows),
                    ),
                );
                all = Some((host.to_owned(), left.clone()));
            }
        }
        let confirm = button("confirm", tr("End all"), false, cx)
            .debug_selector(|| "end-all".to_owned())
            .when_some(all.clone(), |button, (host, left)| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_end_left(host.clone(), &left, window, cx);
                }))
            })
            .when(all.is_none(), |button| button.opacity(0.4));
        let content = Self::host_dialog(content, None, confirm, cx);
        let content = div().track_focus(focus).min_h_0().child(content);
        (tr("Terminals on the host"), content.into_any_element())
    }

    /// What the dialog holds, for tests.
    #[cfg(test)]
    pub(super) fn left_names(&self) -> Option<Vec<String>> {
        match &self.hosts.form {
            Some(HostForm::Left {
                found: Some(Ok(left)),
                ..
            }) => Some(left.iter().map(told).collect()),
            _ => None,
        }
    }

    pub(super) fn left_button(
        number: usize,
        kind: &'static str,
        host: String,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        crate::workbench::sidebar::small((kind, number), IconName::SquareTerminal)
            .debug_selector(move || format!("{kind}-{number}"))
            .text_color(cx.theme().muted_foreground)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.show_left(&host, window, cx);
            }))
    }
}
