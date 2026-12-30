// The board and the roadmap of a project view, what they show and what they say, follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/github-project/board/ProjectBoard.tsx
//   src/renderer/src/components/github-project/board/ProjectBoardCard.tsx
//   src/renderer/src/components/github-project/roadmap/ProjectRoadmap.tsx
//   src/renderer/src/components/github-project/roadmap/ProjectRoadmapBar.tsx
//   src/renderer/src/components/github-project/roadmap/roadmap-tick-format.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A project view drawn as a board, whose cards are dragged between the columns, or as a roadmap along time.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use super::{Editing, Opened};
use crate::github::item::Target;
use crate::github::project_layout::{self as layout, Source, Span, Zoom};
use crate::github::projects::{Field, Row, View, grouped};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;
use crate::workbench::page::nothing;

const COLUMN: f32 = 272.;
/// The names beside the time line, and the height of one item of it.
const LABEL: f32 = 280.;
const LANE: f32 = 36.;
const SHORTEST: f32 = 24.;

/// A card that is dragged from one column to another.
struct Card {
    item: String,
    title: SharedString,
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_xs()
            .child(self.title.clone())
    }
}

/// The colors that GitHub names for the choices of a field.
fn color(name: &str) -> u32 {
    match name {
        "BLUE" => 0x0031_6dca,
        "GREEN" => 0x0034_7d39,
        "YELLOW" => 0x0096_6600,
        "ORANGE" => 0x00bd_561d,
        "RED" => 0x00c9_3c37,
        "PINK" => 0x00ae_4c82,
        "PURPLE" => 0x0080_56c2,
        _ => 0x0063_6c76,
    }
}

fn title(row: &Row) -> String {
    if row.kind == "REDACTED" {
        tr("Restricted item").to_owned()
    } else {
        row.title.clone()
    }
}

fn said(span: Span) -> String {
    let day = |at: Date| crate::dates::day_year(at.to_datetime(jiff::civil::Time::midnight()));
    if span.point {
        return day(span.start);
    }
    let last = span.end.yesterday().unwrap_or(span.end);
    format!("{} – {}", day(span.start), day(last))
}

/// One row of a roadmap, of its names or of its time line.
fn lane(border: Hsla) -> Div {
    div()
        .h(px(LANE))
        .flex_none()
        .border_b_1()
        .border_color(border)
}

/// The name of one column of the time line, and the year where it is new.
fn tick(at: Date, zoom: Zoom, index: usize) -> (String, Option<String>) {
    let year = at.year().to_string();
    match zoom {
        Zoom::Year => (year, None),
        Zoom::Quarter => (format!("Q{}", (at.month() - 1) / 3 + 1), Some(year)),
        Zoom::Month => {
            let month = crate::dates::month_short(at.to_datetime(jiff::civil::Time::midnight()));
            (month, (index == 0 || at.month() == 1).then_some(year))
        }
    }
}

/// What a line says over the list that stands in for a layout that cannot be drawn.
fn instead(text: &'static str, cx: &App) -> Div {
    div()
        .flex_none()
        .px_3()
        .py_1()
        .text_xs()
        .bg(cx.theme().muted)
        .text_color(cx.theme().muted_foreground)
        .child(tr(text))
}

impl Workbench {
    fn open_row(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = Target::of(url) {
            let directory = self.projects_gh().directory;
            self.open_item(target, directory, window, cx);
        }
    }

    /// The board of the view; the table where no field can make its columns.
    pub(super) fn project_board(&self, open: &Opened, view: &View, cx: &Context<Self>) -> Div {
        let whole = div().flex_1().min_h_0().flex().flex_col();
        let Some(field) = layout::column_field(view) else {
            let why = "This board view has no single-select or iteration field to group by, so orcxide is listing items instead.";
            return whole
                .child(instead(why, cx))
                .child(self.project_table(open, cx));
        };
        let columns = layout::columns(view, field, &open.rows)
            .into_iter()
            .enumerate()
            .map(|(at, column)| Self::board_column(at, field, &column, cx));
        whole.child(
            div()
                .id("project-board")
                .flex_1()
                .min_h_0()
                .flex()
                .gap_3()
                .overflow_x_scroll()
                .children(columns),
        )
    }

