// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/editor/git-graph/git-graph-filter.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Which branches and tags the graph shows.

use std::collections::BTreeSet;
use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{GraphFilter, GraphRef, graph_refs};

use crate::i18n::tr;
use crate::workbench::Workbench;

/// What is being chosen; it takes effect when the list is closed.
pub(super) struct Picker {
    query: Entity<InputState>,
    refs: Result<Vec<GraphRef>, SharedString>,
    chosen: BTreeSet<String>,
    searching: Option<Task<()>>,
    _typing: Subscription,
}

impl Workbench {
    /// The button that says what is shown, and opens the list.
    pub(super) fn graph_filter_button(&self, cx: &Context<Self>) -> Button {
        let label = match &self.diff.graph.filter {
            GraphFilter::All => tr("All branches"),
            GraphFilter::Head => tr("Current branch"),
            GraphFilter::Chosen(_) => tr("Chosen branches"),
        };
        Button::new("graph-filter")
            .debug_selector(|| "graph-filter".to_owned())
            .outline()
            .xsmall()
            .selected(self.diff.graph.picker.is_some())
            .label(label)
            .on_click(cx.listener(|this, _, window, cx| {
                if this.diff.graph.picker.is_some() {
                    this.apply_chosen(cx);
                } else {
                    this.open_filter(window, cx);
                }
            }))
    }

    fn open_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search branches and tags")));
        let typing = cx.subscribe(&query, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_refs(cx);
            }
        });
        query.update(cx, |input, cx| input.focus(window, cx));
        let chosen = match &self.diff.graph.filter {
            GraphFilter::Chosen(names) => names.iter().cloned().collect(),
            _ => BTreeSet::new(),
        };
        self.diff.graph.picker = Some(Picker {
            query,
            refs: Ok(Vec::new()),
            chosen,
            searching: None,
            _typing: typing,
        });
        self.search_refs(cx);
    }

    fn search_refs(&mut self, cx: &mut Context<Self>) {
        let directory = self.diff.graph.directory.clone();
        let Some(picker) = &mut self.diff.graph.picker else {
            return;
        };
        let query = picker.query.read(cx).value().to_string();
        let found = cx.background_spawn(async move { graph_refs(&directory, &query) });
        picker.searching = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(picker) = &mut this.diff.graph.picker {
                    picker.refs = found.map_err(|error| error.to_string().into());
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// What was chosen for the workspace at `directory`.
    pub(in crate::workbench) fn graph_filter_of(&self, directory: &Path) -> GraphFilter {
        match self.kept.view.graph_filters.get(directory) {
            None => GraphFilter::All,
            Some(names) if names.iter().eq(["HEAD"]) => GraphFilter::Head,
            Some(names) => GraphFilter::Chosen(names.clone()),
        }
    }

    pub(in crate::workbench) fn show_history_of(
        &mut self,
        filter: GraphFilter,
        cx: &mut Context<Self>,
    ) {
        self.diff.graph.picker = None;
        if self.diff.graph.filter != filter {
            self.keep_graph_filter(filter, cx);
            self.read_graph(cx);
        }
        cx.notify();
    }

    /// Take `filter` as what the workspace of the graph shows, over a restart too.
    pub(super) fn keep_graph_filter(&mut self, filter: GraphFilter, cx: &mut Context<Self>) {
        let directory = self.diff.graph.directory.clone();
        let names = match &filter {
            GraphFilter::All => None,
            GraphFilter::Head => Some(vec!["HEAD".to_owned()]),
            GraphFilter::Chosen(names) => Some(names.clone()),
        };
        self.arrange_window(
            |view| match names {
                Some(names) => {
                    view.graph_filters.insert(directory, names);
                }
                None => {
                    view.graph_filters.remove(&directory);
                }
            },
            cx,
        );
        self.diff.graph.filter = filter;
    }

    fn apply_chosen(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = &self.diff.graph.picker else {
            return;
        };
        let chosen: Vec<String> = picker.chosen.iter().cloned().collect();
        let filter = match (&self.diff.graph.filter, chosen.is_empty()) {
            // Nothing was ticked, and nothing was before: what is shown stays.
            (GraphFilter::All | GraphFilter::Head, true) => self.diff.graph.filter.clone(),
            (_, true) => GraphFilter::All,
            (_, false) => GraphFilter::Chosen(chosen),
        };
        self.show_history_of(filter, cx);
    }

    pub(super) fn filter_panel(&self, cx: &Context<Self>) -> Option<Div> {
        let picker = self.diff.graph.picker.as_ref()?;
        let fixed = |name: &'static str, label: &'static str, filter: GraphFilter| {
            Button::new(name)
                .debug_selector(move || name.to_owned())
                .ghost()
                .xsmall()
                .label(tr(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_history_of(filter.clone(), cx);
                }))
        };
        let rows = match &picker.refs {
            Err(problem) => vec![div().child(problem.clone()).into_any_element()],
            Ok(refs) => refs
                .iter()
                .enumerate()
                .map(|(number, one)| {
                    let id = one.id.clone();
                    Checkbox::new(("graph-ref", number))
                        .debug_selector(move || format!("graph-ref-{number}"))
                        .label(one.name.clone())
                        .checked(picker.chosen.contains(&one.id))
                        .on_click(cx.listener(move |this, &on: &bool, _, cx| {
                            if let Some(picker) = &mut this.diff.graph.picker {
                                if on {
                                    picker.chosen.insert(id.clone());
                                } else {
                                    picker.chosen.remove(&id);
                                }
                                cx.notify();
                            }
                        }))
                        .into_any_element()
                })
                .collect(),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .p_2()
                .w(px(360.0))
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(fixed("graph-all", "All branches", GraphFilter::All))
                        .child(fixed("graph-current", "Current branch", GraphFilter::Head)),
                )
                .child(Input::new(&picker.query).small())
                .child(
                    div()
                        .id("graph-refs")
                        .flex()
                        .flex_col()
                        .gap_1()
                        .max_h_64()
                        .overflow_y_scroll()
                        .children(rows),
                ),
        )
    }
}
