//! The name of a bot, typed where its row shows it, as in Orca.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

use super::Workbench;
use super::bots::said;

/// The name of a bot while it is typed.
pub(super) struct Renaming {
    pub(super) folder: String,
    input: Entity<InputState>,
    _events: Subscription,
}

impl Workbench {
    /// Turn the name in the row of the bot into a field.
    pub(super) fn rename_bot_in_place(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self.bots.list.iter().find(|bot| bot.folder == folder) else {
            return;
        };
        let name = bot.name.clone();
        self.rename_row_in_place(folder, &name, window, cx);
    }

    /// Turn the name in the row of `key`, a bot or a group, into a field.
    pub(super) fn rename_row_in_place(
        &mut self,
        key: &str,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = name.to_owned();
        // From a face on the folded heading: the row that holds the field shows first.
        if self.bots_folded() {
            self.fold_bots(false);
        }
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                this.keep_bot_name(cx);
                this.focus_active(window, cx);
            }
            InputEvent::Blur => this.keep_bot_name(cx),
            InputEvent::Change | InputEvent::Focus => {}
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.bots.renaming = Some(Renaming {
            folder: key.to_owned(),
            input,
            _events: events,
        });
        cx.notify();
    }

    fn keep_bot_name(&mut self, cx: &mut Context<Self>) {
        let Some(renaming) = self.bots.renaming.take() else {
            return;
        };
        let typed = renaming.input.read(cx).value().trim().to_owned();
        if let Some(id) = renaming.folder.strip_prefix("group:") {
            let id = id.parse().unwrap_or_default();
            let kept = self
                .bots
                .shown()
                .filter(|_| {
                    let had = self.group(id).map(|group| group.name.as_str());
                    !typed.is_empty() && had != Some(typed.as_str())
                })
                .map(|store| store.groups().rename(id, &typed));
            if let Some(Err(error)) = kept {
                self.sidebar.report(error);
            }
            self.read_groups();
            cx.notify();
            return;
        }
        let kept = self.bots.shown().and_then(|store| {
            let bot = store.get(&renaming.folder).ok()?;
            // A name that was only looked at renames nothing.
            (!typed.is_empty() && typed != bot.name)
                .then(|| store.change(&renaming.folder, &typed, bot.settings))
        });
        if let Some(Err(error)) = kept {
            self.sidebar.report(said(&error));
        }
        self.read_bots();
        self.read_bot_page(cx);
        cx.notify();
    }

    /// Whether the name of the row of `key` is being typed.
    pub(super) fn renaming_row(&self, key: &str) -> bool {
        let renaming = self.bots.renaming.as_ref();
        renaming.is_some_and(|renaming| renaming.folder == key)
    }

    /// The field that stands for the name of the row of `key` while it is typed.
    pub(super) fn row_name_field(&self, key: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let renaming = self.bots.renaming.as_ref();
        let renaming = renaming.filter(|renaming| renaming.folder == key)?;
        Some(
            div()
                .id("bot-name-field")
                .debug_selector(|| "bot-name-field".to_owned())
                .flex_1()
                .min_w_0()
                // A click in the field is not one of the row.
                .on_click(|_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_action(cx.listener(
                    |this, _: &gpui_kit::component::input::Escape, window, cx| {
                        this.bots.renaming = None;
                        this.focus_active(window, cx);
                        cx.notify();
                    },
                ))
                .child(Input::new(&renaming.input).xsmall())
                .into_any_element(),
        )
    }
}
