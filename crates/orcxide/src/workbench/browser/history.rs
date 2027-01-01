//! What the address bar suggests while it is typed into, and the list of the visited pages.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/browser-pane/assemble-chrome/address-bar/` and
//! `src/renderer/src/components/browser-pane/history/BrowserHistoryDialog.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{
    Cut, Delete, Escape, Input, InputEvent, InputState, MoveDown, MoveUp,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

use super::{Ask, Fields};
use crate::browser::BrowserTab;
use crate::browser::history::{History, Since, Suggestion, Visit};
use crate::dates;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// How many rows of the list are drawn before more are asked for.
const ROWS: usize = 150;
/// How many more each time.
const MORE: usize = 200;

#[derive(Default)]
pub(super) struct Visits {
    pub(super) history: History,
    /// The address each tab was last seen at, so that turning to a tab is no visit.
    seen: BTreeMap<String, String>,
    suggested: Option<Suggested>,
    pub(super) listed: Option<Listed>,
    /// What "Clear history" took away, for as long as it can be put back.
    cleared: Vec<Visit>,
}

/// The rows under the address bar.
struct Suggested {
    rows: Vec<Suggestion>,
    /// The row that the arrows are on; the bar holds its address then.
    chosen: Option<usize>,
    /// What was typed.
    typed: String,
    /// What the bar was completed to from it, whose end is selected.
    completion: Option<String>,
}

/// The list of the visited pages, while it is shown.
pub(super) struct Listed {
    drawn: usize,
}

pub(super) fn now() -> i64 {
    Timestamp::now().as_millisecond()
}

/// The history of the user; none in a test.
pub(in crate::workbench) fn kept() -> History {
    let places = orcxide_core::Places::of_user().filter(|_| !cfg!(test));
    History::read(places.map(|places| places.registry.with_file_name("browser-history.json")))
}

/// The field that the list is searched with, and what listens to it.
pub(super) fn field(
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search history")));
    let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
        InputEvent::Change => {
            if let Some(listed) = &mut this.browser.visits.listed {
                listed.drawn = ROWS;
            }
            cx.notify();
        }
        InputEvent::PressEnter { .. } => {
            if let Some(url) = this.listed_urls(cx).into_iter().next() {
                this.open_visited(url, window, cx);
            }
        }
        _ => {}
    });
    (input, events)
}

/// The day of a moment, and its time, where the user is.
fn day_and_time(at: i64) -> (jiff::civil::Date, String) {
    let at = Timestamp::from_millisecond(at).unwrap_or_default();
    let at = ZonedDateTime::new(at, TimeZone::system());
    (at.date(), dates::time(at.datetime()))
}

fn heading(day: jiff::civil::Date) -> String {
    let today = ZonedDateTime::now().date();
    if day == today {
        tr("Today").to_owned()
    } else if today.yesterday().is_ok_and(|yesterday| day == yesterday) {
        tr("Yesterday").to_owned()
    } else {
        dates::whole_day(day.at(0, 0, 0, 0))
    }
}

/// The start of this day where the user is, in milliseconds since 1970.
fn midnight() -> i64 {
    let start = ZonedDateTime::now().start_of_day();
    // Without a start of the day everything is older than it.
    start.map_or_else(|_| now(), |start| start.timestamp().as_millisecond())
}

/// The tab of `open` that shows `url` and is not the one in front, as "Switch to tab" of the address bar of Orca
/// finds one (`use-browser-address-bar-switch-to-tab.ts`, <https://github.com/stablyai/orca>, commit 219953a35e,
/// Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`).
fn switch_to(open: &[&BrowserTab], url: &str, front: Option<&str>) -> Option<String> {
    let found = open
        .iter()
        .find(|tab| tab.url == url && Some(tab.id.as_str()) != front);
    found.map(|tab| tab.id.clone())
}

impl Workbench {
    /// Take note of where the shown tab is, after the page was looked at.
    pub(super) fn visited(&mut self, url: &str, title: &str, cx: &mut Context<Self>) {
        let visits = &mut self.browser.visits;
        let before = visits
            .seen
            .insert(self.browser.shown.clone(), url.to_owned());
        let written = if before.as_deref() == Some(url) {
            visits.history.retitle(url, title)
        } else {
            visits.history.visit(url, title, now())
        };
        if let Err(problem) = written {
            self.browser.said = Some(problem.into());
            cx.notify();
        }
    }

