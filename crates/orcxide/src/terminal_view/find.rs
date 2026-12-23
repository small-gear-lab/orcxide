//! The search field over the terminal: Enter goes to older matches, Shift+Enter to newer ones, Escape closes it.

use crate::i18n::tr;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use orcxide_terminal::Towards;

use super::TerminalView;

pub(super) struct Find {
    input: Entity<InputState>,
    /// The last search found nothing.
    missed: bool,
    _events: Subscription,
}

impl TerminalView {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let find = self.find.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
            let events = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { shift, .. } = event {
                    this.find_next(
                        if *shift {
                            Towards::Newer
                        } else {
                            Towards::Older
                        },
                        cx,
                    );
                }
            });
            Find {
                input,
                missed: false,
                _events: events,
            }
        });
        find.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn find_next(&mut self, towards: Towards, cx: &mut Context<Self>) {
        let (Some(session), Some(find)) = (&self.session, &mut self.find) else {
            return;
        };
        let text = find.input.read(cx).value();
        find.missed = !text.is_empty() && !session.search(&text, towards);
        cx.notify();
    }

    pub(super) fn find_bar(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let find = self.find.as_ref()?;
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .p_1()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_find(window, cx);
                    }
                }))
                .child(div().w_64().child(Input::new(&find.input)))
                .children(find.missed.then(|| tr("No match"))),
        )
    }
}
