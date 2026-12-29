// The rows of the bots with their folders, the menus of a folder, dragging by hand and the dialogs of a folder follow
// Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/BotFolderRow.tsx
//   src/renderer/src/components/bots/BotFolderMenu.tsx
//   src/renderer/src/components/bots/BotFolderDialog.tsx
//   src/renderer/src/components/bots/BotFolderColorRow.tsx
//   src/renderer/src/components/bots/BotSidebarNewMenu.tsx
//   src/renderer/src/components/bots/BotSidebarOptionsMenu.tsx
//   src/shared/repository/appearance/repo-badge-color.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Bots and group chats in folders and in an order set by hand or chosen.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Side, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    BotFolder, BotSort, FOLDER_ICON, FolderLayout, FolderPlace, FolderRow, HiddenBots, WorkerPart,
};

use super::Workbench;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui_kit::component::Colorize as _;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use unicode_segmentation::UnicodeSegmentation as _;

use super::confirm::{Choice, Confirmation, Line};
use super::sidebar::Question;
use super::sidebar_menu::entry;
use crate::i18n::{tr, trf};

/// The icons a folder can have, some of Orca's.
const ICONS: [(&str, IconName); 24] = [
    (FOLDER_ICON, IconName::Layers),
    ("megaphone", IconName::Megaphone),
    ("telescope", IconName::Telescope),
    ("code", IconName::Code),
    ("heart", IconName::Heart),
    ("star", IconName::Star),
    ("book", IconName::Book),
    ("lightbulb", IconName::Lightbulb),
    ("music", IconName::Music),
    ("camera", IconName::Camera),
    ("coffee", IconName::Coffee),
    ("shield", IconName::Shield),
    ("compass", IconName::Compass),
    ("brain", IconName::Brain),
    ("terminal", IconName::Terminal),
    ("cloud", IconName::Cloud),
    ("house", IconName::House),
    ("puzzle", IconName::Puzzle),
    ("calendar", IconName::Calendar),
    ("mail", IconName::Mail),
    ("users", IconName::Users),
    ("flag", IconName::Flag),
    ("bell", IconName::Bell),
    ("zap", IconName::Zap),
];

/// Orca's colors of a badge, without the neutral one: that is no color.
const COLORS: [(&str, u32); 7] = [
    ("#ef4444", 0x00ef_4444),
    ("#f97316", 0x00f9_7316),
    ("#eab308", 0x00ea_b308),
    ("#22c55e", 0x0022_c55e),
    ("#14b8a6", 0x0014_b8a6),
    ("#8b5cf6", 0x008b_5cf6),
    ("#ec4899", 0x00ec_4899),
];

const SORTS: [(BotSort, &str); 4] = [
    (BotSort::Manual, "Manual"),
    (BotSort::Smart, "Agent Activity"),
    (BotSort::Recent, "Recent"),
    (BotSort::Name, "Name"),
];

/// What a choice of "Sort by" says of itself.
const fn sort_said(sort: BotSort) -> Option<&'static str> {
    match sort {
        BotSort::Manual => Some("Drag bots to arrange them. New bots go on top."),
        BotSort::Smart => Some("Bots that need you, then most recent activity."),
        BotSort::Recent | BotSort::Name => None,
    }
}

/// An entry of a menu with a line that explains it.
fn described(label: &'static str, said: Option<&'static str>) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        let muted = cx.theme().muted_foreground;
        let said = said.map(|said| div().text_xs().text_color(muted).child(tr(said)));
        div().flex().flex_col().child(tr(label)).children(said)
    })
}

/// The choices of "Worker display".
const SHOWN_OF_WORKERS: [(&str, WorkerPart); 5] = [
    ("Project badge", WorkerPart::ProjectBadge),
    ("Project name", WorkerPart::ProjectName),
    ("Agent icon", WorkerPart::AgentIcon),
    ("Last activity time", WorkerPart::Timestamp),
    ("Status indicator", WorkerPart::Status),
];

/// A folder that something can be moved into: its id, its name, and whether it holds all and any of what moves.
pub(super) type FolderChoice = (String, String, bool, bool);

/// What is asked about folders.
#[derive(Clone)]
pub(super) enum FolderAsk {
    /// A new folder with these in it.
    New(Vec<String>),
    Rename(String),
    Icon(String),
    /// Bots and group chats to move into the folder of this id.
    Add(String),
}

/// A row that is dragged: its key.
pub(super) struct Dragged {
    key: String,
    name: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_sm()
            .child(self.name.clone())
    }
}

fn icon_of(name: &str) -> IconName {
    let found = ICONS.iter().find(|(known, _)| *known == name);
    found.map_or(IconName::Layers, |(_, icon)| *icon)
}

/// One of the colors offered, or one's own written as `#rrggbb`.
fn color_of(color: Option<&str>) -> Option<Rgba> {
    let digits = color?
        .strip_prefix('#')
        .filter(|digits| digits.len() == 6)?;
    u32::from_str_radix(digits, 16).ok().map(rgb)
}

/// The most letters that stand for an icon, as in Orca.
const LETTERS: usize = 2;

/// The icon that the typed letters or emoji make; `None` for nothing typed.
fn lettered(typed: &str) -> Option<String> {
    let letters: String = typed.trim().graphemes(true).take(LETTERS).collect();
    (!letters.is_empty()).then(|| format!("text:{letters}"))
}

