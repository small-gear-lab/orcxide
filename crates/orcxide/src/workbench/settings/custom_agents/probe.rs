// The connection check of the form of an ACP agent is ported from Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/renderer/src/components/settings/chat/CustomAcpProbeSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Test connection": the program of the form is started once, and what it says of itself is shown under it.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::*;

use super::Form;
use crate::acp::probe::{AuthMethod, LIMIT, Probe, probe};
use crate::custom_agents;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// What was typed, by which an answer is known to be of what stands in the form.
type Asked = (String, String, String);

/// What the last test found, and the one that runs.
#[derive(Default)]
pub(super) struct Check {
    running: Option<Asked>,
    found: Option<(Asked, Result<Probe, String>)>,
}

fn typed(form: &Form, cx: &App) -> Asked {
    (
        form.command.read(cx).value().trim().to_owned(),
        form.arguments.read(cx).value().to_string(),
        form.variables.read(cx).value().to_string(),
    )
}

/// `text`, lines of `KEY=value`, with a line for each of `names` that it has none for.
fn with_variables(text: &str, names: &[String]) -> String {
    let has: Vec<&str> = text
        .lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name.trim()))
        .collect();
    let mut out = text.trim_end().to_owned();
    for name in names.iter().filter(|name| !has.contains(&name.as_str())) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(name);
        out.push('=');
    }
    out
}

impl Workbench {
    fn test_connection(&mut self, cx: &mut Context<Self>) {
        let search = self.agent_search_path();
        let Some(form) = &mut self.settings.agents.form else {
            return;
        };
        let asked = typed(form, cx);
        let (command, arguments, variables) = asked.clone();
        if command.is_empty() || form.check.running.as_ref() == Some(&asked) {
            return;
        }
        let env = match custom_agents::variables(&variables) {
            Ok(env) => env,
            Err(line) => {
                let why = trf(
                    "Invalid environment variable line: {}. Use KEY=value.",
                    &[&line],
                );
                form.check = Check {
                    running: None,
                    found: Some((asked, Err(why))),
                };
                cx.notify();
                return;
            }
        };
        form.check.running = Some(asked.clone());
        cx.notify();
        let mut words = vec![command];
        words.extend(custom_agents::split_arguments(&arguments));
        let testing = cx.background_spawn(async move { probe(&words, &env, &search, LIMIT) });
        cx.spawn(async move |this, cx| {
            let found = testing.await;
            let _ = this.update(cx, |this, cx| {
                let form = this.settings.agents.form.as_mut();
                // The form may be another by now, or a later test.
                if let Some(form) = form.filter(|f| f.check.running.as_ref() == Some(&asked)) {
                    form.check = Check {
                        running: None,
                        found: Some((asked, found)),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The box "Connection check" of the form of an agent of the protocol.
    pub(super) fn connection_check(form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let asked = typed(form, cx);
        let running = form.check.running.as_ref() == Some(&asked);
        let found = form.check.found.as_ref().filter(|(of, _)| *of == asked);
        let test = Button::new("custom-test")
            .debug_selector(|| "custom-test".to_owned())
            .outline()
            .xsmall()
            .label(tr(if running {
                "Testing…"
            } else {
                "Test connection"
            }))
            .loading(running)
            .disabled(running || asked.0.is_empty())
            .on_click(cx.listener(|this, _, _, cx| this.test_connection(cx)));
        let result = match found {
            None => div()
                .text_color(muted)
                .child(tr(
                    "Verify the command starts over stdio ACP and inspect reported models or sign-in methods.",
                ))
                .into_any_element(),
            Some((_, Err(why))) => div()
                .debug_selector(|| "custom-test-failed".to_owned())
                .text_color(cx.theme().danger)
                .child(why.clone())
                .into_any_element(),
            Some((_, Ok(probe))) => Self::probe_said(probe, cx).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Connection check")),
                    )
                    .child(test),
            )
            .child(result)
    }

    fn probe_said(probe: &Probe, cx: &Context<Self>) -> Div {
        let badge = |text: String| {
            div()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .child(text)
        };
        let name = match (&probe.name, &probe.version) {
            (Some(name), Some(version)) => format!("{name} v{version}"),
            (Some(name), None) => name.clone(),
            _ => tr("ACP handshake succeeded").to_owned(),
        };
        let counted = |count: usize, said| (count > 0).then(|| trf(said, &[&count.to_string()]));
        let head = div()
            .debug_selector(|| "custom-test-passed".to_owned())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .child(Icon::new(IconName::Check).size_3p5())
            .child(div().font_weight(FontWeight::MEDIUM).child(name))
            .children(counted(probe.models, "{} models").map(badge))
            .children(counted(probe.commands, "{} commands").map(badge))
            .children(
                probe
                    .sign_in_required
                    .then(|| badge(tr("Sign-in required").to_owned())),
            );
        let methods = probe.methods.iter().enumerate();
        let methods = methods.map(|(at, method)| Self::sign_in_way(at, method, cx));
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(head)
            .children(methods)
    }

    fn sign_in_way(at: usize, method: &AuthMethod, cx: &Context<Self>) -> Div {
        let told = if method.variables.is_empty() {
            method
                .command
                .clone()
                .or_else(|| method.description.clone())
        } else {
            Some(method.variables.join(", "))
        };
        let add = (!method.variables.is_empty()).then(|| {
            let names = method.variables.clone();
            Button::new(("custom-add-env", at))
                .debug_selector(move || format!("custom-add-env-{at}"))
                .ghost()
                .xsmall()
                .label(tr("Add to env"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(form) = &this.settings.agents.form {
                        form.variables.update(cx, |input, cx| {
                            let lines = with_variables(&input.value(), &names);
                            input.set_value(lines, window, cx);
                        });
                        cx.notify();
                    }
                }))
        });
        let sign_in = method.command.clone().map(|command| {
            Button::new(("custom-use-sign-in", at))
                .debug_selector(move || format!("custom-use-sign-in-{at}"))
                .ghost()
                .xsmall()
                .label(tr("Use sign-in"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(form) = &mut this.settings.agents.form {
                        form.advanced = true;
                        form.login.update(cx, |input, cx| {
                            input.set_value(command.clone(), window, cx);
                        });
                        cx.notify();
                    }
                }))
        });
        let key = method.link.clone().map(|link| {
            Button::new(("custom-get-key", at))
                .link()
                .xsmall()
                .label(tr("Key"))
                .tooltip(link.clone())
                .on_click(move |_, _, cx| cx.open_url(&link))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(method.name.clone()),
            )
            .children(told.map(|told| {
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(cx.theme().muted_foreground)
                    .child(told)
            }))
            .children(add)
            .children(sign_in)
            .children(key)
    }
}

#[cfg(test)]
mod tests {
    use super::with_variables;

    #[test]
    fn a_line_is_added_for_each_variable_that_has_none() {
        let names = ["A", "B"].map(str::to_owned);
        assert_eq!(with_variables("A=1\n", &names), "A=1\nB=");
        assert_eq!(with_variables("", &names), "A=\nB=");
    }
}
