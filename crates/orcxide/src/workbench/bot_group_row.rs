// The row of a group chat beside the bots, its faces, its card and its menu follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/bots/sidebar/rows/BotGroupRow.tsx
//   src/renderer/src/components/bots/sidebar/rows/BotRowWindowMenuItems.tsx
//   src/shared/bots/groups/bot-group-face-layout.ts
//   src/shared/bots/groups/bot-group-status.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The row of a group chat in the list of bots.

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Bot, Group};

use super::rest_card::RestCard;
use super::sidebar::avatar_of;
use super::sidebar_menu::entry;
use super::{Overlay, Workbench, age, now};
use crate::i18n::tr;
use crate::said::Said;
use crate::status::Status;

/// The room a group's faces fill, as wide as the picture of a bot.
const SLOT: f32 = 32.;

/// The last thing said in the group, and who said it.
fn last_line(group: &Group) -> Option<String> {
    let message = group.messages.last()?;
    let who = if message.from.is_some() {
        message.name.as_str()
    } else {
        tr("You")
    };
    let text = Said::Reply(message.text.clone()).body().unwrap_or_default();
    Some(format!("{who}: {text}"))
}

/// Where the circles of a group of `members` lie in a slot 28 wide, back to front: which member, or none for the
/// count of those left out, its left, its top and its width.
fn spots(members: usize) -> Vec<(Option<usize>, f32, f32, f32)> {
    match members {
        0 => Vec::new(),
        1 => vec![(Some(0), 4., 4., 20.)],
        2 => vec![(Some(1), 11., 0., 17.), (Some(0), 0., 10., 18.)],
        more => vec![
            (Some(1), 14., 0., 14.),
            (Some(0), 0., 3., 15.),
            ((more == 3).then_some(2), 5., 15., 13.),
        ],
    }
}

/// The overlapping faces of a group.
fn faces(members: &[&Bot], slot: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let scale = slot / 28.;
    let circles = spots(members.len())
        .into_iter()
        .map(|(member, x, y, size)| {
            let size = px(size * scale);
            let circle = div()
                .absolute()
                .left(px(x * scale))
                .top(px(y * scale))
                .rounded_full()
                .border_1()
                .border_color(theme.sidebar);
            match member {
                Some(at) => circle.child(avatar_of(members[at], size).rounded_full().text_xs()),
                None => circle
                    .size(size)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.muted)
                    .text_color(theme.muted_foreground)
                    .text_size(px(8.))
                    .child(format!("+{}", members.len() - 2)),
            }
        });
    div()
        .relative()
        .flex_none()
        .size(px(slot))
        .children(circles)
}

/// What needs the owner or works, on the corner of the faces of the group of `key`.
fn corner(key: &str, status: Status, cx: &App) -> Div {
    let name = if status == Status::Waiting {
        "asking"
    } else {
        "working"
    };
    let selector = format!("{name}-{key}");
    div()
        .debug_selector(move || selector)
        .absolute()
        .right(px(-4.))
        .bottom(px(-4.))
        .rounded_full()
        .bg(cx.theme().sidebar)
        .child(crate::look::status_mark(status, cx))
}

/// What stands at the end of a row: how many chats wait for the owner, else how long ago something was said.
fn row_end(group: &Group, key: &str, asks: usize, cx: &App) -> Option<Div> {
    let theme = cx.theme();
    if asks > 0 {
        let selector = format!("needing-{key}-{asks}");
        return Some(
            div()
                .debug_selector(move || selector)
                .flex_none()
                .px_1p5()
                .rounded_md()
                .bg(theme.warning.opacity(0.15))
                .text_color(theme.warning)
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(asks.to_string()),
        );
    }
    group.messages.last().map(|message| {
        let since = now().cast_signed() - message.at;
        div()
            .flex_none()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(age(u64::try_from(since).unwrap_or_default()))
    })
}

impl Workbench {
    /// Whether the group has something the owner has not seen, or was marked so.
    pub(super) fn group_unread(&self, group: &Group) -> bool {
        group.unread() || self.bots.layout.unread.contains(&group.row_key())
    }

    /// How many chats of the members, in any room, wait for the owner, and whether one works.
    fn group_status(&self, group: &Group) -> (usize, bool) {
        let chats: Vec<_> = group
            .rooms()
            .flat_map(|room| group.members_in(room))
            .filter_map(|member| member.chat.as_deref())
            .collect();
        let mut waiting = 0;
        let mut working = false;
        for tab in self.workspaces.iter().flat_map(|w| &w.tabs) {
            if tab
                .status_file
                .as_deref()
                .is_some_and(|f| chats.contains(&f))
            {
                waiting += usize::from(tab.status == Some(Status::Waiting));
                working |= tab.status == Some(Status::Working);
            }
        }
        (waiting, working)
    }

