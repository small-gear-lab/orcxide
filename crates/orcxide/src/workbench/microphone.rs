// The choice and the test of the microphone and their wording follow Orca (https://github.com/stablyai/orca),
// commit 219953a35ee6:
//   src/renderer/src/components/settings/voice/VoiceMicrophoneSetting.tsx
//   src/renderer/src/components/settings/voice/VoiceMicrophoneTestPanel.tsx
//   src/renderer/src/components/settings/voice/use-voice-microphone-test.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The microphone that dictation listens to, and a try of it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::i18n::{tr, trf};
use crate::speech::{self, Playback, Recording, Source};

/// The longest a try records.
const LONGEST_SECONDS: u32 = 10;

/// What the speech model made of what a try recorded.
enum Heard {
    Listening,
    Text(String),
    Failed,
}

#[derive(Default)]
enum Trial {
    #[default]
    Idle,
    Recording {
        recording: Recording,
        since: Instant,
    },
    Playing {
        playback: Playback,
        since: Instant,
    },
    Done,
    Failed(String),
}

/// What the settings show of the microphone.
#[derive(Default)]
pub(super) struct Microphone {
    /// What there is to choose from, as it was when the settings were opened.
    sources: Vec<Source>,
    trial: Trial,
    /// What the last try recorded.
    samples: Arc<Vec<f32>>,
    heard_speech: bool,
    heard: Option<Heard>,
    /// Numbers the tries, so that what an earlier one still does is dropped.
    run: u64,
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Workbench {
    /// Ask what there is to listen to, or end a try that goes on.
    pub(super) fn microphone_settings(&mut self, open: bool, cx: &Context<Self>) {
        let microphone = &mut self.dictation.microphone;
        microphone.run += 1;
        microphone.trial = Trial::Idle;
        microphone.samples = Arc::default();
        microphone.heard = None;
        if !open {
            return;
        }
        let lister = self.dictation.lister.clone();
        let sources = cx.background_spawn(async move { speech::sources(&lister) });
        cx.spawn(async move |this, cx| {
            let sources = sources.await;
            let _ = this.update(cx, |this, cx| {
                this.dictation.microphone.sources = sources;
                cx.notify();
            });
        })
        .detach();
    }

    /// The chosen microphone, while it is one that is there: else the system's default is listened to.
    pub(super) fn chosen_source(&self) -> Option<String> {
        let chosen = self.dictation.config.microphone.clone()?;
        let sources = speech::sources(&self.dictation.lister);
        sources.iter().any(|s| s.name == chosen).then_some(chosen)
    }

    fn start_trial(&mut self, cx: &mut Context<Self>) {
        if self.dictating() {
            return;
        }
        self.dictation.microphone.run += 1;
        self.dictation.microphone.heard = None;
        self.dictation.microphone.heard_speech = false;
        let source = self.chosen_source();
        match Recording::start(&self.dictation.recorders, source.as_deref()) {
            Ok(recording) => {
                self.dictation.microphone.trial = Trial::Recording {
                    recording,
                    since: Instant::now(),
                };
                self.watch_trial(cx);
            }
            Err(error) => {
                let said = trf("Could not open the microphone. {}", &[&error]);
                self.dictation.microphone.trial = Trial::Failed(said);
            }
        }
        cx.notify();
    }

    /// Show the level and the time as they go, and end what is over.
    fn watch_trial(&self, cx: &Context<Self>) {
        let run = self.dictation.microphone.run;
        let second = self.dictation.second;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(second / 10).await;
                let ends = this.update(cx, |this, cx| {
                    if this.dictation.microphone.run != run {
                        return true;
                    }
                    cx.notify();
                    match &mut this.dictation.microphone.trial {
                        Trial::Recording { since, .. } => {
                            if since.elapsed() >= second * LONGEST_SECONDS {
                                this.end_trial_recording(cx);
                            }
                            false
                        }
                        Trial::Playing { playback, .. } => {
                            if playback.over() {
                                this.dictation.microphone.trial = Trial::Done;
                                return true;
                            }
                            false
                        }
                        Trial::Idle | Trial::Done | Trial::Failed(_) => true,
                    }
                });
                if ends.unwrap_or(true) {
                    return;
                }
            }
        })
        .detach();
    }

    fn end_trial_recording(&mut self, cx: &mut Context<Self>) {
        let trial = std::mem::replace(&mut self.dictation.microphone.trial, Trial::Done);
        let Trial::Recording { recording, .. } = trial else {
            self.dictation.microphone.trial = trial;
            return;
        };
        self.dictation.microphone.heard_speech = recording.meter().spoke.is_some();
        let samples = Arc::new(recording.stop());
        self.dictation.microphone.samples = Arc::clone(&samples);
        if samples.is_empty() {
            cx.notify();
            return;
        }
        self.hear_trial(samples, cx);
        self.play_trial(cx);
    }

    /// Ask the model that is chosen what it heard, when it is there.
    fn hear_trial(&mut self, samples: Arc<Vec<f32>>, cx: &Context<Self>) {
        let Some(model) = self.speech_model() else {
            return;
        };
        self.dictation.microphone.heard = Some(Heard::Listening);
        let run = self.dictation.microphone.run;
        let heard = self.recognize_in_background(model, std::future::ready(samples), cx);
        cx.spawn(async move |this, cx| {
            let heard = heard.await;
            let _ = this.update(cx, |this, cx| {
                this.unload_when_idle(cx);
                if this.dictation.microphone.run != run {
                    return;
                }
                let heard = heard.map_or(Heard::Failed, Heard::Text);
                this.dictation.microphone.heard = Some(heard);
                cx.notify();
            });
        })
        .detach();
    }

    fn play_trial(&mut self, cx: &mut Context<Self>) {
        let samples = Arc::clone(&self.dictation.microphone.samples);
        let playing = Playback::start(&self.dictation.players, &samples);
        self.dictation.microphone.trial = playing.map_or(Trial::Done, |playback| Trial::Playing {
            playback,
            since: Instant::now(),
        });
        self.watch_trial(cx);
        cx.notify();
    }

    fn skip_trial_playback(&mut self, cx: &mut Context<Self>) {
        self.dictation.microphone.trial = Trial::Done;
        cx.notify();
    }

    fn choose_microphone(
        &mut self,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = name.map(toml_edit::Value::from);
        self.put_setting("voice.microphone", value, window, cx);
    }

    /// "Input" in the settings of Voice.
    pub(super) fn microphone_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let microphone = &self.dictation.microphone;
        let chosen = self.dictation.config.microphone.clone();
        let missing = chosen
            .as_ref()
            .is_some_and(|c| microphone.sources.iter().all(|s| &s.name != c));
        let said = if missing {
            trf(
                "{} isn’t connected. Using the system default until it’s back.",
                &[chosen.as_deref().unwrap_or_default()],
            )
        } else {
            tr("Follows your system setting unless you pick one.").to_owned()
        };
        let choice = |id: String, label: String, name: Option<String>, cx: &Context<Self>| {
            let button = Button::new(SharedString::from(id.clone()))
                .label(label)
                .small()
                .selected(chosen == name)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_microphone(name.clone(), window, cx);
                }));
            div().debug_selector(move || id).child(button)
        };
        let choices = std::iter::once(choice(
            "microphone-default".to_owned(),
            tr("System default").to_owned(),
            None,
            cx,
        ))
        .chain(microphone.sources.iter().enumerate().map(|(at, source)| {
            let id = format!("microphone-{at}");
            choice(id, source.label.clone(), Some(source.name.clone()), cx)
        }));
        let block = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(tr("Input"))
            .child(div().text_color(muted).child(said))
            .child(div().flex().flex_wrap().gap_1().children(choices))
            .child(self.trial_view(cx));
        vec![block.into_any_element()]
    }

    fn trial_view(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let microphone = &self.dictation.microphone;
        let second = self.dictation.second;
        let press = |id: &'static str,
                     label: &'static str,
                     run: fn(&mut Self, &mut Context<Self>),
                     cx: &Context<Self>| {
            let button = Button::new(id)
                .label(tr(label))
                .small()
                .on_click(cx.listener(move |this, _, _, cx| run(this, cx)));
            div().debug_selector(move || id.to_owned()).child(button)
        };
        let view = div().flex().flex_col().gap_2().items_start();
        let view = match &microphone.trial {
            Trial::Idle => view.child(press("microphone-test", "Test", Self::start_trial, cx)),
            Trial::Failed(said) => view
                .child(div().text_color(cx.theme().danger).child(said.clone()))
                .child(press("microphone-test", "Test", Self::start_trial, cx)),
            Trial::Recording { recording, since } => {
                let level = recording.meter().level.clamp(0.0, 1.0);
                view.child(trf(
                    "Recording {} of {}",
                    &[&clock(since.elapsed()), &clock(second * LONGEST_SECONDS)],
                ))
                .child(
                    div()
                        .w_full()
                        .h_1()
                        .bg(cx.theme().muted)
                        .child(div().h_full().w(relative(level)).bg(cx.theme().primary)),
                )
                .child(
                    div()
                        .text_color(muted)
                        .child(tr("Say a sentence the way you normally dictate.")),
                )
                .child(press(
                    "microphone-stop",
                    "Stop",
                    Self::end_trial_recording,
                    cx,
                ))
            }
            Trial::Playing { since, .. } => view
                .child(trf("Playing back {}", &[&clock(since.elapsed())]))
                .child(press(
                    "microphone-skip",
                    "Skip",
                    Self::skip_trial_playback,
                    cx,
                )),
            Trial::Done => {
                let level = if microphone.heard_speech {
                    "Level looks good"
                } else {
                    "Very quiet. Check the microphone or move closer."
                };
                view.child(tr(level)).child(
                    div()
                        .flex()
                        .gap_1()
                        .when(!microphone.samples.is_empty(), |row| {
                            row.child(press(
                                "microphone-again",
                                "Play again",
                                Self::play_trial,
                                cx,
                            ))
                        })
                        .child(press(
                            "microphone-test",
                            "Test again",
                            Self::start_trial,
                            cx,
                        )),
                )
            }
        };
        let name =
            speech::model(&self.dictation.config.model).map_or("OpenAI", |model| model.label);
        match &microphone.heard {
            None => view,
            Some(Heard::Listening) => view.child(trf("{} is listening too…", &[name])),
            Some(Heard::Text(text)) if text.is_empty() => {
                view.child(tr("No words. Try speaking louder."))
            }
            Some(Heard::Text(text)) => view
                .child(div().text_color(muted).child(trf("{} heard", &[name])))
                .child(text.clone()),
            Some(Heard::Failed) => {
                view.child(trf("{} couldn’t transcribe the recording.", &[name]))
            }
        }
    }
}