    /// Take in the pages of another browser, and say how many are kept.
    pub(in crate::workbench) fn merge_history(
        &mut self,
        visits: Vec<Visit>,
    ) -> Result<usize, String> {
        self.browser.visits.history.merge(visits)
    }

    /// How many pages of the history have `sought` in them.
    #[cfg(test)]
    pub(in crate::workbench) fn pages_of_history(&self, sought: &str) -> usize {
        self.browser.visits.history.rows(sought).len()
    }

    /// Read the history of the user, when the browser has not done so yet.
    pub(in crate::workbench) fn read_history(&mut self) {
        if self.browser.fields.is_none() && self.browser.visits.history.is_empty() {
            self.browser.visits.history = kept();
        }
    }

    /// The titles and addresses of the few visited pages that have `typed`.
    pub(in crate::workbench) fn visited_pages(&self, typed: &str) -> Vec<(String, String)> {
        let pages = self.browser.visits.history.pages(typed, now()).into_iter();
        pages
            .map(|visit| (visit.title.clone(), visit.url.clone()))
            .collect()
    }

    /// What is typed into the address bar has changed, or the bar was pressed.
    pub(super) fn suggest_visits(&mut self, cx: &mut Context<Self>) {
        let Some(fields) = &self.browser.fields else {
            return;
        };
        let typed = fields.address.read(cx).value().to_string();
        self.offer_visits(typed, None, cx);
    }

