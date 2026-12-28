//! What is pointed at and chosen on the page while elements are picked or annotated: the element under the pointer,
//! those chosen together, and what is drawn over them.
//!
//! The behaviour and its wording follow Orca (<https://github.com/stablyai/orca>) at commit ac959917b:
//! `src/renderer/src/components/browser-pane/annotate/grab/{browser-multi-selection,use-browser-page-grab-multi-selection,
//! grab-toast-messages}.ts`, `annotate/use-browser-grab-shortcuts.ts` and `annotate/palette/palette-selection-bar.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::{Ask, queue};
use crate::browser::Outline;
use crate::design::{self, Picked, SELECTED};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

/// How far the pointer moves before the element under it is asked again, in pixels of the page.
const MOVED: f32 = 4.;

/// As many steps from the element under the pointer as are followed.
const STEPS: usize = 64;

/// What a pick of the page is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Picking {
    /// The one element: its menu, or the card of its annotation.
    One,
    /// Into or out of the selection.
    Together,
}

#[derive(Default)]
pub(in crate::workbench) struct Selecting {
    /// Where on the page was pointed last.
    point: Option<(f32, f32)>,
    /// From the element at that point, to parents, children and siblings.
    steps: String,
    pub(super) hovered: Option<Picked>,
    pub(in crate::workbench) selected: Vec<Picked>,
    /// What is drawn over the page now.
    pub(super) drawn: Vec<Outline>,
}

/// An address without what of it is left out of a picked element's.
fn without_query(url: &str) -> &str {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    url[..end].trim_end_matches('/')
}

/// The box over `picked`; one that stays put as the page scrolls is placed in the screen.
fn outline(picked: &Picked, label: Option<String>, number: Option<usize>) -> Outline {
    let fixed = picked.style("position", "") == Some("fixed");
    let area = if fixed {
        picked.target.rect_viewport
    } else {
        picked.target.rect_page
    };
    Outline {
        x: area.x,
        y: area.y,
        width: area.width,
        height: area.height,
        fixed,
        label,
        number,
    }
}

impl Selecting {
    /// The next move of the pointer is asked about, however small.
    pub(super) const fn forget_point(&mut self) {
        self.point = None;
    }

    /// Put `picked` into the selection, or take it out; what is said of it.
    pub(in crate::workbench) fn toggle(&mut self, picked: Picked) -> String {
        if let Some(at) = self.selected.iter().position(|o| o.key() == picked.key()) {
            self.selected.remove(at);
            return tr("Removed from selection").to_owned();
        }
        if self.selected.len() >= SELECTED {
            return trf(
                "Maximum {} elements per selection",
                &[&SELECTED.to_string()],
            );
        }
        self.selected.push(picked);
        match self.selected.len() {
            1 => tr("1 element selected").to_owned(),
            count => trf("{} elements selected", &[&count.to_string()]),
        }
    }
}

impl Workbench {
    /// Whether a click on the page picks an element.
    pub(super) const fn picks(&self) -> bool {
        self.browser.picking || self.browser.annotations.on
    }

    /// Whether the element under the pointer is followed: nothing picked waits for what to do with it.
    const fn follows_pointer(&self) -> bool {
        self.picks() && self.browser.grabbed.is_none() && self.browser.annotations.card.is_none()
    }

    /// Ask something of the page that does not take it from an agent.
    fn ask_quietly(&mut self, what: Ask, window: &Window, cx: &mut Context<Self>) {
        if self.browser.picture.is_some() {
            queue(&mut self.browser.waiting, what);
            self.do_waiting(window, cx);
        }
    }

    /// The pointer is at `point` of the page.
    pub(super) fn point_at(&mut self, point: (f32, f32), window: &Window, cx: &mut Context<Self>) {
        if !self.follows_pointer() {
            return;
        }
        let selecting = &mut self.browser.selecting;
        let still =
            |(x, y): (f32, f32)| (point.0 - x).abs() <= MOVED && (point.1 - y).abs() <= MOVED;
        if selecting.point.is_some_and(still) {
            return;
        }
        selecting.point = Some(point);
        selecting.steps.clear();
        self.ask_quietly(Ask::Hover(point.0, point.1, String::new()), window, cx);
    }

