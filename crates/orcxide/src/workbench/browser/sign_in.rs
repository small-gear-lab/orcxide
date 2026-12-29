//! The sign-in that a server or a proxy asks for, over the page.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/browser-pane/page-prompts/browser-http-auth-prompt.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Fields;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

impl Workbench {
    /// "Sign in": who the server at `origin` is told the person is.
    pub(super) fn sign_in_view(
        fields: &Fields,
        origin: &str,
        again: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let line = |said: String| div().text_color(cx.theme().muted_foreground).child(said);
        let field = |label: &'static str,
                     input: &Entity<gpui_kit::component::input::InputState>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(tr(label))
                .child(Input::new(input))
        };
        let act = |id: &'static str, label: &'static str, accept: bool| {
            button(id, tr(label), accept, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.answer_dialog(accept, window, cx);
                }))
        };
        div()
            .id("browser-sign-in")
            .debug_selector(|| "browser-sign-in".to_owned())
            .track_focus(&fields.dialog)
            .occlude()
            .absolute()
            .top_2()
            .left_2()
            .right_2()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().ring)
            // Enter in a field signs in, which the field says itself; Escape cancels.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.answer_dialog(false, window, cx);
                }
            }))
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("Sign in")))
            .child(line(trf(
                "{} is asking for a username and password.",
                &[origin],
            )))
            .when(origin.starts_with("http:"), |view| {
                view.child(line(
                    tr("Your connection to this site isn't private.").to_owned(),
                ))
            })
            .when(again, |view| {
                view.child(line(
                    tr("That username or password didn't work.").to_owned(),
                ))
            })
            .child(field("Username", &fields.username))
            .child(field("Password", &fields.password))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(act("browser-sign-in-cancel", "Cancel", false))
                    .child(act("browser-sign-in-ok", "Sign in", true)),
            )
    }
}