    fn board_column(
        at: usize,
        field: &Field,
        column: &layout::Column,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let dot = column.color.as_deref().map(|name| {
            div()
                .size(px(8.))
                .flex_none()
                .rounded_full()
                .bg(rgb(color(name)))
        });
        let cards: Vec<_> = column
            .rows
            .iter()
            .enumerate()
            .map(|(number, row)| Self::view_card((at, number), row, cx))
            .collect();
        let drop = column.drop.clone();
        let field = field.clone();
        div()
            .id(("board-column", at))
            .debug_selector(move || format!("board-column-{at}"))
            .w(px(COLUMN))
            .h_full()
            .flex()
            .flex_col()
            .flex_none()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .when_some(drop, |column, value| {
                column
                    .drag_over::<Card>(|style, _, _, cx| style.bg(cx.theme().muted))
                    .on_drop(cx.listener(move |this, card: &Card, window, cx| {
                        this.move_card(&card.item, &field, value.clone(), window, cx);
                    }))
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .children(dot)
                    .child(div().truncate().child(column.label.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(column.rows.len().to_string()),
                    ),
            )
            .child(
                div()
                    .id(("board-cards", at))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .pb_2()
                    .children(cards),
            )
    }

    fn view_card(
        (column, number): (usize, usize),
        row: &Row,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let restricted = row.kind == "REDACTED";
        let name = SharedString::from(title(row));
        let told = row.number.map_or_else(String::new, |n| format!("#{n} "));
        let repository = row.field_text("REPOSITORY").unwrap_or_default();
        let assignees = row.field_text("ASSIGNEES").map(str::to_owned);
        let url = row.url.clone();
        let item = row.id.clone();
        let dragged = name.clone();
        div()
            .id(SharedString::from(format!("card-{column}-{number}")))
            .debug_selector(move || format!("board-card-{column}-{number}"))
            .flex_none()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_xs()
            .when(restricted, |card| card.opacity(0.6))
            .when(!restricted, |card| {
                card.on_drag(
                    Card {
                        item,
                        title: dragged.clone(),
                    },
                    move |card, _, _, cx| {
                        let (item, title) = (card.item.clone(), card.title.clone());
                        cx.new(|_| Card { item, title })
                    },
                )
            })
            .when(!url.is_empty(), |card| {
                card.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_row(&url, window, cx);
                    }))
            })
            .child(
                div()
                    .line_clamp(2)
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .text_color(theme.muted_foreground)
                    .child(format!("{told}{repository}"))
                    .child(div().flex_1())
                    .children(assignees),
            )
    }

    /// Give the card the value of the column it was dropped on.
    fn move_card(
        &mut self,
        item: &str,
        field: &Field,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.projects.open else {
            return;
        };
        let Some(row) = open.rows.iter().find(|row| row.id == item) else {
            return;
        };
        let now = row.cell(field).and_then(|cell| cell.choice.clone());
        let now = now.unwrap_or_default();
        if now == value {
            return;
        }
        let name = |of: &str| {
            let choice = field.choices.iter().find(|(id, _)| id == of);
            choice.map_or_default(|(_, name)| name.clone())
        };
        let (title, old, new) = (row.title.clone(), name(&now), name(&value));
        let editing = (item.to_owned(), field.clone());
        let give = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let Some(open) = &mut this.projects.open else {
                return;
            };
            open.editing = Some(Editing {
                item: editing.0.clone(),
                field: editing.1.clone(),
                input: None,
            });
            this.give(value.clone(), window, cx);
        };
        // A value that the item has is not replaced by a drag that may have slipped.
        if now.is_empty() {
            return give(self, window, cx);
        }
        let mut lines = vec![
            Line::Text(title),
            Line::Warning(trf("{} is replaced.", &[&format!("{}: {old}", field.name)])),
        ];
        if !new.is_empty() {
            lines.push(Line::Item(new));
        }
        let change = Choice::new("send", "Change", true, give);
        let ticket = self.next_id();
        let title = tr("Change this on GitHub?").to_owned();
        let mut confirmation = Confirmation::new(title, lines, vec![change], ticket, cx);
        if let Some(focus) = window.focused(cx) {
            confirmation = confirmation.back_to(focus);
        }
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The roadmap of the view; the table where no field can place its items.
    pub(super) fn project_roadmap(&self, open: &Opened, view: &View, cx: &Context<Self>) -> Div {
        let whole = div().flex_1().min_h_0().flex().flex_col();
        let Some(source) = layout::source(view) else {
            let why = "This roadmap view has no date or iteration field to place items on, so orcxide is listing them instead.";
            return whole
                .child(instead(why, cx))
                .child(self.project_table(open, cx));
        };
        if open.rows.is_empty() {
            return whole.child(nothing(tr("This view has no items yet."), cx));
        }
        let zoom = Zoom::named(&self.projects.layout.zoom);
        let spans: Vec<Span> = open
            .rows
            .iter()
            .filter_map(|row| layout::span(row, &source))
            .collect();
        let today = TimeZone::system().to_datetime(Timestamp::now()).date();
        let ticks = layout::ticks(&spans, zoom, today);
        whole
            .child(Self::roadmap_controls(
                &source,
                open.rows.len() - spans.len(),
                zoom,
                &ticks,
                cx,
            ))
            .child(self.roadmap_lanes(open, view, &source, zoom, &ticks, cx))
    }

    fn roadmap_controls(
        source: &Source,
        undated: usize,
        zoom: Zoom,
        ticks: &[Date],
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let at = layout::offset(
            TimeZone::system().to_datetime(Timestamp::now()).date(),
            ticks,
            zoom.width(),
        );
        let today = button("roadmap-today", tr("Today"), false, cx)
            .debug_selector(|| "roadmap-today".to_owned())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.scroll_to_today(at);
                cx.notify();
            }));
        let zooms = Zoom::ALL.map(|option| {
            let name = option.name();
            button(
                ("roadmap-zoom", option as usize),
                tr(name),
                option == zoom,
                cx,
            )
            .debug_selector(move || format!("roadmap-zoom-{name}"))
            .on_click(cx.listener(move |this, _, _, cx| {
                option.name().clone_into(&mut this.projects.layout.zoom);
                this.save_projects();
                cx.notify();
            }))
        });
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(muted)
            .child(trf("Placed by {}", &[&source.names()]))
            .children((undated > 0).then(|| trf("{} without dates", &[&undated.to_string()])))
            .child(div().flex_1())
            .child(today)
            .children(zooms)
    }

    /// Show today a third of the way into the time line.
    fn scroll_to_today(&self, at: f32) {
        let scroll = &self.projects.timeline;
        let width = f32::from(scroll.bounds().size.width);
        let x = (at - width / 3.).max(0.);
        scroll.set_offset(point(px(-x), scroll.offset().y));
    }

    /// The names of the columns of time.
    fn roadmap_header(zoom: Zoom, ticks: &[Date], cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let (width, columns) = (zoom.width(), ticks.len().saturating_sub(1));
        let header = ticks.iter().take(columns).enumerate().map(|(index, &at)| {
            let (name, year) = tick(at, zoom, index);
            div()
                .w(px(width))
                .flex_none()
                .flex()
                .gap_1()
                .px_2()
                .border_l_1()
                .border_color(border)
                .text_xs()
                .child(name)
                .children(year.map(|year| div().text_color(muted).child(year)))
        });
        lane(border)
            .flex()
            .items_center()
            .children(header)
            .into_any_element()
    }

    /// The heading of a group, which folds its items.
    fn roadmap_group(
        at: usize,
        heading: &str,
        items: usize,
        open: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let mark = if open { "▾" } else { "▸" };
        let toggled = heading.to_owned();
        lane(theme.border)
            .id(("roadmap-group", at))
            .debug_selector(move || format!("roadmap-group-{at}"))
            .px_2()
            .flex()
            .items_center()
            .bg(theme.muted)
            .font_weight(FontWeight::BOLD)
            .cursor_pointer()
            .child(
                div()
                    .truncate()
                    .child(format!("{mark} {heading} · {items}")),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.projects.collapsed.remove(&toggled) {
                    this.projects.collapsed.insert(toggled.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn roadmap_lanes(
        &self,
        open: &Opened,
        view: &View,
        source: &Source,
        zoom: Zoom,
        ticks: &[Date],
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let width = zoom.width();
        let columns = ticks.len().saturating_sub(1);
        let timeline = width * f32::from(u16::try_from(columns).unwrap_or(u16::MAX));
        let today = layout::offset(
            TimeZone::system().to_datetime(Timestamp::now()).date(),
            ticks,
            width,
        );
        // Centred when the time line appears or is zoomed; reading again keeps where it was scrolled to.
        let shown = (open.address(), zoom);
        if self.projects.centred.borrow().as_ref() != Some(&shown) {
            self.projects
                .timeline
                .set_offset(point(px(-(today - LABEL).max(0.)), px(0.)));
            *self.projects.centred.borrow_mut() = Some(shown);
        }
        let color_field = view
            .group
            .as_ref()
            .filter(|field| field.data_type == "SINGLE_SELECT")
            .or_else(|| view.fields.iter().find(|f| f.data_type == "SINGLE_SELECT"));
        let line = || lane(border);
        let mut names = vec![
            line()
                .px_3()
                .text_color(muted)
                .child(tr("Item"))
                .into_any_element(),
        ];
        let mut lanes = vec![Self::roadmap_header(zoom, ticks, cx)];
        let mut number = 0;
        for (at, (heading, rows)) in grouped(view, &open.rows).into_iter().enumerate() {
            let mut open_group = true;
            if let Some(heading) = heading {
                open_group = !self.projects.collapsed.contains(&heading);
                names.push(Self::roadmap_group(
                    at,
                    &heading,
                    rows.len(),
                    open_group,
                    cx,
                ));
                lanes.push(line().w(px(timeline)).bg(theme.muted).into_any_element());
            }
            for row in rows.into_iter().filter(|_| open_group) {
                number += 1;
                let span = layout::span(row, source);
                names.push(Self::roadmap_name(number, row, span.is_none(), cx).into_any_element());
                let bar = span.map(|span| {
                    let chosen = color_field.and_then(|field| {
                        let choice = row.cell(field)?.choice.as_ref()?;
                        field.colors.get(choice)
                    });
                    let chosen = color(chosen.map_or("", String::as_str));
                    let left = layout::offset(span.start, ticks, width);
                    let right = layout::offset(span.end, ticks, width);
                    Self::roadmap_bar(number, row, span, (left, right - left), chosen, cx)
                });
                let marked = div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(today))
                    .w(px(1.))
                    .bg(muted);
                let drawn = line().w(px(timeline)).relative().child(marked);
                lanes.push(drawn.children(bar).into_any_element());
            }
        }
        div()
            .id("project-roadmap")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .child(
                        div()
                            .w(px(LABEL))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .children(names),
                    )
                    .child(
                        div()
                            .id("project-timeline")
                            .flex_1()
                            .min_w_0()
                            .overflow_x_scroll()
                            .track_scroll(&self.projects.timeline)
                            .child(div().w(px(timeline)).flex().flex_col().children(lanes)),
                    ),
            )
    }

    fn roadmap_name(
        number: usize,
        row: &Row,
        undated: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let name = row
            .number
            .map_or_else(|| title(row), |n| format!("{} #{n}", title(row)));
        let url = row.url.clone();
        div()
            .id(("roadmap-item", number))
            .debug_selector(move || format!("roadmap-item-{number}"))
            .h(px(LANE))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1().min_w_0().truncate().child(name))
            .children(undated.then(|| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(tr("No dates"))
            }))
            .when(!url.is_empty(), |item| {
                item.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_row(&url, window, cx);
                    }))
            })
    }

    fn roadmap_bar(
        number: usize,
        row: &Row,
        span: Span,
        (left, width): (f32, f32),
        chosen: u32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = title(row);
        let told = SharedString::from(format!("{name}\n{}", said(span)));
        let url = row.url.clone();
        let mark = row.number.map(|n| format!("#{n}"));
        div()
            .id(("roadmap-bar", number))
            .debug_selector(move || format!("roadmap-bar-{number}"))
            .absolute()
            .top(px(6.))
            .h(px(LANE - 12.))
            .map(|bar| {
                if span.point {
                    bar.left(px((left - 6.).max(0.))).max_w(px(240.))
                } else {
                    bar.left(px(left)).w(px(width.max(SHORTEST)))
                }
            })
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .rounded_md()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_xs()
            .bg(rgb(chosen))
            .text_color(rgb(0x00ff_ffff))
            .children(span.point.then_some("◆"))
            .children(mark)
            .child(div().truncate().child(name))
            .tooltip(move |window, cx| Tooltip::new(told.clone()).build(window, cx))
            .when(!url.is_empty(), |bar| {
                bar.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_row(&url, window, cx);
                    }))
            })
    }
}