    /// A click on the page while elements are picked; with Shift or Ctrl it adds to those chosen.
    pub(super) fn pick_at(
        &mut self,
        point: (f32, f32),
        together: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let selecting = &mut self.browser.selecting;
        selecting.point = Some(point);
        selecting.steps.clear();
        let how = if together {
            Picking::Together
        } else {
            selecting.selected.clear();
            Picking::One
        };
        self.browse(Ask::Pick(point.0, point.1, String::new(), how), window, cx);
    }

    /// The keys of picking; false for one that is the page's.
    pub(super) fn key_in_picking(
        &mut self,
        stroke: &Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let held = stroke.modifiers;
        if !self.picks() || held.alt || self.browser.annotations.card.is_some() {
            return false;
        }
        let selected = !self.browser.selecting.selected.is_empty();
        let pointed = self.browser.selecting.hovered.is_some() || self.browser.grabbed.is_some();
        match stroke.key.as_str() {
            "c" if held.control && selected => self.copy_selection(false, cx),
            "x" if held.control && selected => self.copy_selection(true, cx),
            "escape" if selected && !held.control => self.clear_selection(cx),
            key @ ("up" | "down" | "left" | "right") if pointed && !held.control && !held.shift => {
                let selecting = &mut self.browser.selecting;
                if selecting.steps.len() < STEPS {
                    selecting.steps.push(match key {
                        "up" => 'u',
                        "down" => 'd',
                        "left" => 'l',
                        _ => 'r',
                    });
                }
                let Some((x, y)) = selecting.point else {
                    return false;
                };
                let steps = selecting.steps.clone();
                let what = if self.browser.grabbed.is_some() {
                    Ask::Pick(x, y, steps, Picking::One)
                } else {
                    Ask::Hover(x, y, steps)
                };
                self.ask_quietly(what, window, cx);
            }
            "enter" if pointed && self.browser.grabbed.is_none() => {
                let Some((x, y)) = self.browser.selecting.point else {
                    return false;
                };
                let steps = self.browser.selecting.steps.clone();
                let how = if held.shift || held.control {
                    Picking::Together
                } else {
                    Picking::One
                };
                self.browse(Ask::Pick(x, y, steps, how), window, cx);
            }
            _ => return false,
        }
        true
    }

