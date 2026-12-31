// The keys of the page of Automations are ported from Orca (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/renderer/src/components/automations/listing/automation-list-keyboard-navigation.ts
//   src/renderer/src/components/automations/listing/AutomationListSearchField.tsx
//   src/renderer/src/components/automations/runs/AutomationRunHistory.tsx
//   src/renderer/src/components/automations/use-automations-page-escape.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The arrows, Enter and Escape on the page of Automations.

use gpui_kit::component::input::{Enter, Escape, MoveDown, MoveUp};
use gpui_kit::*;

use super::super::Workbench;

/// Where an arrow goes among `count` rows from `at`: it stops at the ends, and starts at the end it points away from.
fn stepped(count: usize, at: Option<usize>, down: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match at {
        None if down => 0,
        None => last,
        Some(at) if down => (at + 1).min(last),
        Some(at) => at.saturating_sub(1),
    })
}

impl Workbench {
    /// Move the selection of the list, or of the runs, whichever is shown.
    fn automation_step(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(shown) = &self.automations.shown {
            let runs = self.visible_runs(shown, cx);
            let keys: Vec<_> = runs
                .iter()
                .map(|(n, r)| (n.clone(), r.id.clone()))
                .collect();
            let cursor = self.automations.run_cursor.as_ref();
            let at = cursor.and_then(|c| keys.iter().position(|key| key == c));
            if let Some(to) = stepped(keys.len(), at, down) {
                self.automations.run_cursor = keys.into_iter().nth(to);
            }
        } else {
            let names: Vec<_> = self
                .listed_automations(cx)
                .iter()
                .map(|(a, _)| a.name.clone())
                .collect();
            let cursor = self.automations.cursor.as_ref();
            let at = cursor.and_then(|c| names.iter().position(|name| name == c));
            if let Some(to) = stepped(names.len(), at, down) {
                self.automations.cursor = names.into_iter().nth(to);
            }
        }
        self.automations.follow.set(true);
        cx.notify();
    }

    /// Open the selected row; in the list, the first one when none is.
    fn automation_enter(&mut self, cx: &mut Context<Self>) {
        if let Some(shown) = &self.automations.shown {
            let cursor = self.automations.run_cursor.as_ref();
            let runs = self.visible_runs(shown, cx);
            let found = runs
                .into_iter()
                .find(|(name, run)| cursor.is_some_and(|(n, id)| n == name && *id == run.id));
            if let Some((name, run)) = found.cloned() {
                let of = shown.of.clone();
                self.show_runs(of, Some((&name, &run)), cx);
            }
        } else {
            let listed = self.listed_automations(cx);
            let cursor = self.automations.cursor.as_ref();
            let at = listed.iter().position(|(a, _)| Some(&a.name) == cursor);
            let name = listed.get(at.unwrap_or(0)).map(|(a, _)| a.name.clone());
            if let Some(name) = name {
                self.show_runs(Some(name), None, cx);
            }
        }
    }

    /// Whether the text of a field of the page has the focus.
    fn automation_field(
        &self,
        window: &Window,
        cx: &App,
    ) -> Option<Entity<gpui_kit::component::input::InputState>> {
        let fields = [&self.automations.search, &self.automations.run_search];
        fields
            .into_iter()
            .flatten()
            .map(|(input, _)| input)
            .find(|input| input.focus_handle(cx).is_focused(window))
            .cloned()
    }

    /// Escape clears a search, then leaves its field, then goes back a level, and then leaves the page.
    fn automation_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.automation_field(window, cx) {
            if input.read(cx).value().is_empty() {
                window.focus(&self.overlay_focus, cx);
            } else {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
        } else if let Some(shown) = &mut self.automations.shown {
            if shown.is_opened() {
                let of = shown.of.clone();
                self.show_runs(of, None, cx);
            } else if shown.listed && shown.of.is_some() {
                shown.listed = false;
            } else {
                self.automations.shown = None;
                self.read_automations();
            }
        } else {
            self.toggle_automations(window, cx);
        }
        cx.notify();
    }

    fn automation_list_search_focused(&self, window: &Window, cx: &App) -> bool {
        self.automations.shown.is_none()
            && self
                .automations
                .search
                .as_ref()
                .is_some_and(|(input, _)| input.focus_handle(cx).is_focused(window))
    }

    /// Scrolls the page to the row it is in, once after an arrow moved there.
    pub(super) fn follow_cursor(&self) -> impl IntoElement + use<> {
        let (scroll, follow) = (
            self.automations.scroll.clone(),
            self.automations.follow.clone(),
        );
        canvas(
            move |row, window, _| {
                if !follow.take() {
                    return;
                }
                let view = scroll.bounds();
                let mut offset = scroll.offset();
                if row.top() < view.top() {
                    offset.y += view.top() - row.top();
                } else if row.bottom() > view.bottom() {
                    offset.y -= row.bottom() - view.bottom();
                } else {
                    return;
                }
                scroll.set_offset(offset);
                window.refresh();
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The keys, on the page `page`.
    pub(super) fn automation_keys(page: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        // The keys of the search of the list are its own; those of other fields stay with them.
        page.capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
            if this.automation_list_search_focused(window, cx) {
                this.automation_step(false, cx);
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
            if this.automation_list_search_focused(window, cx) {
                this.automation_step(true, cx);
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this, _: &Enter, window, cx| {
            if this.automation_list_search_focused(window, cx) {
                this.automation_enter(cx);
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
            if this.automation_field(window, cx).is_some() {
                this.automation_escape(window, cx);
                cx.stop_propagation();
            }
        }))
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            let keystroke = &event.keystroke;
            if keystroke.modifiers.modified() || !this.overlay_focus.is_focused(window) {
                return;
            }
            match keystroke.key.as_str() {
                // Only the runs step while no field has the focus, as in Orca.
                "up" if this.automations.shown.is_some() => this.automation_step(false, cx),
                "down" if this.automations.shown.is_some() => this.automation_step(true, cx),
                "enter" if this.automations.shown.is_some() => this.automation_enter(cx),
                "escape" => this.automation_escape(window, cx),
                _ => return,
            }
            cx.stop_propagation();
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::stepped;

    #[test]
    fn an_arrow_stops_at_the_ends() {
        assert_eq!(stepped(0, None, true), None);
        assert_eq!(stepped(3, None, true), Some(0));
        assert_eq!(stepped(3, None, false), Some(2));
        assert_eq!(stepped(3, Some(2), true), Some(2));
        assert_eq!(stepped(3, Some(0), false), Some(0));
        assert_eq!(stepped(3, Some(1), true), Some(2));
    }
}