    fn members_of<'a>(&'a self, group: &Group) -> Vec<&'a Bot> {
        let members = group.members.iter();
        members.filter_map(|m| self.bot_in(&m.bot)).collect()
    }

    /// The faces before a group chat in the palette, with a dot on them while a member works or asks.
    pub(super) fn palette_faces(&self, id: u64, cx: &App) -> Option<AnyElement> {
        let group = self.bots.groups.iter().find(|group| group.id == id)?;
        let (asks, working) = self.group_status(group);
        let color = (asks > 0)
            .then(|| cx.theme().warning)
            .or_else(|| working.then(|| cx.theme().primary));
        let picture = faces(&self.members_of(group), 20., cx);
        Some(super::bot_faces::with_dot(picture, color, cx))
    }

    pub(super) fn bot_group_row(&self, group: &Group, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let id = group.id;
        let key = group.row_key();
        let shown = self.overlay == Some(Overlay::Group) && self.bots.room.id == id;
        let unread = self.group_unread(group);
        let (asks, working) = self.group_status(group);
        let status = (asks > 0)
            .then_some(Status::Waiting)
            .or_else(|| working.then_some(Status::Working));
        let picture = faces(&self.members_of(group), SLOT, cx)
            .children(status.map(|status| corner(&key, status, cx)));
        let end = row_end(group, &key, asks, cx);
        let name = self.row_name_field(&key, cx).unwrap_or_else(|| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(unread, |name| name.font_weight(FontWeight::BOLD))
                .child(group.name.clone())
                .into_any_element()
        });
        let quiet = group.muted.then(|| {
            Icon::new(IconName::BellMinus)
                .size_3()
                .flex_none()
                .text_color(muted)
        });
        let row = div()
            .id(("group", usize::try_from(id).unwrap_or(0)))
            .debug_selector(move || format!("group-{id}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .min_h(px(44.))
            .mx_2()
            .px_2()
            .rounded_lg()
            .cursor_pointer()
            .hover(|row| row.bg(theme.sidebar_accent))
            .when(shown, |row| row.bg(theme.sidebar_accent))
            .when(self.bots.selected.contains(&key), |row| {
                row.bg(theme.sidebar_accent)
                    .border_1()
                    .border_color(theme.primary)
            })
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(name)
                            .children(quiet)
                            .children(end),
                    )
                    .children(last_line(group).map(|line| {
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(if unread { theme.foreground } else { muted })
                            .child(line)
                    })),
            )
            .on_click({
                let key = key.clone();
                cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.click_row(&key, event.modifiers(), window, cx);
                })
            });
        let workbench = cx.weak_entity();
        let menued = key.clone();
        let row = row.context_menu(move |menu, window, cx| {
            if Self::picked_with(&workbench, &menued, cx) {
                Self::batch_menu(&workbench, menu, window, cx)
            } else {
                Self::bot_group_menu(&workbench, id, menu, window, cx)
            }
        });
        // The card would lie over the field of its name.
        if self.renaming_row(&key) {
            return row.into_any_element();
        }
        let workbench = cx.weak_entity();
        let card = move |_: &mut Window, cx: &mut App| {
            let card = workbench.update(cx, |this, cx| this.group_hover(id, cx));
            card.unwrap_or_else(|_| Empty.into_any_element())
        };
        let selector = SharedString::from(format!("group-card-{id}"));
        RestCard::new(selector, row, card).into_any_element()
    }

    /// The card of a group: its name, its members and what was said last, whole.
    fn group_hover(&self, id: u64, cx: &Context<Self>) -> AnyElement {
        let Some(group) = self.group(id) else {
            return Empty.into_any_element();
        };
        let members = self.members_of(group).into_iter().map(|bot| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(avatar_of(bot, px(20.)))
                .child(div().min_w_0().truncate().child(bot.name.clone()))
        });
        div()
            .debug_selector(|| "group-card".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(group.name.clone()),
            )
            .child(div().flex().flex_col().gap_1p5().children(members))
            .children(last_line(group).map(|line| {
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .line_clamp(3)
                    .child(line)
            }))
            .into_any_element()
    }

    /// Mark the group as read in all its rooms, or as unread.
    pub(super) fn mark_group(&mut self, id: u64, unread: bool, cx: &mut Context<Self>) {
        let Some(group) = self.group(id) else {
            return;
        };
        let key = group.row_key();
        let rooms: Vec<Option<u64>> = group.rooms().collect();
        if !unread && let Some(store) = self.bots.shown() {
            for room in rooms {
                if let Err(error) = store.groups().see(id, room) {
                    self.sidebar.report(error);
                }
            }
            self.read_groups();
        }
        self.change_folders(
            move |layout| {
                if unread {
                    layout.unread.insert(key);
                } else {
                    layout.unread.remove(&key);
                }
            },
            cx,
        );
    }

    pub(super) fn mute_group(&mut self, id: u64, muted: bool, cx: &mut Context<Self>) {
        if let Some(store) = self.bots.shown()
            && let Err(error) = store.groups().set_muted(id, muted)
        {
            self.sidebar.report(error);
        }
        self.read_groups();
        cx.notify();
    }

    /// Close the window of the room of a group and show the room here.
    pub(super) fn bring_group_back(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let room = self.bots.popped.remove(&id);
        if let Some(handle) = room.and_then(|room| room.window()) {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
        self.open_group(id, window, cx);
    }

    /// The entries for windows: a room can have one of its own.
    fn group_window_entries(
        &self,
        workbench: &WeakEntity<Self>,
        id: u64,
        menu: PopupMenu,
    ) -> PopupMenu {
        if !self.bots.popped.contains_key(&id) {
            let open = entry(workbench, "Open in New Window", move |this, window, cx| {
                this.open_group(id, window, cx);
                this.pop_out_group(id, window, cx);
            });
            return menu.item(open.icon(IconName::ExternalLink));
        }
        let show = entry(workbench, "Show Window", move |this, window, cx| {
            this.open_group(id, window, cx);
        });
        let back = entry(workbench, "Move to Main Window", move |this, window, cx| {
            this.bring_group_back(id, window, cx);
        });
        menu.item(show.icon(IconName::AppWindow))
            .item(back.icon(IconName::ArrowDownLeft))
    }

    /// What a right click on the row of a group offers.
    fn bot_group_menu(
        workbench: &WeakEntity<Self>,
        id: u64,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let Some(group) = this.group(id) else {
            return menu;
        };
        let (key, muted) = (group.row_key(), group.muted);
        let unread = this.group_unread(group);
        let keys = vec![key.clone()];
        let folders = this.folder_choices(&keys);
        let menu = this.group_window_entries(workbench, id, menu);
        let (named, name) = (key, group.name.clone());
        let rename = entry(workbench, "Rename", move |this, window, cx| {
            this.rename_row_in_place(&named, &name, window, cx);
        });
        let members = entry(workbench, "Manage members…", move |this, window, cx| {
            this.ask_group(Some(id), window, cx);
        });
        let read = entry(
            workbench,
            if unread { "Mark Read" } else { "Mark Unread" },
            move |this, _, cx| this.mark_group(id, !unread, cx),
        );
        let mute = entry(
            workbench,
            if muted {
                "Unmute Notifications"
            } else {
                "Mute Notifications"
            },
            move |this, _, cx| this.mute_group(id, !muted, cx),
        );
        let delete = entry(workbench, "Delete group…", move |this, window, cx| {
            this.ask_group_deletion(id, window, cx);
        });
        let menu = menu.separator().item(rename.icon(IconName::Pencil));
        let menu = Self::move_to_folder_menu(workbench, keys, folders, menu, window, cx);
        menu.item(members.icon(IconName::Users))
            .item(read.icon(if unread {
                IconName::BellOff
            } else {
                IconName::Bell
            }))
            .item(mute.icon(if muted {
                IconName::BellRing
            } else {
                IconName::BellMinus
            }))
            .separator()
            .item(delete.icon(IconName::Trash))
    }

    /// Whether a group whose notifications are muted talks in the chat that reports in `file`.
    pub(super) fn muted_by_group(&self, file: &std::path::Path) -> bool {
        let groups = self.bots.groups.iter();
        groups
            .filter(|group| group.muted)
            .any(|group| group.has_chat(file))
    }
}

#[cfg(test)]
mod tests {
    use super::spots;

    #[test]
    fn up_to_three_members_are_each_a_circle_and_more_end_in_a_count() {
        let shown = |members| -> Vec<Option<usize>> {
            spots(members)
                .into_iter()
                .map(|(member, ..)| member)
                .collect()
        };
        assert_eq!(shown(0), []);
        assert_eq!(shown(1), [Some(0)]);
        assert_eq!(shown(2), [Some(1), Some(0)]);
        assert_eq!(shown(3), [Some(1), Some(0), Some(2)]);
        assert_eq!(shown(5), [Some(1), Some(0), None]);
    }
}
