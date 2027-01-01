// The cleanup of dictated text by an agent follows Orca (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/main/speech/dictation-cleanup-service.ts
//   src/shared/speech/dictation/dictation-cleanup.ts
//   src/renderer/src/components/settings/voice/
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Dictated text that an agent tidies up before it lands, once the user agreed to send it there.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::source_ai::ActionId;
use orcxide_core::{cleaned_dictation, cleanup_prompt};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dictation::Target;
use super::draft::Writer;
use crate::i18n::{tr, trf};

/// Past this the text lands as heard; the agent is stopped.
const SECONDS: u32 = 10;

impl Workbench {
    fn cleanup_writer(&self) -> Writer {
        let directory = self.workspace().path.clone();
        let repository = directory
            .as_deref()
            .and_then(|path| self.sidebar.repository_holding(path));
        self.writer(ActionId::DictationCleanup, repository.as_deref())
    }

    /// Whether the agent that would be asked now is the one the user agreed to.
    pub(super) fn cleanup_agreed(&self) -> bool {
        let agreed = self.dictation.config.ai_cleanup_agent.as_ref();
        agreed.is_some_and(|agent| *agent == self.cleanup_writer().name())
    }

    /// Deliver the text, cleaned up first where that is on.
    pub(super) fn clean_then_deliver(
        &mut self,
        target: Target,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.cleanup_agreed() {
            self.deliver(target, text, window, cx);
            return;
        }
        let writer = self.cleanup_writer();
        let config = &self.dictation.config;
        let terms = self.dictation_terms();
        let terms: Vec<&str> = terms.iter().map(|term| term.term.as_str()).collect();
        let prompt = cleanup_prompt(
            &text,
            &config.ai_cleanup_instructions,
            &config.correction_word,
            &terms,
        );
        let limit = self.dictation.second * SECONDS;
        self.dictation.cleaning = true;
        cx.notify();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let asked = cx.background_spawn(async move {
            // One folder for every run, so the agent reads no project.
            let folder = std::env::temp_dir().join("orcxide-dictation-cleanup");
            let _ = std::fs::create_dir_all(&folder);
            writer.ask_unless(&folder, &prompt, Some(&stopping))
        });
        let timer = cx.background_executor().timer(limit);
        cx.spawn(async move |_, _| {
            timer.await;
            stop.store(true, Ordering::Relaxed);
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let cleaned = asked.await.ok().as_deref().and_then(cleaned_dictation);
            let _ = this.update_in(cx, |this, window, cx| {
                this.dictation.cleaning = false;
                this.deliver(target, cleaned.unwrap_or(text), window, cx);
            });
        })
        .detach();
    }

    fn ask_turn_cleanup_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.cleanup_writer().name();
        let lines = vec![
            Line::Text(trf(
                "Send dictated text to {} for cleanup before inserting it.",
                &[&agent],
            )),
            Line::Item(trf(
                "Sent: {}",
                &[tr(
                    "The dictated text, your vocabulary and your instructions.",
                )],
            )),
            Line::Item(trf(
                "Not sent: {}",
                &[tr("Audio, files, or what’s on screen.")],
            )),
            Line::Item(tr("Text lands a few seconds later.").to_owned()),
        ];
        let agree = Choice::new(
            "cleanup-agree",
            "Turn on",
            false,
            move |this, window, cx| {
                let value = Some(agent.clone().into());
                this.put_setting("voice.ai_cleanup_agent", value, window, cx);
            },
        );
        let title = tr("Turn on AI cleanup?").to_owned();
        let asked = Confirmation::new(title, lines, vec![agree], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// "AI cleanup" in the settings of Voice.
    pub(super) fn dictation_cleanup_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let agent = self.cleanup_writer().name();
        let on = self.cleanup_agreed();
        let (id, label) = if on {
            ("cleanup-turn-off", "Turn off")
        } else {
            ("cleanup-turn-on", "Turn on")
        };
        let button = Button::new(id)
            .label(tr(label))
            .small()
            .on_click(cx.listener(move |this, _, window, cx| {
                if on {
                    this.put_setting("voice.ai_cleanup_agent", None, window, cx);
                } else {
                    this.ask_turn_cleanup_on(window, cx);
                }
            }));
        let block = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .px_4()
            .py_3()
            .child(tr("AI cleanup"))
            .child(div().text_color(muted).child(trf(
                "Send text, never audio, to {} to fix punctuation, numbers and spoken corrections.",
                &[&agent],
            )))
            .child(div().debug_selector(move || id.to_owned()).child(button));
        vec![block.into_any_element()]
    }
}