/// What shows `icon`: letters or an emoji, a picture, or one of the icons offered.
fn icon_shown(icon: &str) -> AnyElement {
    if let Some(letters) = icon.strip_prefix("text:") {
        let letters = letters.graphemes(true).take(LETTERS).collect::<String>();
        return div().text_xs().child(letters).into_any_element();
    }
    let picture = icon
        .strip_prefix("image:")
        .and_then(|data| STANDARD.decode(data).ok());
    picture.map_or_else(
        || Icon::new(icon_of(icon)).size_3p5().into_any_element(),
        |bytes| {
            let image = Arc::new(Image::from_bytes(ImageFormat::Png, bytes));
            img(image).size_5().rounded_sm().into_any_element()
        },
    )
}

/// What the dialog of a folder has beside its icons and colors.
pub(super) struct FolderFields {
    letters: Entity<InputState>,
    color: Entity<ColorPickerState>,
    /// The picture it has, which another icon deletes.
    picture: Option<String>,
    _events: [Subscription; 2],
}

fn folder_glyph(icon: &str, color: Option<&str>, cx: &App) -> Div {
    let tint = color_of(color).map_or_else(|| cx.theme().muted_foreground, Hsla::from);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size_6()
        .rounded_md()
        .bg(tint.opacity(0.15))
        .text_color(tint)
        .child(icon_shown(icon))
}

/// The filters of "Bot options", each with its icon, and clearing them.
fn filter_entries(
    workbench: &WeakEntity<Workbench>,
    menu: PopupMenu,
    hidden: HiddenBots,
    hide_workers: bool,
    popped_out: bool,
) -> PopupMenu {
    let filter = |label, icon: IconName, on: bool, set: fn(&mut FolderLayout, bool)| {
        entry(workbench, label, move |this, _, cx| {
            this.change_folders(|layout| set(layout, !on), cx);
        })
        .icon(icon)
        .checked(on)
    };
    let mut menu = menu
        // The icon stays on the left, so the check goes to the right.
        .check_side(Side::Right)
        .separator()
        .label(tr("Filters"))
        .item(filter(
            "Hide sleeping bots",
            IconName::Moon,
            hidden.sleeping,
            |l, on| l.hidden.sleeping = on,
        ))
        .item(filter(
            "Hide paused bots",
            IconName::Pause,
            hidden.paused,
            |l, on| l.hidden.paused = on,
        ))
        .item(filter(
            "Hide sleeping workers",
            IconName::GitBranch,
            hide_workers,
            |l, on| l.hide_sleeping_workers = on,
        ));
    if popped_out {
        menu = menu.item(filter(
            "Hide popped-out bots",
            IconName::SquareArrowOutUpRight,
            hidden.popped_out,
            |l, on| l.hidden.popped_out = on,
        ));
    }
    if hidden.count() == 0 && !hide_workers {
        return menu;
    }
    let clear = entry(workbench, "Clear filters", |this, _, cx| {
        this.change_folders(
            |layout| {
                layout.hidden = HiddenBots::default();
                layout.hide_sleeping_workers = false;
            },
            cx,
        );
    });
    menu.separator().item(clear.icon(IconName::FunnelX))
}

impl Workbench {
    /// The keys of all bots and group chats, in the order of the chosen sort; by hand the newest come first.
    pub(super) fn bot_keys(&self) -> Vec<String> {
        let store = self.bots.shown();
        let created = |folder: &str| store.and_then(|s| s.created(folder)).unwrap_or(0);
        let used = |path: &std::path::Path| {
            if self.workspace().path.as_deref() == Some(path) {
                return u64::MAX;
            }
            let found = self
                .workspaces
                .iter()
                .find(|w| w.path.as_deref() == Some(path));
            found.and_then(|w| w.used).unwrap_or(0)
        };
        // For each: its key and name, whether it needs the owner, when it was last busy and when it was made.
        let mut all: Vec<(String, String, bool, u64, u64)> = self
            .bots
            .list
            .iter()
            .map(|bot| {
                let waiting = self.agent_status(&bot.home) == Some(crate::status::Status::Waiting);
                (
                    bot.folder.clone(),
                    bot.name.to_lowercase(),
                    waiting || self.need_you(&bot.folder) > 0,
                    used(&bot.home),
                    created(&bot.folder),
                )
            })
            .collect();
        all.extend(self.bots.groups.iter().map(|group| {
            let last = group.messages.last();
            let at = last.and_then(|m| u64::try_from(m.at).ok()).unwrap_or(0);
            (
                group.row_key(),
                group.name.to_lowercase(),
                group.unread(),
                at,
                group.created,
            )
        }));
        match self.bots.layout.sort {
            BotSort::Manual => all.sort_by_key(|row| std::cmp::Reverse(row.4)),
            BotSort::Smart => all.sort_by_key(|row| (!row.2, std::cmp::Reverse(row.3))),
            BotSort::Recent => all.sort_by_key(|row| std::cmp::Reverse(row.3)),
            BotSort::Name => all.sort_by(|a, b| a.1.cmp(&b.1)),
        }
        all.into_iter().map(|row| row.0).collect()
    }

