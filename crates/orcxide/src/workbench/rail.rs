// The pages of the rail, its menus and how it hides follow Orca (https://github.com/stablyai/orca), commit
// ac959917b:
//   src/renderer/src/components/app-rail/AppRail.tsx
//   src/renderer/src/components/app-rail/AppRailFrame.tsx
//   src/renderer/src/components/app-rail/AppRailHideHandle.tsx
//   src/renderer/src/components/app-rail/use-app-rail-auto-hide.ts
//   src/renderer/src/components/app-rail/app-rail-overflow.ts
//   src/renderer/src/components/app-rail/app-rail-roving-focus.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The rail of icons at the left edge: which pages are on it, what no longer fits, and hiding it.

use std::cell::{Cell, OnceCell};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{
    Overlay, ShowActivity, ShowArtifacts, ShowAutomations, ShowBrowser, ShowSkills, ShowTasks,
    ToggleBoard, ToggleSidebar, Workbench,
};
use crate::i18n::tr;

/// The pointer rests this long on the edge before a hidden rail comes out.
const PEEK: Duration = Duration::from_millis(90);
/// The pointer is away this long before it goes again.
const HIDE: Duration = Duration::from_millis(320);
/// One button and the space below it.
const SLOT: f32 = 36.;
/// What of the height of the window is not the rail's.
const OUTSIDE: f32 = 32.;

/// What the hidden rail and its menu do.
#[derive(Default)]
pub(super) struct Rail {
    /// Hidden until the pointer is at the edge.
    pub(super) auto_hide: bool,
    /// The hidden rail is out over the content.
    peeking: bool,
    hovered: bool,
    /// A menu of the rail was opened, which the rail stays out for.
    held: Option<Held>,
    /// What happens once the pointer stayed.
    wait: Option<Task<()>>,
    /// The focus of each entry, made when the rail is first drawn.
    keys: OnceCell<[FocusHandle; ENTRIES.len()]>,
    /// The one of them that had the keys last, which Tab comes back to.
    last: Cell<usize>,
}

/// The entries that the arrows move along, from the top down.
const ENTRIES: [&str; 9] = [
    "rail-sidebar",
    "rail-activity",
    "rail-tasks",
    "rail-automations",
    "rail-artifacts",
    "rail-browser",
    "rail-skills",
    "rail-reveal",
    "rail-board",
];

/// The entry that `key` moves to from the one at `current` of `count`, as in a vertical toolbar.
fn moved(key: &str, current: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match key {
        "down" => Some((current + 1) % count),
        "up" => Some((current + count - 1) % count),
        "home" => Some(0),
        "end" => Some(count - 1),
        _ => None,
    }
}

/// Which menu of the rail is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// What is on the rail.
    Menu,
    /// One that tells nothing about closing, as the help menu: until a press outside of the rail is let go.
    Pressed,
}

/// The pages whose buttons can be taken off the rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Tasks,
    Automations,
    Artifacts,
    Skills,
}

const PAGES: [Page; 4] = [
    Page::Tasks,
    Page::Automations,
    Page::Artifacts,
    Page::Skills,
];

impl Page {
    const fn id(self) -> &'static str {
        match self {
            Self::Tasks => "rail-tasks",
            Self::Automations => "rail-automations",
            Self::Artifacts => "rail-artifacts",
            Self::Skills => "rail-skills",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Tasks => "Tasks",
            Self::Automations => "Automations",
            Self::Artifacts => "Artifacts",
            Self::Skills => "Skills",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::Tasks => IconName::ListTodo,
            Self::Automations => IconName::CalendarClock,
            Self::Artifacts => IconName::Files,
            Self::Skills => IconName::Blocks,
        }
    }

    const fn setting(self) -> &'static str {
        match self {
            Self::Tasks => "appearance.show_tasks_button",
            Self::Automations => "appearance.show_automations_button",
            Self::Artifacts => "appearance.show_artifacts_button",
            Self::Skills => "appearance.show_skills_button",
        }
    }

    const fn overlay(self) -> Overlay {
        match self {
            Self::Tasks => Overlay::Tasks,
            Self::Automations => Overlay::Automations,
            Self::Artifacts => Overlay::Artifacts,
            Self::Skills => Overlay::Skills,
        }
    }

    fn action(self) -> Box<dyn Action> {
        match self {
            Self::Tasks => Box::new(ShowTasks),
            Self::Automations => Box::new(ShowAutomations),
            Self::Artifacts => Box::new(ShowArtifacts),
            Self::Skills => Box::new(ShowSkills),
        }
    }
}

