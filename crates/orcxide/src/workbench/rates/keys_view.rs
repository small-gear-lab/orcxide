//! The rows of the settings that keep a key or a cookie of a provider of usage, and what they do.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::Input;
use gpui_kit::{
    AppContext as _, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use super::Workbench;
use super::keys::{self, Secret};
use crate::i18n::{tr, trf};
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

impl Workbench {
    /// Where the names of the kept keys are; they are read off the window.
    pub fn set_usage_keys_file(
        &mut self,
        file: Option<PathBuf>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.rates.keys_file = file;
        self.read_usage_keys(window, cx);
    }

    fn read_usage_keys(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(file) = self.rates.keys_file.clone() else {
            return;
        };
        let tools = self.prefs.keyring.0.clone();
        self.rates.keys_reads += 1;
        let ticket = self.rates.keys_reads;
        let reading = cx.background_spawn(async move { keys::read(&file, &tools) });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // A later reading says more.
                if this.rates.keys_reads != ticket {
                    return;
                }
                this.rates.kept_keys = read.kept;
                this.rates.key_problems = read
                    .problems
                    .into_iter()
                    .map(|(secret, error)| {
                        let said = "Its key could not be read from the keyring: {}";
                        (secret, trf(said, &[&error]))
                    })
                    .collect();
                if this.rates.secrets != read.values {
                    this.rates.secrets = read.values;
                    this.rates.forget_answers();
                    this.poll_usage_limits(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Keep what was typed for `secret` in the keyring. Nothing typed changes nothing.
    pub(crate) fn save_usage_key(
        &mut self,
        secret: Secret,
        value: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let value = value.trim().to_owned();
        if value.is_empty() {
            return;
        }
        self.change_usage_key(secret, Some(value), window, cx);
    }

    fn change_usage_key(
        &mut self,
        secret: Secret,
        value: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.rates.keys_file.clone() else {
            return;
        };
        let tools = self.prefs.keyring.0.clone();
        self.rates.key_problems.remove(&secret);
        cx.notify();
        let changing = cx.background_spawn(async move {
            value.map_or_else(
                || keys::forget(&file, &tools, secret),
                |value| keys::keep(&file, &tools, secret, &value),
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = changing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match done {
                    Ok(()) => {
                        // The field keeps nothing of what is in the keyring now.
                        if let Some(input) = this.input_of(secret.setting()).cloned() {
                            input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        this.read_usage_keys(window, cx);
                    }
                    Err(error) => {
                        let said = format!("{} {error}", secret.not_saved());
                        this.rates.key_problems.insert(secret, said);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_forget_usage_key(
        &mut self,
        secret: Secret,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, label) = if secret.is_cookie() {
            (tr("Forget cookie?"), "Forget cookie")
        } else {
            (tr("Forget key?"), "Forget key")
        };
        let forget = Choice::new("forget-usage-key", label, true, move |this, window, cx| {
            this.change_usage_key(secret, None, window, cx);
        });
        let said = trf("{} is removed from the keyring of this computer.", &[name]);
        let ticket = self.next_id();
        let title = title.to_owned();
        let confirmation =
            Confirmation::new(title, vec![Line::Text(said)], vec![forget], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The field of a key or a cookie, its buttons, and how the keyring stands.
    pub(crate) fn usage_key_control(
        &self,
        secret: Secret,
        name: &'static str,
        cx: &Context<Self>,
    ) -> Div {
        let kept = self.rates.kept_keys.contains(&secret);
        let id = secret.setting();
        let input = self.input_of(id).cloned();
        let save = input.map(|input| {
            let field = div().w(px(180.)).child(Input::new(&input));
            let save = button(
                SharedString::from(format!("save-{id}")),
                tr("Save"),
                false,
                cx,
            )
            .debug_selector(move || format!("save-{id}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                let value = input.read(cx).value().to_string();
                this.save_usage_key(secret, &value, window, cx);
            }));
            div().flex().gap_2().child(field).child(save)
        });
        let forget = kept.then(|| {
            let label = if secret.is_cookie() {
                tr("Forget cookie")
            } else {
                tr("Forget key")
            };
            button(SharedString::from(format!("forget-{id}")), label, false, cx)
                .debug_selector(move || format!("forget-{id}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_forget_usage_key(secret, tr(name), window, cx);
                }))
        });
        let problem = self.rates.key_problems.get(&secret).cloned();
        let again = problem.as_ref().filter(|_| kept).map(|_| {
            button(
                SharedString::from(format!("read-{id}")),
                tr("Re-check"),
                false,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.read_usage_keys(window, cx)))
        });
        let stands = if problem.is_some() || !kept {
            tr("Kept in the keyring of the desktop.")
        } else if secret.is_cookie() {
            tr("Cookie saved")
        } else {
            tr("API key saved")
        };
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .max_w(px(320.))
            .children(save)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(stands),
            )
            .children(problem.map(|said| {
                div()
                    .debug_selector(move || format!("problem-{id}"))
                    .text_xs()
                    .text_color(theme.danger)
                    .child(said)
                    .into_any_element()
            }))
            .child(div().flex().gap_2().children(forget).children(again))
    }
}
