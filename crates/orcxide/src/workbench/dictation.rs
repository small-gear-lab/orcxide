// How dictation is started and ended, where its text goes, and its wording follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/speech/dictation/dictation-shortcut-mode.ts
//   src/renderer/src/components/dictation/DictationController.tsx
//   src/renderer/src/components/dictation/DictationIndicator.tsx
//   src/renderer/src/components/dictation/DictationPillShell.tsx
//   src/renderer/src/components/dictation/dictation-toasts.ts
//   src/renderer/src/components/dictation/dictation-transcript-delivery.ts
//   src/renderer/src/components/settings/voice/VoiceSpeechModelSection.tsx
//   src/renderer/src/components/settings/voice/VoiceWordsSettings.tsx
//   src/shared/speech/dictation/dictation-silence-stop.ts
//   src/shared/speech/models/voice-model-unload.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Voice dictation: speech from the microphone into the terminal or the message that is being written.

use super::cloud_speech::{COMPATIBLE_KEY, OPENAI_KEY, attributes};
use super::composer::Controls;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{ActiveTheme as _, Disableable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::settings::Section;
use super::{Id, Overlay, Workbench};
use crate::config::{DictationMode, VoiceConfig};
use crate::i18n::{tr, trf};
use orcxide_core::SecretTools;

use crate::speech::cloud::{self, Target as Service};
use crate::speech::live::Phrases;
use crate::speech::{self, Engine, Model, Recording, Run};

/// A release of the key after this long ends what its press began, in the mode `auto`.
const HELD: Duration = Duration::from_millis(400);

type Load = dyn Fn(&Path, bool) -> Result<Arc<Run>, String> + Send + Sync;

/// Where the text goes: where the keys went when the dictation began.
#[derive(Clone)]
pub(super) enum Target {
    Message(Id),
    Pane(Id),
    Clipboard,
    /// The field of a group or of an item.
    Field(Entity<TextareaState>),
}

/// What turns the speech into text.
pub(super) enum Chosen {
    Local(PathBuf),
    OpenAi,
    Compatible { base: String, model: String },
}

enum Phase {
    Idle,
    Listening {
        recording: Recording,
        since: Instant,
        target: Target,
    },
    Transcribing,
    /// Something to tell, and whether the settings help with it.
    Said(String, bool),
}

fn line(text: String) -> Div {
    div().child(text)
}

pub(super) struct Dictation {
    pub(super) config: VoiceConfig,
    /// Where the models are; none where there is no place for the data of the user.
    models: Option<PathBuf>,
    hub: String,
    pub(super) recorders: Vec<Vec<String>>,
    pub(super) players: Vec<Vec<String>>,
    pub(super) lister: Vec<String>,
    /// What asks the services, and where their keys are.
    pub(super) curl: Vec<String>,
    pub(super) secrets: SecretTools,
    pub(super) cloud: super::cloud_speech::Cloud,
    pub(super) microphone: super::microphone::Microphone,
    load: Arc<Load>,
    engine: Arc<Engine>,
    /// Numbers the uses of the model, so that only the last one unloads it.
    used: u64,
    phase: Phase,
    downloading: Option<&'static str>,
    failed: Option<String>,
    pub(super) vocabulary: super::vocabulary::Vocabulary,
    /// The key of the shortcut is still down, so that its repeats are not new presses.
    pressed: bool,
    /// How long a press is one that was held: [`HELD`], but for tests.
    held: Duration,
    /// What a second of silence is: less for tests.
    pub(super) second: Duration,
    /// What a second of a cleanup is timed by, and what is said while it goes on.
    pub(super) cleaning: bool,
    /// Numbers the recordings, so that a watch of an earlier one ends.
    heard: u64,
    /// Said while the text of a dictation that ended by itself is written.
    stopped: Option<String>,
    /// The text of the phrases that ended so far, and whether more speech waits for its text.
    said: String,
    pending: bool,
}

impl Default for Dictation {
    fn default() -> Self {
        Self {
            config: VoiceConfig::default(),
            models: None,
            hub: speech::HUB.to_owned(),
            // Tests must not listen to the room they run in.
            recorders: if cfg!(test) {
                Vec::new()
            } else {
                speech::recorders()
            },
            players: if cfg!(test) {
                Vec::new()
            } else {
                speech::players()
            },
            lister: if cfg!(test) {
                Vec::new()
            } else {
                speech::lister()
            },
            microphone: super::microphone::Microphone::default(),
            // Tests reach no service and no keyring.
            curl: vec![if cfg!(test) { "false" } else { "curl" }.to_owned()],
            secrets: if cfg!(test) {
                SecretTools {
                    secret_tool: "false".into(),
                    ..SecretTools::default()
                }
            } else {
                SecretTools::default()
            },
            cloud: super::cloud_speech::Cloud::default(),
            load: Arc::new(speech::load),
            engine: Arc::default(),
            used: 0,
            phase: Phase::Idle,
            downloading: None,
            failed: None,
            vocabulary: super::vocabulary::Vocabulary::default(),
            pressed: false,
            held: HELD,
            second: Duration::from_secs(1),
            heard: 0,
            stopped: None,
            said: String::new(),
            pending: false,
            cleaning: false,
        }
    }
}

impl Workbench {
    pub fn set_voice(&mut self, config: VoiceConfig) {
        // Another model, none, or another place to run it frees the one that is held.
        if !config.enabled
            || config.model != self.dictation.config.model
            || config.speech_gpu != self.dictation.config.speech_gpu
        {
            self.dictation.engine.unload();
        }
        self.dictation.config = config;
    }

    pub(super) const fn voice_enabled(&self) -> bool {
        self.dictation.config.enabled
    }

    pub fn set_speech_models(&mut self, directory: PathBuf) {
        self.dictation.models = Some(directory);
    }

    /// Stand-ins for the microphone and the engine.
    #[cfg(test)]
    pub(super) fn stand_in_for_speech(
        &mut self,
        recorder: &[&str],
        recognize: impl Fn(&Path, &[f32], &str) -> Result<String, String> + Send + Sync + 'static,
    ) {
        self.dictation.recorders = vec![recorder.iter().map(|&s| s.to_owned()).collect()];
        let recognize = Arc::new(recognize);
        self.dictation.load = Arc::new(move |file, _| {
            let (recognize, file) = (Arc::clone(&recognize), file.to_owned());
            Ok(Arc::new(move |samples: &[f32], language: &str| {
                recognize(&file, samples, language)
            }))
        });
        // A test lets its key go when it gets to it, which on a busy machine is late.
        self.dictation.held = Duration::from_secs(3600);
        self.dictation.second = Duration::from_millis(5);
        self.dictation.players = vec![vec!["true".to_owned()]];
        let listed = r#"[{"name":"stand-in","description":"Stand-in microphone"}]"#;
        self.dictation.lister = ["printf", "%s", listed].map(str::to_owned).to_vec();
    }

    #[cfg(test)]
    pub(super) fn stand_in_for_services(&mut self, curl: &[&str], secrets: SecretTools) {
        self.dictation.curl = curl.iter().map(|&s| s.to_owned()).collect();
        self.dictation.secrets = secrets;
    }

    /// The shortcut: begin, or end what is being heard. Without voice dictation the key is left to whoever else
    /// takes it, as a terminal does.
    pub(super) fn toggle_dictation(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.dictation.config.enabled {
            cx.propagate();
            return;
        }
        if std::mem::replace(&mut self.dictation.pressed, true) {
            return;
        }
        match self.dictation.phase {
            Phase::Listening { .. } => self.finish_dictation(window, cx),
            Phase::Transcribing => {}
            Phase::Idle | Phase::Said(..) => self.start_dictation(window, cx),
        }
    }

    /// The button of a message box, where dictation is not one that is held.
    pub(super) fn click_dictation(&mut self, window: &Window, cx: &mut Context<Self>) {
        match self.dictation.phase {
            Phase::Listening { .. } => self.finish_dictation(window, cx),
            Phase::Transcribing => {}
            Phase::Idle | Phase::Said(..) => self.start_dictation(window, cx),
        }
    }

    pub(super) fn composer_controls(&self) -> Controls {
        let config = &self.dictation.config;
        Controls {
            send_shortcut: self.prefs.chat.send_shortcut,
            queues: self.prefs.chat.queue_follow_ups,
            dictation: config
                .enabled
                .then_some(matches!(self.dictation.phase, Phase::Listening { .. })),
            holds: config.mode == DictationMode::Hold,
        }
    }

    /// A key was let go: the first one after the shortcut is its own, modifiers not being reported as keys.
    pub(super) fn release_dictation(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.dictation.pressed) {
            return;
        }
        let Phase::Listening { since, .. } = self.dictation.phase else {
            return;
        };
        let ends = match self.dictation.config.mode {
            DictationMode::Hold => true,
            DictationMode::Auto => since.elapsed() >= self.dictation.held,
            DictationMode::Toggle => false,
        };
        if ends {
            self.finish_dictation(window, cx);
        }
    }

    fn tell_dictation(&mut self, said: String, help: bool, cx: &mut Context<Self>) {
        self.dictation.phase = Phase::Said(said, help);
        cx.notify();
    }

    /// The chosen model, when its file is there.
    pub(super) fn speech_model(&self) -> Option<Chosen> {
        let config = &self.dictation.config;
        match config.model.as_str() {
            cloud::OPENAI => Some(Chosen::OpenAi),
            cloud::COMPATIBLE => {
                let set =
                    !config.compatible_base_url.is_empty() && !config.compatible_model.is_empty();
                set.then(|| Chosen::Compatible {
                    base: config.compatible_base_url.clone(),
                    model: config.compatible_model.clone(),
                })
            }
            id => {
                let directory = self.dictation.models.as_ref()?;
                let model = speech::model(id)?;
                let there = model.downloaded(directory);
                there.then(|| Chosen::Local(model.path(directory)))
            }
        }
    }

    fn start_dictation(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.speech_model().is_none() {
            let said = tr("No speech model selected. Download one in Settings > Voice.");
            self.tell_dictation(said.to_owned(), true, cx);
            return;
        }
        let field = self.focused_bot_field(window, cx).map(Target::Field);
        let target = field.unwrap_or_else(|| match (self.overlay, self.active_pane()) {
            // A terminal beside the chat takes the words itself.
            (Some(Overlay::Chat), Some(pane)) if self.chat_in(pane).is_some() => {
                Target::Message(pane)
            }
            (None | Some(Overlay::Chat), Some(pane)) => Target::Pane(pane),
            _ => Target::Clipboard,
        });
        // A try of the microphone ends before it is listened to.
        self.microphone_settings(self.overlay == Some(Overlay::Settings), cx);
        let source = self.chosen_source();
        match Recording::start(&self.dictation.recorders, source.as_deref()) {
            Ok(recording) => {
                let cloud = self.speech_is_cloud();
                if cloud {
                    recording.bound(speech::RATE * speech::CLOUD_SECONDS as usize);
                }
                self.dictation.phase = Phase::Listening {
                    recording,
                    since: Instant::now(),
                    target,
                };
                self.watch_silence(window, cx);
                self.watch_length(window, cx);
                self.show_words(window, cx);
                cx.notify();
            }
            Err(error) => {
                let said = trf("Could not open the microphone. {}", &[&error]);
                self.tell_dictation(said, false, cx);
            }
        }
    }

    /// Whether what is heard is sent to a service.
    fn speech_is_cloud(&self) -> bool {
        matches!(
            self.dictation.config.model.as_str(),
            cloud::OPENAI | cloud::COMPATIBLE
        )
    }

    /// The seconds that the recording goes on for, as the pill shows them.
    fn dictated_seconds(&self, since: Instant) -> u32 {
        let seconds = since.elapsed().as_nanos() / self.dictation.second.as_nanos().max(1);
        u32::try_from(seconds).unwrap_or(u32::MAX)
    }

    /// Count the seconds of the recording in the pill, and end one for a service at its limit.
    fn watch_length(&self, window: &Window, cx: &Context<Self>) {
        let watched = self.dictation.heard;
        let second = self.dictation.second;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(second).await;
                let ends = this.update_in(cx, |this, window, cx| {
                    let Phase::Listening { since, .. } = this.dictation.phase else {
                        return true;
                    };
                    if this.dictation.heard != watched {
                        return true;
                    }
                    cx.notify();
                    let limit = this.speech_is_cloud()
                        && this.dictated_seconds(since) >= speech::CLOUD_SECONDS;
                    if limit {
                        this.dictation.stopped =
                            Some(tr("Dictation stopped at the 10-minute cloud limit.").to_owned());
                        this.finish_dictation(window, cx);
                    }
                    limit
                });
                if ends.unwrap_or(true) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Show the text of each phrase as it ends. Only a model of this machine does that, as a service is asked once.
    fn show_words(&mut self, window: &Window, cx: &Context<Self>) {
        self.dictation.said.clear();
        self.dictation.pending = false;
        let Some(Chosen::Local(file)) = self.speech_model() else {
            return;
        };
        let watched = self.dictation.heard;
        let pause = self.dictation.second / 5;
        cx.spawn_in(window, async move |this, cx| {
            let mut phrases = Phrases::default();
            let mut taken = 0;
            let listening = |this: &Self| {
                let listening = matches!(this.dictation.phase, Phase::Listening { .. });
                listening && this.dictation.heard == watched
            };
            loop {
                cx.background_executor().timer(pause).await;
                let heard = this.update(cx, |this, cx| {
                    let Phase::Listening { recording, .. } = &this.dictation.phase else {
                        return None;
                    };
                    (this.dictation.heard == watched).then(|| {
                        let new = recording.since(taken);
                        taken += new.len();
                        let ended = phrases.push(&new);
                        let pending = phrases.pending() || !ended.is_empty();
                        if this.dictation.pending != pending {
                            this.dictation.pending = pending;
                            cx.notify();
                        }
                        ended
                    })
                });
                let Ok(Some(ended)) = heard else {
                    return;
                };
                for phrase in ended {
                    let text = this.update(cx, |this, cx| {
                        let samples = std::future::ready(Arc::new(phrase));
                        this.recognize_in_background(Chosen::Local(file.clone()), samples, cx)
                    });
                    let Ok(text) = text else {
                        return;
                    };
                    // A failure is told once, when the whole of it is decoded.
                    let text = text.await.unwrap_or_default();
                    let shown = this.update(cx, |this, cx| {
                        if !listening(this) {
                            return false;
                        }
                        let text = this.as_written(text);
                        speech::live::append(&mut this.dictation.said, &text);
                        this.dictation.pending = phrases.pending();
                        cx.notify();
                        true
                    });
                    if !matches!(shown, Ok(true)) {
                        return;
                    }
                }
            }
        })
        .detach();
    }

    /// End a dictation that was not held once nobody has spoken for as long as the settings say.
    fn watch_silence(&mut self, window: &Window, cx: &Context<Self>) {
        self.dictation.heard += 1;
        self.dictation.stopped = None;
        let watched = self.dictation.heard;
        let silence = self.dictation.config.stop_after_silence.seconds();
        let Some(seconds) = silence.filter(|_| self.dictation.config.mode != DictationMode::Hold)
        else {
            return;
        };
        let long = self.dictation.second * seconds;
        let pause = (long / 8).min(Duration::from_millis(500));
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(pause).await;
                let ends = this.update_in(cx, |this, window, cx| {
                    let Phase::Listening {
                        recording, since, ..
                    } = &this.dictation.phase
                    else {
                        return true;
                    };
                    if this.dictation.heard != watched {
                        return true;
                    }
                    // Keys that are held count as speech.
                    let spoke = recording.meter().spoke.unwrap_or(*since).max(*since);
                    if this.dictation.pressed || spoke.elapsed() < long {
                        return false;
                    }
                    this.dictation.stopped = Some(trf(
                        "Stopped after {} seconds of silence",
                        &[&seconds.to_string()],
                    ));
                    this.finish_dictation(window, cx);
                    true
                });
                if ends.unwrap_or(true) {
                    return;
                }
            }
        })
        .detach();
    }

    fn cancel_dictation(&mut self, cx: &mut Context<Self>) {
        self.dictation.phase = Phase::Idle;
        cx.notify();
    }

    fn finish_dictation(&mut self, window: &Window, cx: &mut Context<Self>) {
        let phase = std::mem::replace(&mut self.dictation.phase, Phase::Transcribing);
        let Phase::Listening {
            recording, target, ..
        } = phase
        else {
            self.dictation.phase = phase;
            return;
        };
        cx.notify();
        let Some(model) = self.speech_model() else {
            let said = tr("Speech model not ready. Download it in Settings > Voice.");
            self.tell_dictation(said.to_owned(), true, cx);
            return;
        };
        let heard = self.recognize_in_background(
            model,
            cx.background_spawn(async move { Arc::new(recording.stop()) }),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let heard = heard.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.unload_when_idle(cx);
                match heard {
                    Ok(text) if text.is_empty() => {
                        this.tell_dictation(tr("No speech detected.").to_owned(), false, cx);
                    }
                    Ok(text) => this.deliver_heard(target, text, window, cx),
                    Err(error) => {
                        this.tell_dictation(trf("Dictation failed: {}", &[&error]), false, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(super) const fn dictating(&self) -> bool {
        matches!(
            self.dictation.phase,
            Phase::Listening { .. } | Phase::Transcribing
        )
    }

    /// What the chosen model makes of the samples.
    pub(super) fn recognize_in_background(
        &mut self,
        chosen: Chosen,
        samples: impl Future<Output = Arc<Vec<f32>>> + Send + 'static,
        cx: &Context<Self>,
    ) -> Task<Result<String, String>> {
        let (load, engine) = (
            Arc::clone(&self.dictation.load),
            Arc::clone(&self.dictation.engine),
        );
        // What is used now is not unloaded by what waited for it to be idle.
        self.dictation.used += 1;
        let language = self.dictation.config.language.clone();
        let gpu = self.dictation.config.speech_gpu;
        let (curl, secrets) = (self.dictation.curl.clone(), self.dictation.secrets.clone());
        let terms = self.dictation_terms();
        let words: Vec<String> = terms.into_iter().map(|term| term.term).collect();
        cx.background_spawn(async move {
            let samples = samples.await;
            if samples.is_empty() {
                return Ok(String::new());
            }
            let service = match chosen {
                Chosen::Local(file) => {
                    let loaded = engine.model(&file, |file| load(file, gpu))?;
                    let mut text = String::new();
                    for part in speech::live::parts(&samples) {
                        speech::live::append(&mut text, &loaded(part, &language)?);
                    }
                    return Ok(text);
                }
                Chosen::OpenAi => {
                    let key = secrets.lookup_entry(&attributes(&OPENAI_KEY))?;
                    Service::openai(key)
                }
                Chosen::Compatible { base, model } => {
                    // A local server may take no key.
                    let key = secrets.lookup_entry(&attributes(&COMPATIBLE_KEY));
                    Service::compatible(&base, &model, key.unwrap_or_default())?
                }
            };
            let curl: Vec<&str> = curl.iter().map(String::as_str).collect();
            cloud::transcribe(&curl, &service, &samples, &language, &words)
        })
    }

    /// What was heard, as the settings have it written.
    fn as_written(&self, heard: String) -> String {
        let config = &self.dictation.config;
        let languages = speech::model(&config.model).map(|model| model.languages(&config.language));
        let languages = languages.unwrap_or_default();
        let heard = if config.remove_filler_words {
            orcxide_core::remove_filler_words(&heard, &languages)
        } else {
            heard
        };
        let terms = self.dictation_terms();
        if terms.is_empty() {
            return heard;
        }
        orcxide_core::spell_terms(
            &heard,
            &terms,
            &languages,
            super::vocabulary::common_words(),
        )
    }

    /// The vocabulary for where the keys are: that of the project of the workspace, then the personal one.
    pub(super) fn dictation_terms(&self) -> Vec<orcxide_core::Term> {
        let workspace = self.workspace().path.as_ref();
        let project = workspace.and_then(|path| {
            self.sidebar.projects.iter().find(|project| {
                project.repository.path == *path
                    || project.worktrees.iter().any(|w| w.path == *path)
            })
        });
        let own = project.map_or(&[][..], |p| &p.repository.settings.dictation_terms);
        let name = project
            .filter(|_| self.dictation.config.repo_name_hint)
            .map(|p| p.repository.name.as_str());
        orcxide_core::terms_for(&self.dictation.config.dictation_terms, own, name)
    }

    fn deliver_heard(
        &mut self,
        target: Target,
        heard: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.as_written(heard);
        // All of it may have been sounds.
        if text.is_empty() {
            self.tell_dictation(tr("No speech detected.").to_owned(), false, cx);
        } else {
            self.clean_then_deliver(target, text, window, cx);
        }
    }

    /// Free the model once it was not used for as long as the settings say.
    pub(super) fn unload_when_idle(&self, cx: &Context<Self>) {
        let Some(minutes) = self.dictation.config.keep_model_loaded.minutes() else {
            return;
        };
        if minutes == 0 {
            self.dictation.engine.unload();
            return;
        }
        let used = self.dictation.used;
        cx.spawn(async move |this, cx| {
            let idle = Duration::from_mins(minutes);
            cx.background_executor().timer(idle).await;
            let _ = this.update(cx, |this, _| {
                if this.dictation.used == used {
                    this.dictation.engine.unload();
                }
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub(super) fn speech_model_loaded(&self) -> bool {
        self.dictation.engine.loaded()
    }

    pub(super) fn deliver(
        &mut self,
        target: Target,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dictation.phase = Phase::Idle;
        match target {
            Target::Message(pane) => {
                if let Some(chat) = self.chat_in(pane) {
                    let input = chat.composer.input.clone();
                    input.update(cx, |input, cx| input.insert(text.clone(), window, cx));
                    cx.notify();
                    return;
                }
            }
            Target::Pane(pane) => {
                if let Some(pane) = self.panes.get(&pane) {
                    pane.view.read(cx).paste(&text);
                    cx.notify();
                    return;
                }
            }
            Target::Field(field) => {
                field.update(cx, |field, cx| field.insert(text, window, cx));
                cx.notify();
                return;
            }
            Target::Clipboard => {}
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let said = tr("No text field was focused, so dictation was copied to the clipboard.");
        self.tell_dictation(said.to_owned(), false, cx);
    }

    /// What the pill says while it listens: the words so far, whose end is what is seen, and the time.
    fn listening_line(&self, since: Instant, cx: &Context<Self>) -> Div {
        let (said, pending) = (&self.dictation.said, self.dictation.pending);
        let words = if said.is_empty() && !pending {
            line(tr("Listening…").to_owned())
        } else {
            // The dots stand for speech whose text is still to come.
            let text = if pending {
                format!("{said} …")
            } else {
                said.clone()
            };
            div()
                .debug_selector(|| "dictation-words".to_owned())
                .max_w_96()
                .flex()
                .justify_end()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(div().flex_none().child(text))
        };
        let seconds = self.dictated_seconds(since);
        let last_minute = self.speech_is_cloud() && seconds >= speech::CLOUD_SECONDS - 60;
        let time = format!("{}:{:02}", seconds / 60, seconds % 60);
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(words)
            .child(
                div()
                    .text_color(if last_minute {
                        cx.theme().warning
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(time),
            )
            .when(last_minute, |line| line.child(tr("One minute left.")))
    }

    /// What is shown over the window while dictating, and what went wrong.
    pub(super) fn dictation_pill(&self, cx: &Context<Self>) -> Option<Div> {
        let button = |id: &'static str, label: &'static str| {
            Button::new(id)
                .label(tr(label))
                .debug_selector(move || id.to_owned())
        };
        let (said, buttons) = match &self.dictation.phase {
            Phase::Idle => return None,
            Phase::Listening { since, .. } => (
                self.listening_line(*since, cx),
                vec![
                    button("dictation-finish", "Finish")
                        .primary()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.finish_dictation(window, cx);
                        })),
                    button("dictation-cancel", "Cancel")
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_dictation(cx))),
                ],
            ),
            Phase::Transcribing => {
                let stopped = self.dictation.stopped.clone();
                let said = if self.dictation.cleaning {
                    tr("Cleaning up…").to_owned()
                } else {
                    stopped.unwrap_or_else(|| tr("Finishing…").to_owned())
                };
                (line(said), Vec::new())
            }
            Phase::Said(said, help) => {
                let settings = help.then(|| {
                    button("dictation-settings", "Open Settings")
                        .primary()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dictation.phase = Phase::Idle;
                            this.open_settings_at(Section::Voice, window, cx);
                        }))
                });
                let dismiss = button("dictation-dismiss", "Dismiss")
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_dictation(cx)));
                (
                    line(said.clone()),
                    settings.into_iter().chain([dismiss]).collect(),
                )
            }
        };
        let pill = div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .rounded_full()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_sm()
            .child(said)
            .children(buttons);
        Some(
            div()
                .absolute()
                .bottom_10()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(pill),
        )
    }

    fn download_speech_model(
        &mut self,
        model: &'static Model,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = self.dictation.models.clone() else {
            return;
        };
        if self.dictation.downloading.is_some() {
            return;
        }
        self.dictation.downloading = Some(model.id);
        self.dictation.failed = None;
        cx.notify();
        let hub = self.dictation.hub.clone();
        let fetched = cx.background_spawn(async move { model.download(&hub, &directory) });
        cx.spawn_in(window, async move |this, cx| {
            let fetched = fetched.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.dictation.downloading = None;
                match fetched {
                    // The first model that is there is the one that is used.
                    Ok(()) if this.speech_model().is_none() => {
                        this.use_speech_model(model, window, cx);
                    }
                    Ok(()) => {}
                    Err(_) => this.dictation.failed = Some(tr("Failed to download model.").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn use_speech_model(&mut self, model: &Model, window: &mut Window, cx: &mut Context<Self>) {
        self.put_setting("voice.model", Some(model.id.into()), window, cx);
    }

    fn delete_speech_model(&mut self, model: &Model, cx: &mut Context<Self>) {
        let deleted = self
            .dictation
            .models
            .as_ref()
            .map(|directory| model.delete(directory));
        if matches!(deleted, Some(Err(_))) {
            self.dictation.failed = Some(tr("Failed to delete model.").into());
        }
        cx.notify();
    }

    fn speech_model_row(&self, model: &'static Model, cx: &Context<Self>) -> Div {
        let there = self
            .dictation
            .models
            .as_ref()
            .is_some_and(|directory| model.downloaded(directory));
        let chosen = self.dictation.config.model == model.id;
        let button = |action: &str, label: &'static str| {
            let id = format!("speech-{action}-{}", model.id);
            Button::new(SharedString::from(id.clone()))
                .label(tr(label))
                .debug_selector(move || id)
        };
        let mut controls = Vec::new();
        if there {
            if !chosen {
                controls.push(button("use", "Use").primary().on_click(cx.listener(
                    move |this, _, window, cx| this.use_speech_model(model, window, cx),
                )));
            }
            controls.push(
                button("delete", "Delete").ghost().on_click(
                    cx.listener(move |this, _, _, cx| this.delete_speech_model(model, cx)),
                ),
            );
        } else if self.dictation.downloading == Some(model.id) {
            controls.push(button("wait", "Downloading…").disabled(true));
        } else {
            controls.push(button("download", "Download").on_click(cx.listener(
                move |this, _, window, cx| this.download_speech_model(model, window, cx),
            )));
        }
        let mut about = format!("{} MB · {}", model.size / 1_000_000, model.licence);
        if chosen && there {
            about = format!("{about} · {}", tr("Selected"));
        }
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex_1()
                    .child(model.label)
                    .child(div().text_color(cx.theme().muted_foreground).child(about)),
            )
            .children(controls)
    }

    /// The models in the settings of Voice, under its switches.
    pub(super) fn speech_model_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let heading = div()
            .px_4()
            .py_3()
            .child(tr("Speech model"))
            .child(div().text_color(cx.theme().muted_foreground).child(tr(
                "Download a local speech model to keep audio on this computer.",
            )))
            .when_some(self.dictation.failed.clone(), |line, failed| {
                line.child(div().text_color(cx.theme().danger).child(failed))
            });
        std::iter::once(heading)
            .chain(
                speech::MODELS
                    .iter()
                    .map(|model| self.speech_model_row(model, cx)),
            )
            .map(IntoElement::into_any_element)
            .collect()
    }
}
