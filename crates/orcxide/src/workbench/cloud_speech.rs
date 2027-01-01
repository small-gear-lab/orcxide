// The settings of the cloud transcription and their wording follow Orca (https://github.com/stablyai/orca),
// commit 219953a35ee6:
//   src/renderer/src/components/settings/voice/
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The keys and the server for transcription by a service.

use std::ffi::OsStr;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use crate::i18n::{tr, trf};
use crate::speech::cloud::{self, Target};

/// Under what the keys are kept in the keyring.
pub(super) const OPENAI_KEY: [(&str, &str); 1] = [("kind", "speech-openai")];
pub(super) const COMPATIBLE_KEY: [(&str, &str); 1] = [("kind", "speech-compatible")];

pub(super) fn attributes<'a>(of: &'a [(&'a str, &'a str)]) -> Vec<(&'a str, &'a OsStr)> {
    of.iter()
        .map(|&(name, value)| (name, OsStr::new(value)))
        .collect()
}

/// What the settings show of the services.
#[derive(Default)]
pub(super) struct Cloud {
    /// The `OpenAI` key, then the base URL, the model and the key of the other server.
    fields: Option<[Entity<InputState>; 4]>,
    saved: bool,
    said: Option<String>,
    busy: bool,
}

impl Workbench {
    /// Make the inputs of the settings, or let them go.
    pub(super) fn cloud_fields(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.dictation.cloud = Cloud::default();
        if !open {
            return;
        }
        let config = &self.dictation.config;
        let typed = [
            (String::new(), "API Key", true),
            (config.compatible_base_url.clone(), "Base URL", false),
            (config.compatible_model.clone(), "Model", false),
            (String::new(), "API Key", true),
        ];
        self.dictation.cloud.fields = Some(typed.map(|(value, placeholder, masked)| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(tr(placeholder))
                    .masked(masked)
                    .default_value(value)
            })
        }));
        let secrets = self.dictation.secrets.clone();
        let saved =
            cx.background_spawn(
                async move { secrets.lookup_entry(&attributes(&OPENAI_KEY)).is_ok() },
            );
        cx.spawn(async move |this, cx| {
            let saved = saved.await;
            let _ = this.update(cx, |this, cx| {
                this.dictation.cloud.saved = saved;
                cx.notify();
            });
        })
        .detach();
    }

    fn cloud_told(&mut self, said: String, cx: &mut Context<Self>) {
        self.dictation.cloud.busy = false;
        self.dictation.cloud.said = Some(said);
        cx.notify();
    }

    fn typed(&self, field: usize, cx: &App) -> String {
        let fields = self.dictation.cloud.fields.as_ref();
        fields.map_or_else(String::new, |f| f[field].read(cx).value().trim().to_owned())
    }

    fn save_openai_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.typed(0, cx);
        if key.is_empty() || std::mem::replace(&mut self.dictation.cloud.busy, true) {
            return;
        }
        let (curl, secrets) = (self.dictation.curl.clone(), self.dictation.secrets.clone());
        let done = cx.background_spawn(async move {
            let curl: Vec<&str> = curl.iter().map(String::as_str).collect();
            cloud::check(&curl, &Target::openai(key.clone()))?;
            secrets.store_entry(
                "orcxide: OpenAI transcription",
                &attributes(&OPENAI_KEY),
                &key,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| match done {
                Ok(()) => {
                    this.dictation.cloud.saved = true;
                    if let Some([key, ..]) = &this.dictation.cloud.fields {
                        key.update(cx, |key, cx| key.set_value("", window, cx));
                    }
                    this.cloud_told(tr("OpenAI API key saved").to_owned(), cx);
                }
                Err(error) => {
                    this.cloud_told(trf("Failed to save OpenAI API key: {}", &[&error]), cx);
                }
            });
        })
        .detach();
    }

    fn ask_remove_openai_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lines = vec![Line::Item(
            tr("Dictation with OpenAI stops working until a key is saved again.").to_owned(),
        )];
        let remove = Choice::new(
            "openai-key-remove",
            "Remove",
            true,
            |this, _, cx| match this.dictation.secrets.clear_entry(&attributes(&OPENAI_KEY)) {
                Ok(()) => {
                    this.dictation.cloud.saved = false;
                    this.cloud_told(tr("OpenAI API key cleared").to_owned(), cx);
                }
                Err(error) => {
                    this.cloud_told(trf("Failed to clear OpenAI API key: {}", &[&error]), cx);
                }
            },
        );
        let title = tr("Remove the saved OpenAI API key?").to_owned();
        let asked = Confirmation::new(title, lines, vec![remove], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn save_compatible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let [base, model, key] = [1, 2, 3].map(|field| self.typed(field, cx));
        if base.is_empty() || model.is_empty() {
            let said = tr("Add a base URL and model before selecting the OpenAI-compatible model.");
            self.cloud_told(said.to_owned(), cx);
            return;
        }
        let target = match Target::compatible(&base, &model, key.clone()) {
            Ok(target) => target,
            Err(error) => {
                self.cloud_told(tr(error).to_owned(), cx);
                return;
            }
        };
        if std::mem::replace(&mut self.dictation.cloud.busy, true) {
            return;
        }
        // A saved key is kept only for the address it was saved for.
        let before = cloud::compatible_url(&self.dictation.config.compatible_base_url).ok();
        let moved = before.as_ref() != Some(&target.url);
        let (curl, secrets) = (self.dictation.curl.clone(), self.dictation.secrets.clone());
        let done = cx.background_spawn(async move {
            let attributes = attributes(&COMPATIBLE_KEY);
            let mut target = target;
            if target.key.is_empty() && !moved {
                target.key = secrets.lookup_entry(&attributes).unwrap_or_default();
            }
            let curl: Vec<&str> = curl.iter().map(String::as_str).collect();
            cloud::check(&curl, &target)?;
            if !key.is_empty() {
                secrets.store_entry("orcxide: transcription server", &attributes, &key)
            } else if moved {
                secrets.clear_entry(&attributes).or(Ok(()))
            } else {
                Ok(())
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done: Result<(), String> = done.await;
            let _ = this.update_in(cx, |this, window, cx| match done {
                Ok(()) => {
                    for (name, value) in [
                        ("voice.compatible_base_url", base),
                        ("voice.compatible_model", model),
                    ] {
                        this.put_setting(name, Some(value.into()), window, cx);
                    }
                    let said = tr("Base URL and model saved for the OpenAI-compatible model.");
                    this.cloud_told(said.to_owned(), cx);
                }
                Err(error) => this.cloud_told(error, cx),
            });
        })
        .detach();
    }

    fn ask_remove_compatible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = &self.dictation.config;
        let lines = vec![
            Line::Item(config.compatible_base_url.clone()),
            Line::Item(config.compatible_model.clone()),
            Line::Item(tr("Its saved API key is removed too.").to_owned()),
        ];
        let remove = Choice::new("compatible-remove", "Remove", true, |this, window, cx| {
            let _ = this
                .dictation
                .secrets
                .clear_entry(&attributes(&COMPATIBLE_KEY));
            for name in ["voice.compatible_base_url", "voice.compatible_model"] {
                this.put_setting(name, None, window, cx);
            }
            if let Some(fields) = this.dictation.cloud.fields.clone() {
                for field in &fields[1..] {
                    field.update(cx, |field, cx| field.set_value("", window, cx));
                }
            }
        });
        let title = tr("Remove OpenAI-compatible provider").to_owned();
        let asked = Confirmation::new(title, lines, vec![remove], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn cloud_button(
        id: &'static str,
        label: &'static str,
        press: fn(&mut Self, &mut Window, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> Div {
        let button = Button::new(id)
            .label(tr(label))
            .small()
            .on_click(cx.listener(move |this, _, window, cx| press(this, window, cx)));
        div().debug_selector(move || id.to_owned()).child(button)
    }

    /// The name of a model, or that it is the one in use.
    fn cloud_choice(&self, id: &'static str, model: &'static str, cx: &Context<Self>) -> Div {
        if self.dictation.config.model == model {
            return div().child(tr("Selected"));
        }
        let button = Button::new(id)
            .label(tr("Use"))
            .ghost()
            .small()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.put_setting("voice.model", Some(model.into()), window, cx);
            }));
        div().debug_selector(move || id.to_owned()).child(button)
    }

    /// The services in the settings of Voice.
    pub(super) fn cloud_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some([key, base, model, other_key]) = &self.dictation.cloud.fields else {
            return Vec::new();
        };
        let muted = cx.theme().muted_foreground;
        let block = || div().flex().flex_col().gap_2().px_4().py_3();
        let field = |id: &'static str, input: &Entity<InputState>| {
            div()
                .flex_1()
                .debug_selector(move || id.to_owned())
                .child(Input::new(input))
        };
        let openai = block()
            .child(tr("OpenAI transcription"))
            .child(
                div()
                    .text_color(muted)
                    .child(tr("Sends your audio to OpenAI.")),
            )
            .child(self.cloud_choice("openai-use", cloud::OPENAI, cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(field("openai-key-field", key))
                    .child(Self::cloud_button(
                        "openai-key-save",
                        "Save",
                        Self::save_openai_key,
                        cx,
                    ))
                    .when(self.dictation.cloud.saved, |row| {
                        row.child(Self::cloud_button(
                            "openai-key-forget",
                            "Remove",
                            Self::ask_remove_openai_key,
                            cx,
                        ))
                    }),
            );
        let kept = !self.dictation.config.compatible_base_url.is_empty();
        let other = block()
            .child(tr("OpenAI-compatible provider"))
            .child(div().text_color(muted).child(tr(
                "Audio goes here only when you select the OpenAI-compatible model. Supports Groq, Mistral, OpenAI and local servers.",
            )))
            .child(self.cloud_choice("compatible-use", cloud::COMPATIBLE, cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(field("compatible-base-field", base))
                    .child(field("compatible-model-field", model)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(field("compatible-key-field", other_key))
                    .child(Self::cloud_button(
                        "compatible-save",
                        "Save",
                        Self::save_compatible,
                        cx,
                    ))
                    .when(kept, |row| {
                        row.child(Self::cloud_button(
                            "compatible-forget",
                            "Remove",
                            Self::ask_remove_compatible,
                            cx,
                        ))
                    }),
            )
            .children(self.dictation.cloud.said.clone());
        vec![openai.into_any_element(), other.into_any_element()]
    }
}