    /// The elements chosen, as text for the clipboard; a cut takes them out of the selection.
    pub(in crate::workbench) fn copy_selection(&mut self, cut: bool, cx: &mut Context<Self>) {
        let selected = &self.browser.selecting.selected;
        if selected.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(design::contents_of(selected)));
        let count = selected.len().to_string();
        let said = match (cut, selected.len()) {
            (false, 1) => tr("Copied").to_owned(),
            (false, _) => trf("Copied {} elements", &[&count]),
            (true, 1) => tr("Cut").to_owned(),
            (true, _) => trf("Cut {} elements", &[&count]),
        };
        self.browser.said = Some(said.into());
        if cut {
            self.browser.selecting.selected.clear();
        }
        cx.notify();
    }

    pub(super) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.browser.selecting.selected.clear();
        cx.notify();
    }

    /// What is to be over the page: the element pointed at, those chosen and the annotated ones, numbered.
    fn layer(&self) -> Vec<Outline> {
        if !self.picks() {
            return Vec::new();
        }
        let selecting = &self.browser.selecting;
        let url = without_query(&self.browser.place.url);
        let notes = self.browser.annotations.notes.get(&self.browser.shown);
        let kept = notes.into_iter().flatten().enumerate();
        let annotated = kept.flat_map(|(at, note)| {
            std::iter::once(&note.picked)
                .chain(&note.more)
                .filter(|picked| without_query(&picked.page.sanitized_url) == url)
                .map(move |picked| outline(picked, None, Some(at + 1)))
        });
        let selected = selecting.selected.iter().enumerate();
        let selected = selected.map(|(at, picked)| outline(picked, None, Some(at + 1)));
        let grabbed = self.browser.grabbed.as_ref().map(|grabbed| &grabbed.picked);
        let carded = self
            .browser
            .annotations
            .card
            .as_ref()
            .map(|card| &card.picked);
        let pointed = grabbed.or(carded).or(selecting.hovered.as_ref());
        let pointed = pointed.map(|picked| outline(picked, Some(picked.outline_label()), None));
        annotated.chain(selected).chain(pointed).collect()
    }

    /// Draw over the page what is to be there, when it is not what is there.
    pub(in crate::workbench) fn redraw_layer(&mut self, window: &Window, cx: &mut Context<Self>) {
        let layer = self.layer();
        if layer != self.browser.selecting.drawn && self.browser.picture.is_some() {
            self.browser.selecting.drawn.clone_from(&layer);
            self.ask_quietly(Ask::Layer(layer), window, cx);
        }
    }

    /// Each chosen element by its number, with what takes it out.
    fn picked_chips(&self, cx: &Context<Self>) -> Vec<Div> {
        let muted = cx.theme().muted_foreground;
        let chips =
            self.browser
                .selecting
                .selected
                .iter()
                .enumerate()
                .map(|(at, picked)| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child((at + 1).to_string())
                        .child(
                            div()
                                .text_color(muted)
                                .child(picked.target.tag_name.clone()),
                        )
                        .child(div().max_w(px(140.)).truncate().child(picked.chip_label()))
                        .child(button(("selection-remove", at), "×", false, cx).on_click(
                            cx.listener(move |this, _, window, cx| {
                                let selected = &mut this.browser.selecting.selected;
                                if at < selected.len() {
                                    selected.remove(at);
                                }
                                this.redraw_layer(window, cx);
                                cx.notify();
                            }),
                        ))
                });
        chips.collect()
    }

    /// Over the page: what is chosen together, and what can be done with it.
    pub(super) fn picked_bar(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let selected = &self.browser.selecting.selected;
        if selected.is_empty() || !self.picks() || self.browser.annotations.card.is_some() {
            return None;
        }
        let count = selected.len().to_string();
        let annotate = self.browser.annotations.on.then(|| {
            button(
                "selection-annotate",
                trf("Annotate ({})", &[&count]),
                true,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.annotate_selection(window, cx)))
        });
        let actions = div()
            .flex()
            .flex_none()
            .gap_1()
            .children(annotate)
            .child(
                button("selection-copy", tr("Copy"), false, cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.copy_selection(false, cx);
                        this.redraw_layer(window, cx);
                    },
                )),
            )
            .child(
                button("selection-cut", tr("Cut"), false, cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.copy_selection(true, cx);
                        this.redraw_layer(window, cx);
                    },
                )),
            )
            .child(
                button("selection-clear", tr("Clear selection"), false, cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.clear_selection(cx);
                        this.redraw_layer(window, cx);
                    },
                )),
            );
        let bar = div()
            .id("selection-bar")
            .debug_selector(|| "selection-bar".to_owned())
            .occlude()
            .flex()
            // In a narrow pane what can be done goes under what was chosen.
            .flex_wrap()
            .justify_center()
            .max_w_full()
            .items_center()
            .gap_2()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .child(
                div()
                    .id("selection-chips")
                    .flex()
                    .max_w_full()
                    .min_w_0()
                    .gap_1()
                    .overflow_x_scroll()
                    .children(self.picked_chips(cx)),
            )
            .child(actions);
        Some(
            div()
                .id("selection-place")
                .absolute()
                .top_2()
                .left_2()
                .right_2()
                .flex()
                .justify_center()
                .child(bar),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Selecting;
    use crate::design::{Picked, SELECTED, tests::BUTTON};

    #[test]
    fn a_selection_takes_an_element_once_and_no_more_than_its_limit() {
        let numbered = |at: usize| {
            let mut picked = Picked::read(BUTTON).expect("read");
            picked.target.selector = format!("li:nth-of-type({at})");
            picked
        };
        let mut selecting = Selecting::default();
        assert_eq!(selecting.toggle(numbered(0)), "1 element selected");
        assert_eq!(selecting.toggle(numbered(1)), "2 elements selected");
        assert_eq!(selecting.toggle(numbered(0)), "Removed from selection");
        for at in 2..=SELECTED {
            selecting.toggle(numbered(at));
        }
        assert_eq!(selecting.selected.len(), SELECTED);
        assert_eq!(
            selecting.toggle(numbered(SELECTED + 1)),
            "Maximum 32 elements per selection"
        );
        assert_eq!(selecting.selected.len(), SELECTED);
    }
}
