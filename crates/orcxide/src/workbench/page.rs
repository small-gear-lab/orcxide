//! What the pages that take the whole window share: a heading with the count and the way to ask again, and what
//! stands there when there is nothing to list.

use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

use super::Overlay;
use super::Workbench;
use crate::i18n::tr;

impl Workbench {
    pub(super) fn page_heading(title: &'static str, count: usize, cx: &Context<Self>) -> Div {
        let again = div()
            .id("page-reload")
            .cursor_pointer()
            .text_sm()
            .child(tr("Reload"))
            .on_click(cx.listener(|this, _, window, cx| this.reload_page(window, cx)));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .pb_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(count.to_string()),
            )
            .child(div().flex_1())
            .child(again)
    }

    /// Show the page anew, which reads or asks for its list again.
    fn reload_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Some(Overlay::Tasks)) && self.projects.shown {
            self.refresh_projects(window, cx);
            return;
        }
        match self.overlay.take() {
            Some(Overlay::Tasks) => self.toggle_tasks(window, cx),
            Some(Overlay::Automations) => self.toggle_automations(window, cx),
            Some(Overlay::Skills) => self.toggle_skills(window, cx),
            other => self.overlay = other,
        }
    }
}

/// What is said in the middle of a page with nothing to list.
pub(super) fn nothing(said: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .justify_center()
        .py_12()
        .text_color(cx.theme().muted_foreground)
        .child(said)
}
