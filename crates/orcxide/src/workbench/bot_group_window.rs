//! A group chat in a window of its own. The workbench of the main window keeps the room and its chats; this window
//! only shows it, so a turn is given where the chats are.

use std::collections::BTreeMap;

use gpui_kit::*;

use super::Workbench;

const SIZE: (f32, f32) = (720., 640.);

struct RoomWindow {
    workbench: WeakEntity<Workbench>,
    id: u64,
    _changes: Subscription,
}

impl Render for RoomWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.id;
        let shown = self
            .workbench
            .update(cx, |workbench, cx| workbench.group_view(id, cx));
        div().size_full().children(shown.ok())
    }
}

/// The rooms that have a window of their own, by group.
pub(super) type Popped = BTreeMap<u64, super::bot_groups::Room>;

impl Workbench {
    /// Give the room of the shown group a window of its own.
    pub(super) fn pop_out_group(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.bots.popped.contains_key(&id) {
            return;
        }
        self.bots.main_window = Some(window.window_handle());
        let room = std::mem::take(&mut self.bots.room);
        // What was chosen and attached goes along; the field is made anew in its window.
        self.bots.popped.insert(id, room);
        self.overlay = None;
        self.focus_active(window, cx);
        cx.notify();
        let entity = cx.entity();
        cx.defer(move |cx| {
            let size = size(px(SIZE.0), px(SIZE.1));
            let options = WindowOptions {
                app_id: Some("orcxide".to_owned()),
                titlebar: Some(TitlebarOptions {
                    title: Some("orcxide".into()),
                    ..TitlebarOptions::default()
                }),
                window_bounds: Some(WindowBounds::centered(None, size, cx)),
                ..WindowOptions::default()
            };
            let main = entity.clone();
            let opened = gpui_kit::open_window(options, cx, move |window, cx| {
                main.update(cx, |this, cx| this.move_field(id, window, cx));
                let view = cx.new(|cx| {
                    // It goes with the main window.
                    cx.observe_release_in(&main, window, |_, _, window, _| window.remove_window())
                        .detach();
                    RoomWindow {
                        workbench: main.downgrade(),
                        id,
                        _changes: cx.observe(&main, |_, _, cx| cx.notify()),
                    }
                });
                main.update(cx, |_, cx| {
                    cx.observe_release(&view, move |this, _, cx| {
                        this.bots.popped.remove(&id);
                        cx.notify();
                    })
                    .detach();
                });
                view
            });
            cx.spawn(async move |cx| {
                if let Ok((handle, _)) = opened.await {
                    entity.update(cx, |this, _| this.set_room_window(id, handle));
                }
            })
            .detach();
        });
    }

    /// Do `act` in the main window and bring it to the front.
    pub(super) fn in_main_window(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.with_main_window(window, cx, |this, window, cx| {
            window.activate_window();
            act(this, window, cx);
        });
    }

    /// Do `act` in the main window, from another one.
    pub(super) fn with_main_window(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(main) = self
            .bots
            .main_window
            .filter(|m| *m != window.window_handle())
        else {
            return;
        };
        let entity = cx.entity();
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, cx| {
                entity.update(cx, |this, cx| act(this, window, cx));
            });
        });
    }

    /// The window of a group that has one.
    #[cfg(test)]
    pub(super) fn group_window(&self, id: u64) -> Option<AnyWindowHandle> {
        self.bots
            .popped
            .get(&id)
            .and_then(super::bot_groups::Room::window)
    }
}
