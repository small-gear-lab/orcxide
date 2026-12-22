//! orcxide: for now a window with one text field, to check GPUI and Japanese input on Wayland.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::*;

struct Workbench {
    input: Entity<InputState>,
}

impl Workbench {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("日本語を入力"));
        input.update(cx, |input, cx| input.focus(window, cx));
        Self { input }
    }
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let value = self.input.read(cx).value();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child(Input::new(&self.input))
            // The value includes the text that the input method is still composing.
            .child(format!("Value: {value}"))
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                app_id: Some("orcxide".to_owned()),
                titlebar: Some(TitlebarOptions {
                    title: Some("orcxide".into()),
                    ..TitlebarOptions::default()
                }),
                ..WindowOptions::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Workbench::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}
