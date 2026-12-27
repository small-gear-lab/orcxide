// The search of the bots and the seam that drags their section follow Orca (https://github.com/stablyai/orca), commit
// f1b33602821c:
//   src/renderer/src/components/bots/BotSidebarSearch.tsx
//   src/renderer/src/components/sidebar/SidebarBotsSplit.tsx
//   src/shared/sidebar-bots-height.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The section of the bots as a whole: finding a bot by its name or purpose, and how tall the section may be.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Bot, soul_description};

use super::Workbench;
use super::bots::said;
use crate::i18n::tr;

/// The shortest the section can be dragged to, in pixels, as in Orca.
const SHORTEST: f32 = 88.;
/// How much of the window is left to the rest of the sidebar.
const LEFT_OVER: f32 = 240.;

/// What is dragged while the seam under the section is.
pub(super) struct Seam;

impl Render for Seam {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl Workbench {
    /// Open the field that searches the bots, or close it.
    pub(super) fn toggle_bot_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bots.search.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
            return;
        }
        self.read_purposes();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search bots")));
        cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => cx.notify(),
            // Return opens the first that matches.
            InputEvent::PressEnter { .. } => {
                let query = this.bot_query(cx);
                let first = this.bots.list.iter().find(|b| this.bot_matches(b, &query));
                if let Some(folder) = first.map(|bot| bot.folder.clone()) {
                    this.bots.search = None;
                    this.open_bot(&folder, window, cx);
                }
            }
            _ => {}
        })
        .detach();
        input.update(cx, |input, cx| input.focus(window, cx));
        self.bots.search = Some(input);
        cx.notify();
    }

    /// Empty the search, which stays open.
    pub(super) fn clear_bot_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.bots.search.clone() {
            input.update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
        }
    }

    /// What each bot is for, read once for a search.
    pub(super) fn read_purposes(&mut self) {
        self.bots.purposes = self
            .bots
            .list
            .iter()
            .filter_map(|bot| {
                let soul = std::fs::read_to_string(bot.home.join("SOUL.md")).ok()?;
                Some((bot.folder.clone(), soul_description(&soul)?.to_lowercase()))
            })
            .collect();
    }

    /// The words that are searched for, in lower case.
    pub(super) fn bot_query(&self, cx: &App) -> Vec<String> {
        let typed = self.bots.search.as_ref();
        let typed = typed.map_or_default(|input| input.read(cx).value().to_lowercase());
        typed.split_whitespace().map(str::to_owned).collect()
    }

    /// Whether each word is in the name of the bot or in what it is for.
    pub(super) fn bot_matches(&self, bot: &Bot, words: &[String]) -> bool {
        let name = bot.name.to_lowercase();
        let purpose = self.bots.purposes.get(&bot.folder);
        words
            .iter()
            .all(|word| name.contains(word) || purpose.is_some_and(|p| p.contains(word)))
    }

    pub(super) fn bot_search_field(&self, cx: &Context<Self>) -> Option<Div> {
        let input = self.bots.search.as_ref()?;
        Some(
            div()
                .flex_none()
                .px_2()
                .py_1()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.toggle_bot_search(window, cx);
                    }
                }))
                .child(
                    Input::new(input)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).size_3p5()),
                ),
        )
    }

    pub(super) fn drag_bots_height(
        &mut self,
        event: &DragMoveEvent<Seam>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tallest = (f32::from(window.viewport_size().height) - LEFT_OVER).max(SHORTEST);
        let height = f32::from(event.event.position.y - event.bounds.origin.y);
        let height = height.clamp(SHORTEST, tallest).round();
        let height = format!("{height}").parse().unwrap_or(u16::MAX);
        self.set_bots_height(Some(height), cx);
    }

    fn set_bots_height(&mut self, height: Option<u16>, cx: &mut Context<Self>) {
        if self.bots.height == height {
            return;
        }
        self.bots.height = height;
        let kept = self
            .bots
            .store
            .as_ref()
            .map(|s| s.set_section_height(height));
        if let Some(Err(error)) = kept {
            self.sidebar.report(said(&error));
        }
        cx.notify();
    }

    /// The seam under the section: dragging sets how tall it may be, a double click goes back to the usual.
    pub(super) fn bots_resize_handle(cx: &Context<Self>) -> Stateful<Div> {
        let lit = cx.theme().drag_border;
        div()
            .id("bots-resize")
            .debug_selector(|| "bots-resize".to_owned())
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(px(5.))
            .cursor_row_resize()
            .hover(move |seam| seam.bg(lit))
            .on_drag(Seam, |_, _, _, cx| cx.new(|_| Seam))
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    this.set_bots_height(None, cx);
                }
            }))
    }
}