    /// A key was typed into the address bar: what it is the start of is put after it, and selected.
    pub(super) fn type_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.browser.fields else {
            return;
        };
        let address = fields.address.clone();
        let (typed, cursor) = {
            let input = address.read(cx);
            (input.value().to_string(), input.cursor())
        };
        let suggested = self.browser.visits.suggested.as_ref();
        let before = suggested.map_or("", |suggested| suggested.typed.as_str());
        // One more letter at the end; what is pasted or deleted is not completed.
        let mut letters = typed.chars();
        letters.next_back();
        let head = letters.as_str();
        let one_more = cursor == typed.len()
            && (head.is_empty() || head == before)
            && !before.starts_with(&typed);
        let history = &self.browser.visits.history;
        let completion = one_more.then(|| history.completion(&typed, now()));
        let completion = completion.flatten();
        if let Some(text) = completion.clone() {
            let selected = typed.len()..text.len();
            address.update(cx, |input, cx| {
                input.set_value(text, window, cx);
                input.set_selected_range(selected, cx);
            });
        }
        self.offer_visits(typed, completion, cx);
    }

    fn offer_visits(&mut self, typed: String, completion: Option<String>, cx: &mut Context<Self>) {
        let config = self.browser_config().unwrap_or_default();
        let rows = self.browser.visits.history.suggestions(
            &typed,
            completion.as_deref(),
            now(),
            config.search_engine,
            &config.kagi_session_link,
        );
        self.browser.visits.suggested = Some(Suggested {
            rows,
            chosen: None,
            typed,
            completion,
        });
        cx.notify();
    }

    pub(super) fn drop_suggestions(&mut self, cx: &mut Context<Self>) {
        if self.browser.visits.suggested.take().is_some() {
            cx.notify();
        }
    }

    /// Go `by` rows down the suggestions, showing the address of the row in the bar. Above the first one is what was
    /// typed.
    fn choose_suggestion(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.browser.fields else {
            return;
        };
        let Some(suggested) = &mut self.browser.visits.suggested else {
            return self.suggest_visits(cx);
        };
        let count = suggested.rows.len();
        if count == 0 {
            return;
        }
        suggested.chosen = match (suggested.chosen, by > 0) {
            // The first row is what Enter does already.
            (None, true) => Some(usize::from(count > 1 && !suggested.typed.is_empty())),
            (None, false) => Some(count - 1),
            (Some(at), true) => Some((at + 1) % count),
            (Some(at), false) => at.checked_sub(1),
        };
        let shown = suggested.chosen.and_then(|at| suggested.rows.get(at));
        let own = suggested.completion.as_ref().unwrap_or(&suggested.typed);
        // The first row of a completion is what the bar was completed to.
        let first = suggested.completion.is_some() && suggested.chosen == Some(0);
        let shown = shown.filter(|_| !first);
        let shown = shown.map_or_else(|| own.clone(), |row| row.url.clone());
        fields
            .address
            .update(cx, |input, cx| input.set_value(shown, window, cx));
        cx.notify();
    }

    /// Take the chosen row out of the history, and show what was typed again.
    fn forget_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(suggested) = &self.browser.visits.suggested else {
            return;
        };
        let typed = suggested.typed.clone();
        let chosen = suggested.chosen.and_then(|at| suggested.rows.get(at));
        let Some(url) = chosen.filter(|row| row.visited).map(|row| row.url.clone()) else {
            return;
        };
        cx.stop_propagation();
        self.forget(&url, cx);
        if let Some(fields) = &self.browser.fields {
            fields
                .address
                .update(cx, |input, cx| input.set_value(typed, window, cx));
        }
    }

    fn forget(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Err(problem) = self.browser.visits.history.remove(url) {
            self.browser.said = Some(problem.into());
        }
        if let Some(suggested) = &mut self.browser.visits.suggested {
            suggested.rows.retain(|row| row.url != url);
            suggested.chosen = None;
        }
        cx.notify();
    }

    pub(super) fn open_visited(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browser.visits.suggested = None;
        self.browser.visits.listed = None;
        self.browser.visits.cleared.clear();
        self.focus_page(window, cx);
        self.browse(Ask::Open(url), window, cx);
    }

    /// Show the open tab of a suggestion instead of loading its address again.
    fn switch_from_address(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.browser.visits.suggested = None;
        self.browser.visits.listed = None;
        self.focus_page(window, cx);
        self.browse(Ask::ShowTab(id), window, cx);
    }

    /// The address bar, with the keys of its suggestions.
    pub(super) fn address_bar(fields: &Fields, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("browser-address")
            .debug_selector(|| "browser-address".to_owned())
            .flex_1()
            .min_w(px(200.))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                cx.stop_propagation();
                this.choose_suggestion(1, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                cx.stop_propagation();
                this.choose_suggestion(-1, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                let Some(suggested) = this.browser.visits.suggested.take() else {
                    return;
                };
                cx.stop_propagation();
                let changed = suggested.chosen.is_some() || suggested.completion.is_some();
                if let (true, Some(fields)) = (changed, &this.browser.fields) {
                    fields
                        .address
                        .update(cx, |input, cx| input.set_value(suggested.typed, window, cx));
                }
                cx.notify();
            }))
            // Shift+Delete removes the row, as in Orca; it cuts or deletes in a field otherwise.
            .capture_action(cx.listener(|this, _: &Delete, window, cx| {
                if window.modifiers().shift {
                    this.forget_chosen(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Cut, window, cx| {
                if window.modifiers().shift {
                    this.forget_chosen(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.suggest_visits(cx)),
            )
            .child(Input::new(&fields.address))
    }

    /// The suggestions, over the top of the page.
    pub(super) fn suggestion_list(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let suggested = self.browser.visits.suggested.as_ref()?;
        if suggested.rows.is_empty() {
            return None;
        }
        let spot = self.browser_spot();
        let open = self.browser.row_of(spot.through(), &spot.key);
        let front = (self.browser.front_in(spot.through(), &spot.key)).map(|tab| tab.id.as_str());
        let rows = suggested.rows.iter().enumerate().map(|(at, row)| {
            let (url, forgotten) = (row.url.clone(), row.url.clone());
            let switch = switch_to(&open, &row.url, front);
            div()
                .id(("browser-suggestion", at))
                .debug_selector(move || format!("browser-suggestion-{at}"))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .cursor_pointer()
                .when(suggested.chosen == Some(at), |row| {
                    row.bg(cx.theme().accent)
                })
                .hover(|row| row.bg(cx.theme().accent))
                .child(if !row.visited && !row.subtitle.is_empty() {
                    // A search.
                    Icon::new(IconName::Search)
                        .size_4()
                        .flex_none()
                        .text_color(cx.theme().muted_foreground)
                        .into_any_element()
                } else {
                    self.site_icon(&row.url, cx)
                })
                .child(div().min_w_0().truncate().child(row.title.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(row.subtitle.clone()),
                )
                .children(switch.map(|id| {
                    div()
                        .id(("browser-suggestion-switch", at))
                        .debug_selector(move || format!("browser-suggestion-switch-{at}"))
                        .flex_none()
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .text_xs()
                        .child(tr("Switch to tab"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.switch_from_address(id.clone(), window, cx);
                        }))
                }))
                .when(row.visited, |shown| {
                    shown.child(
                        div()
                            .id(("browser-suggestion-remove", at))
                            .debug_selector(move || format!("browser-suggestion-remove-{at}"))
                            .flex_none()
                            .px_1()
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.forget(&forgotten, cx);
                            })),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_visited(url.clone(), window, cx);
                }))
        });
        let list = div()
            .id("browser-suggestions")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.drop_suggestions(cx)))
            .children(rows);
        Some(list)
    }

    pub(super) fn show_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.browser.fields else {
            return;
        };
        let input = fields.sought_visit.clone();
        input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.browser.visits.suggested = None;
        self.browser.visits.listed = Some(Listed { drawn: ROWS });
        self.browser.visits.cleared.clear();
        cx.notify();
    }

    fn close_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser.visits.listed = None;
        self.focus_page(window, cx);
        cx.notify();
    }

    /// The addresses of the rows that fit what is sought.
    fn listed_urls(&self, cx: &App) -> Vec<String> {
        let Some(fields) = &self.browser.fields else {
            return Vec::new();
        };
        let sought = fields.sought_visit.read(cx).value().to_string();
        let rows = self.browser.visits.history.rows(&sought);
        rows.into_iter().map(|visit| visit.url.clone()).collect()
    }

    fn clear_history(&mut self, since: Since, cx: &mut Context<Self>) {
        let (removed, written) = self.browser.visits.history.clear(since);
        self.browser.visits.cleared.extend(removed);
        if let Err(problem) = written {
            self.browser.said = Some(problem.into());
        }
        cx.notify();
    }

    fn undo_clear_history(&mut self, cx: &mut Context<Self>) {
        let removed = std::mem::take(&mut self.browser.visits.cleared);
        if let Err(problem) = self.browser.visits.history.restore(removed) {
            self.browser.said = Some(problem.into());
        }
        cx.notify();
    }

    /// The foot of the list: "Clear history", or how to take that back.
    fn history_foot(&self, cx: &Context<Self>) -> Div {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .cursor_pointer()
                .border_1()
                .border_color(cx.theme().border)
                .child(tr(label))
        };
        let foot = div().flex().flex_wrap().items_center().gap_2();
        if !self.browser.visits.cleared.is_empty() {
            return foot.child(tr("Cleared browsing history")).child(
                button("browser-clear-undo", "Undo")
                    .on_click(cx.listener(|this, _, _, cx| this.undo_clear_history(cx))),
            );
        }
        let clear = |id: &'static str, label: &'static str, since: fn() -> Since| {
            button(id, label)
                .on_click(cx.listener(move |this, _, _, cx| this.clear_history(since(), cx)))
        };
        foot.child(tr("Clear history from"))
            .child(clear("browser-clear-hour", "Last hour", || {
                Since::Moment(now() - 3_600_000)
            }))
            .child(clear("browser-clear-today", "Today", || {
                Since::Moment(midnight())
            }))
            .child(clear("browser-clear-all", "All time", || Since::All))
    }

    /// The rows of the list, under the day of each.
    fn visit_rows(&self, sought: &str, drawn: usize, cx: &Context<Self>) -> Vec<AnyElement> {
        let visits = self.browser.visits.history.rows(sought);
        let remaining = visits.len().saturating_sub(drawn);
        let mut shown: Vec<AnyElement> = Vec::new();
        let mut last = None;
        for (at, visit) in visits.into_iter().take(drawn).enumerate() {
            let (day, time) = day_and_time(visit.last_visited_at);
            if last != Some(day) {
                last = Some(day);
                shown.push(
                    div()
                        .px_2()
                        .pt_2()
                        .text_color(cx.theme().muted_foreground)
                        .child(heading(day))
                        .into_any_element(),
                );
            }
            let (url, forgotten) = (visit.url.clone(), visit.url.clone());
            let title = if visit.title.is_empty() {
                &visit.url
            } else {
                &visit.title
            };
            let row = div()
                .id(("browser-visit", at))
                .debug_selector(move || format!("browser-visit-{at}"))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().accent))
                .child(self.site_icon(&visit.url, cx))
                .child(div().min_w_0().truncate().child(title.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(visit.url.clone()),
                )
                .child(div().flex_none().child(time))
                .child(
                    div()
                        .id(("browser-visit-remove", at))
                        .debug_selector(move || format!("browser-visit-remove-{at}"))
                        .flex_none()
                        .px_1()
                        .child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.forget(&forgotten, cx);
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_visited(url.clone(), window, cx);
                }));
            shown.push(row.into_any_element());
        }
        if remaining > 0 {
            shown.push(
                div()
                    .id("browser-history-more")
                    .px_2()
                    .cursor_pointer()
                    .child(trf("Show more ({} remaining)", &[&remaining.to_string()]))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(listed) = &mut this.browser.visits.listed {
                            listed.drawn += MORE;
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        shown
    }

    pub(super) fn history_view(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let fields = self.browser.fields.as_ref()?;
        let listed = self.browser.visits.listed.as_ref()?;
        let sought = fields.sought_visit.read(cx).value().to_string();
        let rows = self.visit_rows(&sought, listed.drawn, cx);
        let empty = rows.is_empty().then(|| {
            if self.browser.visits.history.rows("").is_empty() {
                tr("Pages you visit will show up here")
            } else {
                tr("No pages match your search")
            }
        });
        let view = div()
            .id("browser-history")
            .debug_selector(|| "browser-history".to_owned())
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .bg(cx.theme().background)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_history(window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(tr("History"))
                    .child(div().flex_1().child(Input::new(&fields.sought_visit)))
                    .child(
                        div()
                            .id("browser-history-close")
                            .debug_selector(|| "browser-history-close".to_owned())
                            .px_2()
                            .cursor_pointer()
                            .child("×")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_history(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("browser-history-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .children(empty),
            )
            .child(self.history_foot(cx));
        Some(view)
    }
}

#[cfg(test)]
mod tests {
    use super::{day_and_time, heading, midnight, now};
    use crate::dates;

    #[test]
    fn a_visit_is_listed_under_its_day() {
        let (today, time) = day_and_time(now());
        assert_eq!(heading(today), "Today");
        assert!(time.ends_with(" AM") || time.ends_with(" PM"), "{time}");
        assert_eq!(heading(today.yesterday().expect("a day")), "Yesterday");
        let (before, _) = day_and_time(midnight() - 2 * 86_400_000);
        assert_eq!(heading(before), dates::whole_day(before.at(0, 0, 0, 0)));
    }
}

#[cfg(test)]
mod switch_tests {
    use super::switch_to;
    use crate::browser::BrowserTab;

    #[test]
    fn another_open_tab_of_an_address_can_be_switched_to() {
        let tab = |id: &str, url: &str| BrowserTab {
            id: id.to_owned(),
            title: String::new(),
            url: url.to_owned(),
            opener: None,
        };
        let (a, b) = (tab("1", "https://a/"), tab("2", "https://b/"));
        let open = [&a, &b];
        assert_eq!(
            switch_to(&open, "https://b/", Some("1")).as_deref(),
            Some("2")
        );
        assert_eq!(switch_to(&open, "https://a/", Some("1")), None);
        assert_eq!(switch_to(&open, "https://c/", Some("1")), None);
    }
}

#[cfg(test)]
mod completion_tests {
    use crate::workbench::tests::workbench;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn the_added_end_is_selected_and_deleting_it_does_not_bring_it_back(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.make_browser(window, cx);
                this.visited("https://docs.test/a", "Docs", cx);
                let address = this
                    .browser
                    .fields
                    .as_ref()
                    .expect("fields")
                    .address
                    .clone();
                let mut typed = |text: &str, window: &mut gpui_kit::Window, cx: &mut _| {
                    address.update(cx, |input, cx| {
                        input.set_value(text.to_owned(), window, cx);
                        input.set_selected_range(text.len()..text.len(), cx);
                    });
                    this.type_address(window, cx);
                    let input = address.read(cx);
                    (input.value().to_string(), input.selected_range())
                };
                assert_eq!(typed("d", window, cx), ("docs.test".to_owned(), 1..9));
                // The selected end is replaced by the next letter.
                assert_eq!(typed("do", window, cx), ("docs.test".to_owned(), 2..9));
                // Backspace takes it away, and it stays away.
                assert_eq!(typed("do", window, cx), ("do".to_owned(), 2..2));
                assert_eq!(typed("d", window, cx), ("d".to_owned(), 1..1));
            });
        });
    }
}