    /// The rows of the section: folders with what is in them, and what is in none. A search shows what matches
    /// whether or not its folder is folded.
    pub(super) fn bot_rows(&self, query: &[String], cx: &Context<Self>) -> Vec<AnyElement> {
        let mut layout = self.bots.layout.clone();
        let mut keys = self.bot_keys();
        keys.retain(|key| !self.filtered_out(key, cx));
        if !query.is_empty() {
            keys.retain(|key| self.row_matches(key, query));
            layout.folders.iter_mut().for_each(|f| f.folded = false);
        }
        let (rows, roots) = layout.arrange(&keys);
        let rows: Vec<FolderRow> = rows
            .into_iter()
            .filter(|row| match row {
                FolderRow::Folder(_, members) => query.is_empty() || !members.is_empty(),
                FolderRow::Entry(..) => true,
            })
            .collect();
        let pinned = layout.arrange_pins(&rows, &keys);
        let (rows, heading) = match pinned {
            Some(pinned) => (pinned.rows, Some((pinned.listed, pinned.top))),
            None => (rows, None),
        };
        let mut shown: Vec<AnyElement> = rows
            .into_iter()
            .filter_map(|row| match row {
                FolderRow::Folder(folder, members) => {
                    Some(self.folder_row(&folder, &members, &roots, cx))
                }
                FolderRow::Entry(key, inside) => {
                    let row = self.entry_row(&key, cx)?;
                    Some(
                        div()
                            .when(inside, gpui_kit::Styled::pl_3)
                            .child(row)
                            .children(self.bot_tree(&key, cx))
                            .into_any_element(),
                    )
                }
            })
            .collect();
        if let Some((listed, _)) = heading {
            shown.insert(0, self.pinned_heading(&listed, cx));
        }
        shown
    }

