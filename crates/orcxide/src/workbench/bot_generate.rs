//! Making a picture of a bot from a description: the field under the mascots, the run, and the picture it made, which
//! is taken or thrown away.
//!
//! The wording follows Orca's `AvatarGenerateFieldNote.tsx`; see `avatar_generation.rs` for the run itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::Bot;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use crate::avatar_generation::{Codex, Failure, Ready};
use crate::i18n::{tr, trf};

/// The one picture that is being made or waits to be taken.
pub(super) struct Making {
    /// The folder of the bot it is for.
    folder: String,
    run: Run,
}

enum Run {
    Running(Arc<AtomicBool>),
    Made(Vec<u8>),
    Failed(Failure),
}

/// What the window knows of making pictures.
pub(super) struct Generation {
    pub(super) codex: Codex,
    /// Asked each time the mascots are opened.
    pub(super) ready: Option<Ready>,
    making: Option<Making>,
}

impl Generation {
    pub(super) fn new() -> Self {
        Self {
            codex: Codex::of_user(),
            ready: None,
            making: None,
        }
    }
}

fn said(failure: Failure) -> String {
    let words = match failure {
        Failure::SignedOut => "{} isn't signed in. Sign in to it, then try again.",
        Failure::UsageLimit => "{} hit its usage limit. Try again later.",
        Failure::NoImage => "{} didn't make an image. Try rewording your description.",
        Failure::TimedOut => "{} took too long. Try again.",
        Failure::Failed | Failure::Canceled => "{} couldn't make an image. Try again.",
    };
    trf(words, &["Codex"])
}

fn button(id: &'static str, label: &'static str) -> Button {
    Button::new(id).small().label(tr(label))
}

fn marked(id: &'static str, button: Button) -> Div {
    div().debug_selector(move || id.to_owned()).child(button)
}

impl Workbench {
    /// Ask whether pictures can be made, which starts a program.
    pub(super) fn check_generation(&self, cx: &Context<Self>) {
        let codex = self.bots.generation.codex.clone();
        let asked = cx.background_spawn(async move { codex.ready() });
        cx.spawn(async move |this, cx| {
            let ready = asked.await;
            let _ = this.update(cx, |this, cx| {
                this.bots.generation.ready = Some(ready);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn generate_picture(
        &mut self,
        folder: String,
        description: String,
        cx: &mut Context<Self>,
    ) {
        if description.trim().is_empty() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.bots.generation.making = Some(Making {
            folder,
            run: Run::Running(stop.clone()),
        });
        let codex = self.bots.generation.codex.clone();
        let flag = stop.clone();
        let made = cx.background_spawn(async move { codex.make(&description, &flag) });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let _ = this.update(cx, |this, cx| {
                // One that was stopped is nobody's any more.
                let Some(making) = &mut this.bots.generation.making else {
                    return;
                };
                if matches!(&making.run, Run::Running(of) if Arc::ptr_eq(of, &stop)) {
                    making.run = match made {
                        Ok(bytes) => Run::Made(bytes),
                        Err(failure) => Run::Failed(failure),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_generation(&mut self, cx: &mut Context<Self>) {
        if let Some(Making {
            run: Run::Running(stop),
            ..
        }) = self.bots.generation.making.take()
        {
            stop.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    /// Make the picture that was made the bot's own.
    fn use_made_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Making {
            run: Run::Made(bytes),
            ..
        }) = &self.bots.generation.making
        else {
            return;
        };
        let bytes = bytes.clone();
        self.replace_picture_then(
            move |store, folder| {
                let kind = if bytes.starts_with(b"\x89PNG") {
                    "png"
                } else {
                    "jpg"
                };
                store.set_picture_bytes(folder, kind, &bytes)
            },
            // Kept until here: agreeing to replace a picture may still be declined.
            |this| this.bots.generation.making = None,
            window,
            cx,
        );
    }

    fn ask_made_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = tr("Throw away the generated picture?").to_owned();
        let lines = vec![Line::Warning(
            tr("The picture that was made is lost.").to_owned(),
        )];
        let discard = Choice::new("discard-picture", "Discard", true, |this, _, cx| {
            this.bots.generation.making = None;
            cx.notify();
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![discard], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The field of a description under the mascots of `bot`, or what has come of it.
    pub(super) fn generate_row(
        &self,
        bot: &Bot,
        field: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let generation = &self.bots.generation;
        let making = generation.making.as_ref();
        let own = making.filter(|making| making.folder == bot.folder);
        let row = || div().flex().items_center().gap_2();
        let note = |text: String| {
            div()
                .debug_selector(|| "generate-note".to_owned())
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        match own.map(|making| &making.run) {
            Some(Run::Running(_)) => {
                let cancel = button("generate-cancel", "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_generation(cx)));
                let running = row().child(note(tr("Generating…").to_owned()));
                return Some(running.child(marked("generate-cancel", cancel)));
            }
            Some(Run::Made(bytes)) => return Some(Self::made_row(bytes, cx)),
            _ => {}
        }
        // Another bot's picture is not thrown away for this one.
        if making.is_some_and(|making| !matches!(making.run, Run::Failed(_))) {
            return None;
        }
        let failed = own.and_then(|making| match making.run {
            Run::Failed(failure) => Some(said(failure)),
            _ => None,
        });
        match generation.ready? {
            Ready::No => return None,
            Ready::SignedOut => return Some(div().child(note(said(Failure::SignedOut)))),
            Ready::Yes => {}
        }
        let folder = bot.folder.clone();
        let typed = field.clone();
        let generate =
            button("generate", "Generate").on_click(cx.listener(move |this, _, _, cx| {
                let description = typed.read(cx).value().trim().to_owned();
                this.generate_picture(folder.clone(), description, cx);
            }));
        let asked = row()
            .child(div().w_64().child(Input::new(field).small()))
            .child(marked("generate", generate));
        let column = div().flex().flex_col().gap_1().child(asked);
        Some(column.children(failed.map(note)))
    }

    /// The picture that was made, to be taken or thrown away.
    fn made_row(bytes: &[u8], cx: &Context<Self>) -> Div {
        let format = if bytes.starts_with(b"\x89PNG") {
            ImageFormat::Png
        } else {
            ImageFormat::Jpeg
        };
        let image = Arc::new(Image::from_bytes(format, bytes.to_vec()));
        let take = button("generate-use", "Use this picture")
            .on_click(cx.listener(|this, _, window, cx| this.use_made_picture(window, cx)));
        let discard = button("generate-discard", "Discard")
            .on_click(cx.listener(|this, _, window, cx| this.ask_made_discard(window, cx)));
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(img(image).size_16().rounded_md())
            .child(marked("generate-use", take))
            .child(marked("generate-discard", discard))
    }
}