/// How many of `pages` stay on a rail with room for `room` buttons beside the `fixed` ones that never leave it,
/// the one of the menu among them. The others are in the menu, from the bottom up.
fn staying(pages: usize, room: usize, fixed: usize) -> usize {
    pages.min(room.saturating_sub(fixed))
}

/// A square button of the rail.
fn button(id: impl Into<ElementId>, icon: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size_7()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .child(Icon::new(icon).size_4())
}

/// An entry of the rail, filled while what it shows is shown.
fn entry(
    id: &'static str,
    icon: IconName,
    shown: bool,
    action: Box<dyn Action>,
    cx: &App,
) -> Stateful<Div> {
    let filled = cx.theme().sidebar_accent;
    button(id, icon)
        .debug_selector(move || id.to_owned())
        .text_color(cx.theme().muted_foreground)
        .hover(|this| this.bg(filled))
        .when(shown, |this| {
            this.bg(filled)
                .text_color(cx.theme().sidebar_accent_foreground)
        })
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

impl Workbench {
    const fn page_shown(&self, page: Page) -> bool {
        match page {
            Page::Tasks => !self.prefs.hidden.tasks,
            Page::Automations => !self.prefs.hidden.automations,
            Page::Artifacts => self.prefs.hidden.artifacts_shown,
            Page::Skills => self.prefs.hidden.skills_shown,
        }
    }

    /// The rail as a column, or with hiding on the strip at the edge that brings it out over the content.
    pub(super) fn rail(&self, window: &Window, cx: &Context<Self>) -> Div {
        let rail = &self.prefs.rail;
        if !rail.auto_hide {
            let column = self.rail_column(window, cx).w_10().flex_none();
            return div().flex().flex_none().child(column);
        }
        let lip = div()
            .id("rail-lip")
            .debug_selector(|| "rail-lip".to_owned())
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w_1p5()
            .on_hover(cx.listener(|this, over: &bool, _, cx| this.rail_hovered(*over, cx)));
        let peeking = rail.peeking.then(|| {
            deferred(
                self.rail_column(window, cx)
                    .absolute()
                    .top_1p5()
                    .bottom_1p5()
                    .left_1p5()
                    .w_12()
                    .rounded_xl()
                    .border_1()
                    .bg(cx.theme().sidebar)
                    .shadow_lg()
                    .occlude(),
            )
            .with_priority(1)
        });
        // Over the whole body, so that the content takes the width that the column had.
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .child(lip)
            .children(peeking)
    }

    fn rail_column(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let auto_hide = self.prefs.rail.auto_hide;
        let board = self.prefs.board.available && !self.sidebar.hidden;
        let pages: Vec<Page> = PAGES
            .into_iter()
            .filter(|&page| self.page_shown(page))
            .collect();
        let reveal = self.reveal_current_in_front();
        // The application menu, the sidebar, the activity, the browser, the menu and the settings.
        let fixed = 6 + usize::from(reveal) + usize::from(board);
        let height = f32::from(window.viewport_size().height) - OUTSIDE;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "few"
        )]
        let room = (height / SLOT).max(0.) as usize;
        let (on_rail, folded) = pages.split_at(staying(pages.len(), room, fixed));
        let shown: Vec<usize> = ENTRIES
            .iter()
            .enumerate()
            .filter(|&(_, &id)| match id {
                "rail-reveal" => reveal,
                "rail-board" => board,
                "rail-tasks" | "rail-automations" | "rail-artifacts" | "rail-skills" => {
                    on_rail.iter().any(|page| page.id() == id)
                }
                _ => true,
            })
            .map(|(at, _)| at)
            .collect();
        div()
            .id("rail")
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.move_along_rail(&shown, event, window, cx);
            }))
            .group("rail")
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_1()
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .when(auto_hide, |column| {
                column
                    .on_hover(cx.listener(|this, over: &bool, _, cx| this.rail_hovered(*over, cx)))
                    // Its own menus are outside of it: a press in one of them is over once it is let go.
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.release_rail(cx)),
                    )
            })
            // Also where the compositor draws the title bar, so that it is always in one place.
            .child(
                div()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.prefs.rail.held = Some(Held::Pressed)),
                    )
                    .child(Self::app_menu_button(cx)),
            )
            .children(self.rail_pages(on_rail, cx).into_iter().flatten())
            .child(self.rail_menu(folded.to_vec(), cx))
            .child(div().flex_1())
            // As on Orca's rail, while the list of workspaces is in front: Reveal current, then the board.
            .children(reveal.then(|| self.rail_stop(self.reveal_button(cx), "rail-reveal", cx)))
            .children(board.then(|| self.rail_stop(self.board_entry(cx), "rail-board", cx)))
            .child(
                div()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.prefs.rail.held = Some(Held::Pressed)),
                    )
                    .child(self.account_menu(cx)),
            )
            .child(self.hide_handle(cx))
    }

    /// The focus of each of `ENTRIES`.
    pub(super) fn rail_keys(&self, cx: &App) -> &[FocusHandle] {
        let keys = &self.prefs.rail.keys;
        keys.get_or_init(|| std::array::from_fn(|_| cx.focus_handle()))
    }

    /// Up, Down, Home and End on the rail.
    fn move_along_rail(
        &self,
        shown: &[usize],
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let keys = self.rail_keys(cx);
        let Some(current) = shown.iter().position(|&at| keys[at].is_focused(window)) else {
            return;
        };
        let Some(next) = moved(&event.keystroke.key, current, shown.len()) else {
            return;
        };
        cx.stop_propagation();
        self.prefs.rail.last.set(shown[next]);
        keys[shown[next]].focus(window, cx);
        cx.notify();
    }

    /// Let the keys reach an entry of the rail. Only one of them is a stop of Tab, and a press of the pointer
    /// leaves the keys where they are.
    fn rail_stop(&self, entry: Stateful<Div>, id: &str, cx: &App) -> Stateful<Div> {
        let Some(at) = ENTRIES.iter().position(|&one| one == id) else {
            return entry;
        };
        let last = self.prefs.rail.last.get();
        let handle = self.rail_keys(cx)[at].clone().tab_stop(at == last);
        let ring = cx.theme().ring;
        entry
            .track_focus(&handle)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(move |this| this.border_color(ring))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    }

    /// The buttons above the menu of the rail.
    fn rail_pages(&self, on_rail: &[Page], cx: &Context<Self>) -> [Option<Stateful<Div>>; 7] {
        let shown = |overlay| self.overlay == Some(overlay);
        let page = |page: Page| {
            on_rail.contains(&page).then(|| {
                let entry = entry(
                    page.id(),
                    page.icon(),
                    shown(page.overlay()),
                    page.action(),
                    cx,
                );
                self.rail_stop(entry, page.id(), cx)
            })
        };
        let fixed = |id, icon, shown, action| {
            Some(self.rail_stop(entry(id, icon, shown, action, cx), id, cx))
        };
        [
            fixed(
                "rail-sidebar",
                IconName::PanelLeft,
                false,
                Box::new(ToggleSidebar),
            ),
            fixed(
                "rail-activity",
                IconName::Bell,
                shown(Overlay::Activity),
                Box::new(ShowActivity),
            ),
            page(Page::Tasks),
            page(Page::Automations),
            page(Page::Artifacts),
            fixed(
                "rail-browser",
                IconName::Globe,
                shown(Overlay::Browser),
                Box::new(ShowBrowser),
            ),
            page(Page::Skills),
        ]
    }

    /// The handle on the edge of the rail, which hides it and keeps it open.
    fn hide_handle(&self, cx: &Context<Self>) -> Stateful<Div> {
        let auto_hide = self.prefs.rail.auto_hide;
        let (icon, said) = if auto_hide {
            (IconName::Pin, tr("Keep rail open"))
        } else {
            (IconName::ChevronLeft, tr("Hide rail"))
        };
        button("rail-hide", icon)
            .debug_selector(|| "rail-hide".to_owned())
            .absolute()
            .top_1_2()
            .right_0()
            .w_3()
            .bg(cx.theme().sidebar_accent)
            .invisible()
            .group_hover("rail", Styled::visible)
            .tooltip(move |window, cx| Tooltip::new(said).build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                // The pointer is on the rail, which stays out until it leaves.
                this.prefs.rail.peeking = !this.prefs.rail.auto_hide;
                this.flip_rail_hiding(window, cx);
            }))
    }

    /// Whether the list of workspaces is in front, which a page in the place of the panes takes from it.
    const fn reveal_current_in_front(&self) -> bool {
        !self.sidebar.hidden
            && !matches!(
                self.overlay,
                Some(
                    Overlay::Activity
                        | Overlay::Tasks
                        | Overlay::Automations
                        | Overlay::Artifacts
                        | Overlay::Skills
                        | Overlay::Settings
                        | Overlay::Guide
                        | Overlay::SetupGuide
                        | Overlay::FeatureTour
                        | Overlay::StartPage
                )
            )
    }

    /// The button that opens the workspace board and closes it.
    fn board_entry(&self, cx: &Context<Self>) -> Stateful<Div> {
        let open = self.overlay == Some(Overlay::Board);
        let said = if open {
            "Close workspace board"
        } else {
            "Workspace board"
        };
        entry(
            "rail-board",
            IconName::Kanban,
            open,
            Box::new(ToggleBoard),
            cx,
        )
        .tooltip(move |window, cx| Tooltip::new(crate::i18n::tr(said)).build(window, cx))
    }

    /// The menu of what is on the rail: "Customize", or "More" when pages no longer fit on it.
    fn rail_menu(&self, folded: Vec<Page>, cx: &Context<Self>) -> Div {
        let (id, icon, label) = if folded.is_empty() {
            ("rail-customize", IconName::Ellipsis, "Customize")
        } else {
            ("rail-more", IconName::Ellipsis, "More")
        };
        let workbench = cx.weak_entity();
        let changed = workbench.clone();
        let open = self.prefs.rail.held == Some(Held::Menu);
        let trigger = Button::new(id)
            .debug_selector(move || id.to_owned())
            .ghost()
            .icon(icon)
            .selected(open)
            .tooltip(tr(label));
        div().child(
            Popover::new("rail-menu")
                .anchor(Anchor::TopLeft)
                .open(open)
                .on_open_change(move |open, _, cx| {
                    let open = *open;
                    let _ = changed.update(cx, |this, cx| {
                        this.prefs.rail.held = open.then_some(Held::Menu);
                        cx.notify();
                    });
                })
                .trigger(trigger)
                .content(move |_, _, cx| {
                    let rows = workbench
                        .upgrade()
                        .map(|this| this.update(cx, |this, cx| this.rail_rows(&folded, cx)));
                    div().children(rows)
                }),
        )
    }

    fn rail_rows(&self, folded: &[Page], cx: &Context<Self>) -> Div {
        let row = |id: String, icon: IconName, said: &'static str, ticked: Option<bool>| {
            let selector = id.clone();
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().muted))
                .child(Icon::new(icon).size_3p5())
                .child(div().flex_1().child(tr(said)))
                .children(ticked.map(|ticked| {
                    div()
                        .w_3()
                        .children(ticked.then(|| Icon::new(IconName::Check).size_3()))
                }))
        };
        let pages = folded.iter().map(|&page| {
            let id = format!("rail-more-{}", page.id());
            row(id, page.icon(), page.label(), None).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.prefs.rail.held = None;
                    window.dispatch_action(page.action(), cx);
                    cx.notify();
                },
            ))
        });
        let shown = PAGES.map(|page| {
            let id = format!("rail-show-{}", page.id());
            row(id, page.icon(), page.label(), Some(self.page_shown(page))).on_click(cx.listener(
                move |this, _, window, cx| {
                    let show = !this.page_shown(page);
                    this.put_setting(page.setting(), Some(show.into()), window, cx);
                },
            ))
        });
        let hiding = row(
            "rail-auto-hide".to_owned(),
            IconName::PanelLeftDashed,
            "Auto-hide rail",
            Some(self.prefs.rail.auto_hide),
        )
        .on_click(cx.listener(|this, _, window, cx| {
            // The pointer is in the menu, beside the rail: it goes unless the pointer comes back.
            this.prefs.rail.peeking = !this.prefs.rail.auto_hide;
            this.prefs.rail.held = None;
            this.flip_rail_hiding(window, cx);
            this.rail_hovered(false, cx);
        }));
        let line = || div().h_px().my_1().bg(cx.theme().border);
        div()
            .flex()
            .flex_col()
            .min_w(px(200.))
            .text_sm()
            .children(pages)
            .when(!folded.is_empty(), |rows| rows.child(line()))
            .children(shown)
            .child(line())
            .child(hiding)
    }

    fn flip_rail_hiding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new = Some((!self.prefs.rail.auto_hide).into());
        self.put_setting("appearance.app_rail_auto_hide", new, window, cx);
    }

    /// The pointer came onto the hidden rail or its edge, or left it.
    fn rail_hovered(&mut self, over: bool, cx: &Context<Self>) {
        let rail = &mut self.prefs.rail;
        rail.hovered = over;
        // Back on the rail, a menu that says nothing of closing is done with.
        if over && rail.held == Some(Held::Pressed) {
            rail.held = None;
        }
        let wait = if over { PEEK } else { HIDE };
        rail.wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                let rail = &mut this.prefs.rail;
                let out = rail.hovered || rail.held.is_some() && rail.peeking;
                if rail.peeking != out {
                    rail.peeking = out;
                    cx.notify();
                }
            });
        }));
    }

    /// A press outside of the rail ended: what was held open for it may go.
    fn release_rail(&mut self, cx: &Context<Self>) {
        if self.prefs.rail.held == Some(Held::Pressed) {
            self.prefs.rail.held = None;
            self.rail_hovered(false, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{moved, staying};

    #[test]
    fn the_arrows_go_round_the_rail() {
        assert_eq!(moved("down", 2, 3), Some(0));
        assert_eq!(moved("up", 0, 3), Some(2));
        assert_eq!(moved("home", 2, 3), Some(0));
        assert_eq!(moved("end", 0, 3), Some(2));
        assert_eq!(moved("left", 0, 3), None);
        assert_eq!(moved("down", 0, 0), None);
    }

    #[test]
    fn pages_leave_a_low_rail_from_the_bottom_up() {
        assert_eq!(staying(3, 20, 6), 3);
        assert_eq!(staying(3, 9, 6), 3);
        assert_eq!(staying(3, 8, 6), 2);
        assert_eq!(staying(3, 2, 6), 0);
    }
}