    /// Heads the pinned rows. Folded, it says how many pins it holds and what waits on the owner.
    fn pinned_heading(&self, listed: &[String], cx: &Context<Self>) -> AnyElement {
        let folded = self.bots.layout.pins_folded;
        let members = |key: &String| {
            key.strip_prefix("folder:").map_or_else(
                || vec![key.clone()],
                |id| {
                    let filed = self.bots.layout.folder(id);
                    filed.map_or_default(|f| f.keys.clone())
                },
            )
        };
        let reached: BTreeSet<String> = listed.iter().flat_map(members).collect();
        let needs: usize = reached.iter().map(|key| self.need_you(key)).sum();
        let needs = match (folded, needs) {
            (true, 1) => Some(tr("1 needs you").to_owned()),
            (true, 2..) => Some(trf("{} need you", &[&needs.to_string()])),
            _ => None,
        };
        let chevron = if folded {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        div()
            .id("bot-pins")
            .debug_selector(|| "bot-pins".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h_7()
            .px_3()
            .text_xs()
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .child(tr("Pinned"))
            .children(folded.then(|| listed.len().to_string()))
            .child(Icon::new(chevron).size_3())
            .children(needs.map(|needs| div().ml_auto().child(needs)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change_folders(|layout| layout.pins_folded = !folded, cx);
            }))
            .into_any_element()
    }

    /// The pins that are listed, in their order.
    fn listed_pins(&self) -> Vec<String> {
        let keys = self.bot_keys();
        let folders = &self.bots.layout.folders;
        (self.bots.layout.pins.iter())
            .filter(|pin| keys.contains(pin) || folders.iter().any(|f| f.row_key() == **pin))
            .cloned()
            .collect()
    }

    fn move_pin(&mut self, key: &str, to: usize, cx: &mut Context<Self>) {
        let (listed, key) = (self.listed_pins(), key.to_owned());
        self.change_folders(move |layout| layout.move_pin(&listed, &key, to), cx);
    }

    /// "Pin" or "Unpin" in the menu of a row, and for a pinned one the two moves.
    fn pin_entries(
        workbench: &WeakEntity<Self>,
        key: &str,
        mut menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let pinned = this.bots.layout.pins.iter().any(|pin| pin == key);
        let listed = this.listed_pins();
        let (label, icon) = if pinned {
            ("Unpin", IconName::PinOff)
        } else {
            ("Pin", IconName::Pin)
        };
        let toggled = key.to_owned();
        let opens = listed.is_empty();
        menu = menu.item(
            entry(workbench, label, move |this, _, cx| {
                this.change_folders(|layout| layout.toggle_pin(&toggled, opens), cx);
            })
            .icon(icon),
        );
        let Some(at) = listed.iter().position(|pin| pin == key) else {
            return menu;
        };
        for (label, icon, to) in [
            ("Move up", IconName::ArrowUp, at.checked_sub(1)),
            (
                "Move down",
                IconName::ArrowDown,
                (at + 1 < listed.len()).then_some(at + 1),
            ),
        ] {
            let moved = key.to_owned();
            let item = entry(workbench, label, move |this, _, cx| {
                if let Some(to) = to {
                    this.move_pin(&moved, to, cx);
                }
            });
            menu = menu.item(item.icon(icon).disabled(to.is_none()));
        }
        menu
    }

    /// A drop on a pinned row, or of one. Pins move among themselves, and a row that is not pinned has no place
    /// beside a pinned one, except that a pinned folder files it. True when the drop is done with.
    fn drop_among_pins(&mut self, key: &str, onto: &str, cx: &mut Context<Self>) -> bool {
        let pins = &self.bots.layout.pins;
        let pinned = |one: &str| pins.iter().any(|pin| pin == one);
        match (pinned(key), pinned(onto)) {
            (true, true) => {
                if let Some(to) = self.listed_pins().iter().position(|pin| pin == onto) {
                    self.move_pin(key, to, cx);
                }
                true
            }
            (true, false) => true,
            (false, true) => !onto.starts_with("folder:") || key.starts_with("folder:"),
            (false, false) => false,
        }
    }

    fn row_matches(&self, key: &str, words: &[String]) -> bool {
        if let Some(group) = self.group_of_key(key) {
            let name = group.name.to_lowercase();
            return words.iter().all(|word| name.contains(word));
        }
        let mut bots = self.bots.list.iter();
        bots.any(|bot| bot.folder == key && self.bot_matches(bot, words))
    }

    /// The row of a bot or of a group chat, which can be dragged and dropped on.
    fn entry_row(&self, key: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let (name, row) = if let Some(group) = self.group_of_key(key) {
            (group.name.clone(), self.bot_group_row(group, cx))
        } else {
            let at = self.bots.list.iter().position(|bot| bot.folder == key)?;
            let bot = &self.bots.list[at];
            (bot.name.clone(), self.bot_row(at, bot, cx))
        };
        let together = self.dragged_keys(key).len();
        let dragged = Dragged {
            key: key.to_owned(),
            name: if together > 1 {
                trf("{} selected", &[&together.to_string()]).into()
            } else {
                name.into()
            },
        };
        let onto = key.to_owned();
        Some(
            div()
                .id(SharedString::from(format!("entry-{key}")))
                .on_drag(dragged, |dragged, _, _, cx| {
                    let (key, name) = (dragged.key.clone(), dragged.name.clone());
                    cx.new(|_| Dragged { key, name })
                })
                .drag_over::<Dragged>(|row, _, _, cx| row.bg(cx.theme().sidebar_accent))
                .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                    this.drop_on_entry(&dragged.key, &onto, cx);
                }))
                .child(row)
                .into_any_element(),
        )
    }

    /// Change the folders on disk and read them again.
    pub(super) fn change_folders(
        &mut self,
        act: impl FnOnce(&mut FolderLayout),
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let changed = store.folders().change(|layout| {
            act(layout);
            Ok(())
        });
        if let Err(error) = changed {
            self.sidebar.report(error);
        }
        self.read_layout();
        cx.notify();
    }

    pub(super) fn read_layout(&mut self) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        match store.folders().read() {
            Ok(layout) => self.bots.layout = layout,
            Err(error) => self.sidebar.report(format!("bots.folders.json: {error}")),
        }
    }

    /// Drop the dragged row on the row of `onto`: below it when it was dragged down, else above.
    pub(super) fn drop_on_entry(&mut self, key: &str, onto: &str, cx: &mut Context<Self>) {
        let moving = self.dragged_keys(key);
        if key == onto || moving.iter().any(|k| k == onto) || self.drop_among_pins(key, onto, cx) {
            return;
        }
        let keys = self.bot_keys();
        let (rows, _) = self.bots.layout.arrange(&keys);
        let shown: Vec<String> = rows
            .iter()
            .map(|row| match row {
                FolderRow::Folder(folder, _) => folder.row_key(),
                FolderRow::Entry(key, _) => key.clone(),
            })
            .collect();
        let at = |wanted: &str| shown.iter().position(|k| k == wanted);
        let after = at(key) < at(onto);
        let (key, onto) = (key.to_owned(), onto.to_owned());
        let entries: Vec<String> = shown
            .into_iter()
            .filter(|k| !k.starts_with("folder:"))
            .collect();
        self.change_folders(
            move |layout| {
                if key.starts_with("folder:") {
                    if layout.folder_of(&onto).is_none() {
                        layout.drop_folder(&key, &onto, after, &entries);
                    }
                    return;
                }
                let place = FolderPlace {
                    folder: None,
                    beside: Some(onto),
                    after,
                };
                layout.drop_entries(&moving, &place, &entries);
            },
            cx,
        );
    }

    /// Drop the dragged row on a folder: a bot or group goes into it, a folder goes beside it.
    fn drop_on_folder(&mut self, key: &str, folder: &str, cx: &mut Context<Self>) {
        if self.drop_among_pins(key, &format!("folder:{folder}"), cx) {
            return;
        }
        let entries = self.bot_keys();
        let moving = self.dragged_keys(key);
        let (key, folder) = (key.to_owned(), folder.to_owned());
        self.change_folders(
            move |layout| {
                let onto = format!("folder:{folder}");
                if key.starts_with("folder:") {
                    if key != onto {
                        let at = |k: &str| layout.folders.iter().position(|f| f.row_key() == k);
                        let after = at(&key) < at(&onto);
                        layout.drop_folder(&key, &onto, after, &entries);
                    }
                    return;
                }
                let place = FolderPlace {
                    folder: Some(folder),
                    ..FolderPlace::default()
                };
                layout.move_to(&moving, &place, &entries);
            },
            cx,
        );
    }

    fn folder_row(
        &self,
        folder: &BotFolder,
        members: &[String],
        roots: &[String],
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let id = folder.id.clone();
        let needs: usize = members.iter().map(|m| self.need_you(m)).sum();
        let unread = folder.folded
            && members.iter().any(|key| {
                self.group_of_key(key).map_or_else(
                    || {
                        let mut bots = self.bots.list.iter();
                        bots.any(|b| b.folder == *key && self.is_unread(&b.home))
                    },
                    orcxide_core::Group::unread,
                )
            });
        let second = match (folder.folded, needs) {
            (true, 1) => tr("1 needs you").to_owned(),
            (true, 2..) => trf("{} need you", &[&needs.to_string()]),
            _ => folder_size(members),
        };
        let row_key = folder.row_key();
        let dragged = Dragged {
            key: row_key.clone(),
            name: folder.name.clone().into(),
        };
        let was_folded = folder.folded;
        let pinned_key = row_key.clone();
        let (fold, dropped, menued) = (id.clone(), id.clone(), id);
        let workbench = cx.weak_entity();
        let index = roots.iter().position(|k| *k == row_key);
        let (up, down) = (
            index.is_some_and(|at| at > 0),
            index.is_some_and(|at| at + 1 < roots.len()),
        );
        let selector = format!("folder-{}", folder.name);
        div()
            .id(SharedString::from(row_key))
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .mx_2()
            .px_2()
            .py_0p5()
            .rounded_lg()
            .cursor_pointer()
            .child(folder_glyph(&folder.icon, folder.color.as_deref(), cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .when(unread, |name| name.font_weight(FontWeight::BOLD))
                            .child(folder.name.clone()),
                    )
                    .child(div().text_xs().text_color(muted).child(second)),
            )
            .child(
                Icon::new(if was_folded {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .size_3p5(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change_folders(
                    |layout| {
                        if let Some(folder) = layout.folders.iter_mut().find(|f| f.id == fold) {
                            folder.folded = !was_folded;
                        }
                    },
                    cx,
                );
            }))
            .on_drag(dragged, |dragged, _, _, cx| {
                let (key, name) = (dragged.key.clone(), dragged.name.clone());
                cx.new(|_| Dragged { key, name })
            })
            .drag_over::<Dragged>(|row, _, _, cx| row.bg(cx.theme().sidebar_accent))
            .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                this.drop_on_folder(&dragged.key, &dropped, cx);
            }))
            .context_menu(move |menu, _, cx| {
                let menu = Self::pin_entries(&workbench, &pinned_key, menu, cx);
                folder_menu(&workbench, &menued, (up, down), menu.separator())
            })
            .into_any_element()
    }

    /// The + of the heading: a new bot, group chat or folder.
    pub(super) fn new_bot_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let group = self.bots.list.len() >= 2;
        Button::new("new-bot")
            .debug_selector(|| "new-bot".to_owned())
            .icon(IconName::Plus)
            .ghost()
            .xsmall()
            .tooltip(tr("New bot, group chat or folder"))
            .dropdown_menu(move |menu, _, _| {
                let bot = entry(&workbench, "New bot", Self::ask_new_bot);
                let chat = entry(&workbench, "New group chat", |this, window, cx| {
                    this.ask_group(None, window, cx);
                });
                let folder = entry(&workbench, "New folder", |this, window, cx| {
                    this.ask_bot_folder(FolderAsk::New(Vec::new()), window, cx);
                });
                let templates = entry(&workbench, "Browse templates", Self::browse_templates);
                menu.item(bot)
                    .item(chat.disabled(!group))
                    .item(folder)
                    .separator()
                    .item(templates)
                    .item(entry(
                        &workbench,
                        "Import from another app…",
                        Self::ask_import,
                    ))
            })
    }

    /// "Bot options": how the list is sorted, what the lines of workers show and what is left out.
    pub(super) fn bot_options_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let sort = self.bots.layout.sort;
        let hidden = self.bots.layout.hidden;
        let parts = self.bots.layout.clone();
        let hide_workers = self.bots.layout.hide_sleeping_workers;
        let popped_out = !self.is_secondary();
        let filters = hidden.count() + usize::from(hide_workers);
        let tip = SharedString::from(match filters {
            0 => tr("Bot options").to_owned(),
            1 => tr("Bot options (1 filter active)").to_owned(),
            n => trf("Bot options ({} filters active)", &[&n.to_string()]),
        });
        Button::new("bot-options")
            .debug_selector(|| "bot-options".to_owned())
            .icon(IconName::Ellipsis)
            .ghost()
            .xsmall()
            // The count of filters names the button; what it says on hover stays short, as in Orca.
            .tooltip(tr("Bot options"))
            .accessibility_label(tip)
            .when(filters > 0, ButtonVariants::primary)
            .dropdown_menu(move |menu, window, cx| {
                let of = workbench.clone();
                let menu = menu.submenu(tr("Sort by"), window, cx, move |menu, _, _| {
                    SORTS.iter().fold(menu, |menu, &(value, label)| {
                        let workbench = of.clone();
                        let item = described(label, sort_said(value))
                            .checked(sort == value)
                            .on_click(move |_, _, cx| {
                                let _ = workbench.update(cx, |this, cx| {
                                    this.change_folders(|layout| layout.sort = value, cx);
                                });
                            });
                        menu.item(item)
                    })
                });
                let of = workbench.clone();
                let parts = parts.clone();
                let menu = menu.submenu(tr("Worker display"), window, cx, move |menu, _, _| {
                    SHOWN_OF_WORKERS.iter().fold(menu, |menu, &(label, part)| {
                        let item = entry(&of, label, move |this, _, cx| {
                            this.change_folders(|layout| layout.toggle_part(part), cx);
                        });
                        menu.item(item.checked(parts.shows(part)))
                    })
                });
                let menu = filter_entries(&workbench, menu, hidden, hide_workers, popped_out);
                Self::section_entries(&workbench, menu, window, cx)
            })
    }

    /// The button beside "Bots" that folds what is under every bot, or unfolds all of it.
    pub(super) fn collapse_all_button(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let layout = &self.bots.layout;
        let foldable = self.bots.list.iter().filter(|bot| {
            let tree = self.bots.trees.get(&bot.folder);
            tree.is_some_and(|chats| !chats.is_empty())
        });
        let mut foldable = foldable.peekable();
        if foldable.peek().is_none() && layout.folded_bots.is_empty() {
            return None;
        }
        let all = foldable.all(|bot| layout.folded_bots.contains(&bot.folder));
        let said = if all {
            tr("Expand all bots")
        } else {
            tr("Collapse all bots")
        };
        Some(
            div()
                .id("collapse-all-bots")
                .debug_selector(|| "collapse-all-bots".to_owned())
                .flex_none()
                .cursor_pointer()
                .child(
                    Icon::new(if all {
                        IconName::ChevronsUpDown
                    } else {
                        IconName::ChevronsDownUp
                    })
                    .size_3p5(),
                )
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(said).build(window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.fold_all_bots(!all, cx);
                })),
        )
    }

    /// The bots that the search or the filters leave out, said under the list with what brings them back.
    pub(super) fn filter_hint(
        &self,
        query: &[String],
        shown: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let hidden = self.bots.layout.hidden;
        let searching = !query.is_empty();
        let paused = if searching && hidden.paused {
            let bots = self.bots.list.iter();
            bots.filter(|bot| bot.settings.paused && self.bot_matches(bot, query))
                .count()
        } else {
            0
        };
        if paused == 0 && shown {
            return None;
        }
        let others = hidden.sleeping || hidden.popped_out;
        let said = match (searching, paused) {
            (false, _) if hidden.count() == 0 => tr("No matches").to_owned(),
            (false, _) => tr("No bots match these filters.").to_owned(),
            (true, 0) => tr("No matches").to_owned(),
            (true, 1) => tr("1 paused match").to_owned(),
            (true, n) => trf("{} paused matches", &[&n.to_string()]),
        };
        let clears = others || (!searching && hidden.count() > 0);
        let button = if clears {
            Some(tr("Clear filters"))
        } else if paused > 0 {
            Some(tr("Show paused bots"))
        } else if searching {
            Some(tr("Clear search"))
        } else {
            None
        };
        let act = button.map(|label| {
            div()
                .id("bots-hint-act")
                .debug_selector(|| "bots-hint-act".to_owned())
                .cursor_pointer()
                .text_color(cx.theme().link)
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if clears {
                        this.change_folders(|l| l.hidden = HiddenBots::default(), cx);
                    } else if paused > 0 {
                        this.change_folders(|l| l.hidden.paused = false, cx);
                    } else {
                        this.clear_bot_search(window, cx);
                    }
                }))
        });
        Some(
            div()
                .debug_selector(|| "bots-no-match".to_owned())
                .flex()
                .flex_wrap()
                .gap_x_2()
                .px_4()
                .py_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(said)
                .children(act),
        )
    }

    /// The folders, each with whether it holds all and any of `keys`.
    pub(super) fn folder_choices(&self, keys: &[String]) -> Vec<FolderChoice> {
        let folders = self.bots.layout.folders.iter();
        folders
            .map(|f| {
                let holds = |key: &String| f.keys.contains(key);
                (
                    f.id.clone(),
                    f.name.clone(),
                    keys.iter().all(holds),
                    keys.iter().any(holds),
                )
            })
            .collect()
    }

    /// "Move to folder" in the menu of bots and group chats.
    pub(super) fn move_to_folder_menu(
        workbench: &WeakEntity<Self>,
        keys: Vec<String>,
        folders: Vec<FolderChoice>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let menu = match &keys[..] {
            [key] => Self::pin_entries(workbench, key, menu, cx),
            _ => menu,
        };
        let workbench = workbench.clone();
        menu.submenu(tr("Move to folder"), window, cx, move |menu, _, _| {
            let moved = keys.clone();
            let new = entry(&workbench, "New folder", move |this, window, cx| {
                this.ask_bot_folder(FolderAsk::New(moved.clone()), window, cx);
            });
            let mut menu = menu.item(new);
            if folders.iter().any(|(_, _, _, any)| *any) {
                let moved = keys.clone();
                menu = menu.item(entry(&workbench, "No folder", move |this, _, cx| {
                    this.move_into(&moved, None, cx);
                }));
            }
            if !folders.is_empty() {
                menu = menu.separator();
            }
            for (id, name, holds, _) in &folders {
                let (workbench, keys, id) = (workbench.clone(), keys.clone(), id.clone());
                let item = PopupMenuItem::new(name.clone()).checked(*holds);
                menu = menu.item(item.disabled(*holds).on_click(move |_, _, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.move_into(&keys, Some(id.clone()), cx);
                    });
                }));
            }
            menu
        })
    }

    fn move_into(&mut self, keys: &[String], folder: Option<String>, cx: &mut Context<Self>) {
        let entries = self.bot_keys();
        let keys = keys.to_vec();
        let place = FolderPlace {
            folder,
            ..FolderPlace::default()
        };
        self.change_folders(move |layout| layout.move_to(&keys, &place, &entries), cx);
    }

    pub(super) fn ask_bot_folder(
        &mut self,
        ask: FolderAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = match &ask {
            FolderAsk::New(_) => None,
            FolderAsk::Rename(id) | FolderAsk::Icon(id) | FolderAsk::Add(id) => {
                let Some(folder) = self.bots.layout.folder(id) else {
                    return;
                };
                Some(folder.clone())
            }
        };
        let placeholder = match ask {
            FolderAsk::Add(_) => tr("Search bots and group chats"),
            _ => tr("Folder name"),
        };
        self.bots.picked.clear();
        self.bots.appearance = folder.as_ref().map_or_else(
            || (FOLDER_ICON.to_owned(), None),
            |f| (f.icon.clone(), f.color.clone()),
        );
        let named = matches!(ask, FolderAsk::Rename(_));
        self.bots.folder_fields = Some(self.folder_fields(window, cx));
        self.ask(Question::Folder(ask), placeholder, window, cx);
        if named && let (Some(folder), Some(field)) = (folder, &self.sidebar.field) {
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value(folder.name, window, cx));
        }
    }

    fn folder_fields(&self, window: &mut Window, cx: &mut Context<Self>) -> FolderFields {
        let icon = &self.bots.appearance.0;
        let typed = icon.strip_prefix("text:").unwrap_or_default().to_owned();
        let letters = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(tr("Letters or an emoji"));
            input.set_value(typed, window, cx);
            input
        });
        let color = cx.new(|cx| ColorPickerState::new(window, cx));
        let typed = cx.subscribe(&letters, |this, letters, event, cx| {
            if matches!(event, InputEvent::Change) {
                let typed = lettered(&letters.read(cx).value());
                this.bots.appearance.0 = typed.unwrap_or_else(|| FOLDER_ICON.to_owned());
                cx.notify();
            }
        });
        let chose = cx.subscribe(&color, |this, _, event, cx| {
            let ColorPickerEvent::Change(color) = event;
            // Without the digits of the transparency.
            this.bots.appearance.1 =
                color.map(|color| color.to_hex().chars().take(7).collect::<String>());
            cx.notify();
        });
        FolderFields {
            letters,
            color,
            picture: Some(icon.clone()).filter(|icon| icon.starts_with("image:")),
            _events: [typed, chose],
        }
    }

    /// Ask for a picture to be the icon.
    fn pick_folder_picture(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Upload").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(path) = paths.first() {
                    this.folder_picture_picked(path, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn folder_picture_picked(&mut self, path: &Path, cx: &mut Context<Self>) {
        match orcxide_core::folder_picture(path) {
            Ok(icon) => self.bots.appearance.0 = icon,
            Err(error) => {
                if let Some(field) = &mut self.sidebar.field {
                    field.error = Some(super::bots::said(&error).into());
                }
            }
        }
        cx.notify();
    }

    /// Do what the dialog of a folder asks for.
    pub(super) fn answer_folder(
        &mut self,
        ask: &FolderAsk,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = self.bot_keys();
        let Some(store) = self.bots.shown() else {
            return;
        };
        let folders = store.folders();
        let (icon, color) = self.bots.appearance.clone();
        let done = match ask {
            FolderAsk::New(keys) => {
                let id = jiff::Timestamp::now().as_nanosecond().to_string();
                folders.add(name, &icon, color.as_deref(), keys, &entries, &id)
            }
            FolderAsk::Rename(id) => folders.rename(id, name),
            FolderAsk::Icon(id) => folders.look(id, &icon, color.as_deref()),
            FolderAsk::Add(id) => {
                let keys = self.bots.picked.clone();
                if keys.is_empty() {
                    return;
                }
                let place = FolderPlace {
                    folder: Some(id.clone()),
                    ..FolderPlace::default()
                };
                folders.change(|layout| {
                    layout.move_to(&keys, &place, &entries);
                    if let Some(folder) = layout.folders.iter_mut().find(|f| f.id == *id) {
                        folder.folded = false;
                    }
                    Ok(())
                })
            }
        };
        match done {
            Ok(()) => {
                self.close_field(window, cx);
                self.read_layout();
            }
            Err(error) => {
                if let Some(field) = &mut self.sidebar.field {
                    field.error = Some(said_of_folder(error).into());
                }
            }
        }
        cx.notify();
    }

    /// The icon and the color of the folder that is made or changed.
    pub(super) fn folder_look(&self, cx: &Context<Self>) -> Div {
        let (chosen, color) = &self.bots.appearance;
        let icons = ICONS.iter().enumerate().map(|(index, (name, icon))| {
            let name = *name;
            let tint = color_of(color.as_deref());
            div()
                .id(("folder-icon", index))
                .debug_selector(move || format!("folder-icon-{index}"))
                .flex()
                .items_center()
                .justify_center()
                .size_7()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().transparent)
                .cursor_pointer()
                .when(chosen == name, |d| d.border_color(cx.theme().primary))
                .when_some(tint, gpui_kit::Styled::text_color)
                .child(Icon::new(*icon).size_4())
                .on_click(cx.listener(move |this, _, _, cx| {
                    name.clone_into(&mut this.bots.appearance.0);
                    cx.notify();
                }))
        });
        let all = std::iter::once(None).chain(COLORS.iter().map(Some));
        let colors = all.enumerate().map(|(index, preset)| {
            let value = preset.map(|(name, _)| (*name).to_owned());
            let chosen = *color == value;
            div()
                .id(("folder-color", index))
                .debug_selector(move || format!("folder-color-{index}"))
                .size_6()
                .rounded_full()
                .border_2()
                .border_color(cx.theme().transparent)
                .cursor_pointer()
                .when(chosen, |d| d.border_color(cx.theme().foreground))
                .map(|d| match preset {
                    Some((_, fill)) => d.bg(rgb(*fill)),
                    None => d
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(IconName::Ban).size_4()),
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bots.appearance.1.clone_from(&value);
                    cx.notify();
                }))
        });
        let own = self.bots.folder_fields.as_ref().map(|fields| {
            let lost = fields.picture.as_ref().is_some_and(|had| had != chosen);
            let upload = Button::new("folder-picture")
                .debug_selector(|| "folder-picture".to_owned())
                .small()
                .label(tr("Upload a picture"))
                .on_click(cx.listener(|_, _, window, cx| Self::pick_folder_picture(window, cx)));
            let row = div()
                .flex()
                .items_center()
                .gap_2()
                .child(folder_glyph(chosen, color.as_deref(), cx))
                .child(div().w_40().child(Input::new(&fields.letters).small()))
                .child(upload)
                .child(ColorPicker::new(&fields.color).small());
            let warning = lost.then(|| {
                div()
                    .debug_selector(|| "folder-picture-lost".to_owned())
                    .text_color(cx.theme().danger)
                    .child(tr("The picture it has now is deleted."))
            });
            div().flex().flex_col().gap_1().child(row).children(warning)
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().flex_wrap().gap_1().children(icons))
            .child(div().flex().gap_2().children(colors))
            .children(own)
    }

    /// The bots and group chats that are not in the folder of `id`, to choose from.
    pub(super) fn folder_members(&self, id: &str, cx: &Context<Self>) -> Div {
        let typed = self.sidebar.field.as_ref();
        let typed = typed.map_or_default(|f| f.input.read(cx).value().to_lowercase());
        let words: Vec<String> = typed.split_whitespace().map(str::to_owned).collect();
        let rows: Vec<_> = self
            .bot_keys()
            .into_iter()
            .filter(|key| self.bots.layout.folder_of(key) != Some(id))
            .filter(|key| self.row_matches(key, &words))
            .map(|key| {
                let name = self.row_name(&key);
                let parent = self.bots.layout.folder_of(&key);
                let parent = parent.and_then(|id| self.bots.layout.folder(id));
                let said = parent.map_or_else(|| name.clone(), |f| format!("{name} · {}", f.name));
                self.check_row(&key, said, cx)
            })
            .collect();
        let none = rows.is_empty().then(|| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr("No other bots or group chats available."))
        });
        div().children(none).child(
            div()
                .id("folder-members")
                .max_h(px(240.))
                .overflow_y_scroll()
                .children(rows),
        )
    }

    fn row_name(&self, key: &str) -> String {
        if let Some(group) = self.group_of_key(key) {
            return group.name.clone();
        }
        let found = self.bots.list.iter().find(|bot| bot.folder == key);
        found.map_or_else(|| key.to_owned(), |bot| bot.name.clone())
    }

    /// A line that is picked or not.
    pub(super) fn check_row(&self, key: &str, said: String, cx: &Context<Self>) -> Stateful<Div> {
        let picked = self.bots.picked.iter().any(|k| k == key);
        let key = key.to_owned();
        let selector = format!("pick-{key}");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().secondary))
            .child(
                Icon::new(if picked {
                    IconName::SquareCheck
                } else {
                    IconName::Square
                })
                .size_4(),
            )
            .child(said)
            .on_click(cx.listener(move |this, _, _, cx| {
                match this.bots.picked.iter().position(|k| *k == key) {
                    Some(at) => drop(this.bots.picked.remove(at)),
                    None => this.bots.picked.push(key.clone()),
                }
                cx.notify();
            }))
    }

    fn ask_folder_deletion(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.bots.layout.folder(id) else {
            return;
        };
        let said = trf(
            "Delete “{}”? Bots and group chats return to the top level. All conversations are kept.",
            &[&folder.name],
        );
        let id = id.to_owned();
        let delete = Choice::new(
            "delete-folder",
            "Delete folder",
            true,
            move |this, _, cx| {
                this.change_folders(|layout| layout.delete(&id), cx);
            },
        );
        let ticket = self.next_id();
        let title = tr("Delete folder").to_owned();
        let confirmation =
            Confirmation::new(title, vec![Line::Text(said)], vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn shift_folder(&mut self, id: &str, down: bool, cx: &mut Context<Self>) {
        let entries = self.bot_keys();
        let (_, roots) = self.bots.layout.arrange(&entries);
        let id = id.to_owned();
        self.change_folders(
            move |layout| layout.shift_folder(&id, down, &roots, &entries),
            cx,
        );
    }
}

fn folder_size(members: &[String]) -> String {
    let count = members.len();
    let groups = members.iter().any(|m| m.starts_with("group:"));
    match (count, groups) {
        (1, false) => tr("1 bot").to_owned(),
        (1, true) => tr("1 item").to_owned(),
        (_, false) => trf("{} bots", &[&count.to_string()]),
        (_, true) => trf("{} items", &[&count.to_string()]),
    }
}

/// What the store refuses a folder with, in the language of the window.
fn said_of_folder(error: String) -> String {
    let known = [
        "This name is already in use.",
        "A folder has a name of at most 55 characters.",
        "The destination folder no longer exists.",
    ];
    known
        .into_iter()
        .find(|k| *k == error)
        .map_or(error, |known| tr(known).to_owned())
}

fn folder_menu(
    workbench: &WeakEntity<Workbench>,
    id: &str,
    (up, down): (bool, bool),
    menu: PopupMenu,
) -> PopupMenu {
    let of = |run: fn(&mut Workbench, &str, &mut Window, &mut Context<Workbench>)| {
        let id = id.to_owned();
        move |this: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
            run(this, &id, window, cx);
        }
    };
    let add = entry(
        workbench,
        "Add bots or group chats",
        of(|this, id, window, cx| {
            this.ask_bot_folder(FolderAsk::Add(id.to_owned()), window, cx);
        }),
    );
    let icon = entry(
        workbench,
        "Change icon",
        of(|this, id, window, cx| {
            this.ask_bot_folder(FolderAsk::Icon(id.to_owned()), window, cx);
        }),
    );
    let rename = entry(
        workbench,
        "Rename folder",
        of(|this, id, window, cx| {
            this.ask_bot_folder(FolderAsk::Rename(id.to_owned()), window, cx);
        }),
    );
    let higher = entry(
        workbench,
        "Move up",
        of(|this, id, _, cx| this.shift_folder(id, false, cx)),
    );
    let lower = entry(
        workbench,
        "Move down",
        of(|this, id, _, cx| this.shift_folder(id, true, cx)),
    );
    let delete = entry(
        workbench,
        "Delete folder",
        of(Workbench::ask_folder_deletion),
    );
    menu.item(add)
        .item(icon)
        .item(rename)
        .separator()
        .item(higher.disabled(!up))
        .item(lower.disabled(!down))
        .separator()
        .item(delete)
}
