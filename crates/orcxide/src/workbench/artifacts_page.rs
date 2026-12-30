// The page of the shared artifacts, its columns, filters and wording follow Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/artifacts/ArtifactsPage.tsx
//   src/renderer/src/components/artifacts/ArtifactsPageStates.tsx
//   src/renderer/src/components/artifacts/ArtifactCollection.tsx
//   src/renderer/src/components/artifacts/ArtifactDetailDrawer.tsx
//   src/renderer/src/components/artifacts/artifact-display-labels.ts
//   src/renderer/src/components/artifacts/artifact-list-view.ts
//   src/renderer/src/components/artifacts/artifact-list-search.ts
//   src/renderer/src/components/artifacts/use-artifact-deletion.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What was published on the service that `artifacts.url` names: a list to search, narrow, sort and delete from.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::Value;

use super::confirm::{Choice, Confirmation, Line};
use super::page::nothing;
use super::{Overlay, Workbench};
use crate::i18n::{tr, trf};

const DAY: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Artifact {
    slug: String,
    name: String,
    file_name: String,
    content_type: String,
    bytes: u64,
    updated: Option<i64>,
    expires: Option<i64>,
    url: String,
}

impl Artifact {
    /// One item of a page of the list; nothing of what could steer a terminal or the layout is kept.
    fn read(item: &Value) -> Option<Self> {
        let artifact = &item["artifact"];
        let text = |value: &Value| {
            let text = value.as_str().unwrap_or_default();
            text.chars().filter(|c| !c.is_control()).collect::<String>()
        };
        let time = |key: &str| {
            let said = artifact[key].as_str()?.parse::<Timestamp>();
            said.ok().map(Timestamp::as_second)
        };
        let slug = text(&artifact["slug"]);
        let file_name = text(&artifact["originalFileName"]);
        let name = [text(&artifact["title"]), file_name.clone(), slug.clone()]
            .into_iter()
            .find(|name| !name.is_empty())?;
        Some(Self {
            name,
            file_name,
            content_type: text(&artifact["sourceContentType"]),
            bytes: artifact["byteSize"].as_u64().unwrap_or_default(),
            updated: time("updatedAt"),
            expires: time("expiresAt"),
            url: text(&item["shareUrl"]),
            slug: Some(slug).filter(|slug| !slug.is_empty())?,
        })
    }

    fn type_label(&self) -> &str {
        match self.content_type.as_str() {
            "text/markdown" => "Markdown",
            "text/html" => "HTML",
            other => other,
        }
    }

    /// Only a page on the web is opened.
    fn opens(&self) -> bool {
        self.url.starts_with("https://") || self.url.starts_with("http://")
    }

    fn found(&self, sought: &str) -> bool {
        let sought = sought.trim().to_lowercase();
        let fields = [&self.name, &self.file_name, &self.slug];
        sought.is_empty()
            || fields
                .into_iter()
                .map(String::as_str)
                .chain([self.type_label()])
                .any(|field| field.to_lowercase().contains(&sought))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Updated {
    #[default]
    Any,
    Today,
    Week,
    Month,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Expires {
    #[default]
    Any,
    Week,
    Expired,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Filter {
    /// Source content types; none is every type.
    types: BTreeSet<String>,
    updated: Updated,
    expires: Expires,
}

impl Filter {
    /// Whether `item` stays at `now`, whose day began at `today`.
    fn keeps(&self, item: &Artifact, now: i64, today: i64) -> bool {
        let since = match self.updated {
            Updated::Any => None,
            Updated::Today => Some(today),
            Updated::Week => Some(now - 7 * DAY),
            Updated::Month => Some(now - 30 * DAY),
        };
        let expiry = match self.expires {
            Expires::Any => true,
            Expires::Week => item
                .expires
                .is_some_and(|at| at > now && at <= now + 7 * DAY),
            Expires::Expired => item.expires.is_some_and(|at| at <= now),
        };
        (self.types.is_empty() || self.types.contains(&item.content_type))
            && since.is_none_or(|since| item.updated.is_some_and(|at| at >= since))
            && expiry
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Name,
    Type,
    Size,
    Updated,
    Expires,
}

const COLUMNS: [(Column, &str, f32); 5] = [
    (Column::Name, "Name", 0.),
    (Column::Type, "Type", 96.),
    (Column::Size, "Size", 80.),
    (Column::Updated, "Updated", 96.),
    (Column::Expires, "Expires", 96.),
];

fn compare(column: Column, one: &Artifact, other: &Artifact) -> Ordering {
    match column {
        Column::Name => one.name.to_lowercase().cmp(&other.name.to_lowercase()),
        Column::Type => one.type_label().cmp(other.type_label()),
        Column::Size => one.bytes.cmp(&other.bytes),
        Column::Updated => one.updated.cmp(&other.updated),
        Column::Expires => one.expires.cmp(&other.expires),
    }
}

/// `seconds` from now as a length of time, in the largest whole unit.
fn length(seconds: i64) -> String {
    let (count, unit) = match seconds.unsigned_abs() {
        s if s < 60 * 60 => (s / 60, "m"),
        s if s < 24 * 60 * 60 => (s / 3600, "h"),
        s => (s / 86400, "d"),
    };
    format!("{count}{unit}")
}

fn updated_said(at: Option<i64>, now: i64) -> String {
    at.map_or_else(
        || tr("recently").to_owned(),
        |at| trf("{} ago", &[&length(now - at)]),
    )
}

fn expires_said(at: Option<i64>, now: i64) -> String {
    match at {
        None => tr("Expiry unknown").to_owned(),
        Some(at) if at <= now => tr("Expired").to_owned(),
        Some(at) => trf("in {}", &[&length(at - now)]),
    }
}

#[derive(Default)]
pub(super) struct Listed {
    items: Vec<Artifact>,
    cursor: Option<String>,
    loading: bool,
    /// The first page came.
    loaded: bool,
    error: Option<String>,
    search: Option<(Entity<InputState>, Subscription)>,
    filter: Filter,
    /// The column and whether it rises; the newest first when none was chosen.
    sort: Option<(Column, bool)>,
    checked: BTreeSet<String>,
    open: Option<String>,
    deleting: BTreeSet<String>,
    /// Which asking is the current one.
    ticket: u64,
}

impl Listed {
    fn shown(&self, sought: &str, now: i64, today: i64) -> Vec<&Artifact> {
        let mut shown: Vec<&Artifact> = self
            .items
            .iter()
            .filter(|item| item.found(sought) && self.filter.keeps(item, now, today))
            .collect();
        let (column, rises) = self.sort.unwrap_or((Column::Updated, false));
        shown.sort_by(|one, other| {
            let order = compare(column, one, other);
            if rises { order } else { order.reverse() }
        });
        shown
    }
}

/// Now, and when today began here.
fn moment() -> (i64, i64) {
    let now = Timestamp::now();
    let here = TimeZone::system().to_datetime(now);
    let passed =
        i64::from(here.hour()) * 3600 + i64::from(here.minute()) * 60 + i64::from(here.second());
    (now.as_second(), now.as_second() - passed)
}

impl Workbench {
    /// The field that "Search this page" goes to.
    pub(super) fn artifacts_search(&self) -> Option<Entity<InputState>> {
        let search = self.artifacts.listed.search.as_ref();
        search.map(|(input, _)| input.clone())
    }

    pub(super) fn toggle_artifacts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Artifacts);
        self.cleanup = None;
        if self.overlay == Some(Overlay::Artifacts) {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search artifacts")));
            let typed = cx.subscribe(&input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            let ticket = self.artifacts.listed.ticket;
            self.artifacts.listed = Listed {
                search: Some((input, typed)),
                ticket,
                ..Listed::default()
            };
            self.list_artifacts(None, window, cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Ask for the first page, or for the one after `cursor`.
    pub(super) fn list_artifacts(
        &mut self,
        cursor: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sharing) = self.sharing() else {
            return;
        };
        self.artifacts.listed.ticket += 1;
        let ticket = self.artifacts.listed.ticket;
        self.artifacts.listed.loading = true;
        self.artifacts.listed.error = None;
        let after = cursor.clone();
        let asked = cx.background_spawn(async move { sharing.list(after.as_deref()) });
        cx.spawn_in(window, async move |this, cx| {
            let answered = asked.await;
            let _ = this.update(cx, |this, cx| {
                let listed = &mut this.artifacts.listed;
                if listed.ticket != ticket {
                    return;
                }
                listed.loading = false;
                match answered {
                    Ok(page) => {
                        if cursor.is_none() {
                            listed.items.clear();
                        }
                        let items = page["artifacts"].as_array().into_iter().flatten();
                        for item in items.filter_map(Artifact::read) {
                            if !listed.items.iter().any(|kept| kept.slug == item.slug) {
                                listed.items.push(item);
                            }
                        }
                        listed.cursor = page["nextCursor"]
                            .as_str()
                            .filter(|next| !next.is_empty())
                            .map(str::to_owned);
                        listed.loaded = true;
                        let there: BTreeSet<&String> =
                            listed.items.iter().map(|item| &item.slug).collect();
                        listed.checked.retain(|slug| there.contains(slug));
                    }
                    Err(error) => listed.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Delete the artifacts of `slugs`; more than one always asks.
    fn ask_delete_artifacts(
        &mut self,
        slugs: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if slugs.is_empty() || !self.artifacts.listed.deleting.is_empty() {
            return;
        }
        if slugs.len() == 1 && !self.prefs.confirmations.artifacts {
            return self.delete_artifacts(slugs, window, cx);
        }
        let said = match slugs.as_slice() {
            [slug] => {
                let name = self
                    .artifacts
                    .listed
                    .items
                    .iter()
                    .find(|item| item.slug == *slug);
                let name = name.map_or(slug.as_str(), |item| item.name.as_str());
                trf(
                    "“{}” will no longer be available at its public link.",
                    &[name],
                )
            }
            many => trf(
                "{} artifacts will no longer be available at their public links.",
                &[&many.len().to_string()],
            ),
        };
        let single = slugs.len() == 1;
        let delete = Choice::new("artifact-delete-confirm", "Delete", true, {
            move |this, window, cx| this.delete_artifacts(slugs.clone(), window, cx)
        });
        let ticket = self.next_id();
        let title = tr("Delete").to_owned();
        let mut confirmation =
            Confirmation::new(title, vec![Line::Text(said)], vec![delete], ticket, cx);
        if single {
            confirmation = confirmation.skippable("confirmations.artifacts");
        }
        self.ask_confirmation(confirmation, window, cx);
    }

    fn delete_artifacts(&mut self, slugs: Vec<String>, window: &Window, cx: &mut Context<Self>) {
        let Some(sharing) = self.sharing() else {
            return;
        };
        self.artifacts.listed.deleting = slugs.iter().cloned().collect();
        self.artifacts.listed.error = None;
        let asked = cx.background_spawn(async move {
            slugs
                .into_iter()
                .map(|slug| {
                    let done = sharing.delete(&slug).is_ok();
                    (slug, done)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = asked.await;
            let _ = this.update(cx, |this, cx| {
                let listed = &mut this.artifacts.listed;
                listed.deleting.clear();
                let mut failed = Vec::new();
                for (slug, done) in done {
                    let at = listed.items.iter().position(|item| item.slug == slug);
                    let Some(at) = at else {
                        continue;
                    };
                    if done {
                        listed.items.remove(at);
                        listed.checked.remove(&slug);
                        listed.open.take_if(|open| *open == slug);
                    } else {
                        failed.push(listed.items[at].name.clone());
                    }
                }
                listed.error = match failed.as_slice() {
                    [] => None,
                    [name] => Some(trf("Could not delete “{}”.", &[name])),
                    [name, more @ ..] => Some(trf(
                        "Could not delete “{}”. {} more were not deleted.",
                        &[name, &more.len().to_string()],
                    )),
                };
                this.read_artifact_links();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn artifact_text(
        id: impl Into<SharedString>,
        said: &'static str,
        cx: &Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let name = id.to_string();
        div()
            .id(id)
            .debug_selector(move || name)
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|this| this.bg(cx.theme().accent))
            .child(tr(said))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                act(this, window, cx);
            }))
    }

    /// Copy the link, open it, delete the artifact.
    fn artifact_actions(item: &Artifact, at: usize, cx: &Context<Self>) -> Div {
        let (url, opened, slug) = (item.url.clone(), item.url.clone(), item.slug.clone());
        let opens = item.opens();
        div()
            .flex()
            .flex_none()
            .gap_1()
            .child(Self::artifact_text(
                format!("artifact-row-copy-{at}"),
                "Copy link",
                cx,
                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(url.clone())),
            ))
            .children(opens.then(|| {
                Self::artifact_text(
                    format!("artifact-row-open-{at}"),
                    "Open in browser",
                    cx,
                    move |_, _, cx| cx.open_url(&opened),
                )
            }))
            .child(Self::artifact_text(
                format!("artifact-row-delete-{at}"),
                "Delete artifact",
                cx,
                move |this, window, cx| {
                    this.ask_delete_artifacts(vec![slug.clone()], window, cx);
                },
            ))
    }

    fn artifact_row(&self, item: &Artifact, at: usize, now: i64, cx: &Context<Self>) -> AnyElement {
        let checked = self.artifacts.listed.checked.contains(&item.slug);
        let slug = item.slug.clone();
        let opened = item.slug.clone();
        let box_of = div()
            .id(("artifact-check", at))
            .debug_selector(move || format!("artifact-check-{at}"))
            .w_6()
            .flex_none()
            .child(if checked { "☑" } else { "☐" })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if !this.artifacts.listed.checked.remove(&slug) {
                    this.artifacts.listed.checked.insert(slug.clone());
                }
                cx.notify();
            }));
        let cell = |width: f32, said: String| div().w(px(width)).flex_none().truncate().child(said);
        div()
            .id(("artifact", at))
            .debug_selector(move || format!("artifact-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .when(self.artifacts.listed.deleting.contains(&item.slug), |row| {
                row.opacity(0.5)
            })
            .child(box_of)
            .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
            .child(cell(96., item.type_label().to_owned()))
            .child(cell(80., super::usage::bytes(item.bytes)))
            .child(cell(96., updated_said(item.updated, now)))
            .child(cell(96., expires_said(item.expires, now)))
            .child(Self::artifact_actions(item, at, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.artifacts.listed.open = Some(opened.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    /// The names of the columns, which sort, and the box that marks all that is shown.
    fn artifact_header(&self, shown: &[String], cx: &Context<Self>) -> Div {
        let all = !shown.is_empty()
            && shown
                .iter()
                .all(|slug| self.artifacts.listed.checked.contains(slug));
        let shown = shown.to_vec();
        let columns = COLUMNS.map(|(column, name, width)| {
            let arrow = match self.artifacts.listed.sort {
                Some((sorted, rises)) if sorted == column => {
                    if rises {
                        " ↑"
                    } else {
                        " ↓"
                    }
                }
                _ => "",
            };
            div()
                .id(name)
                .debug_selector(move || format!("artifact-column-{name}"))
                .cursor_pointer()
                .map(|cell| {
                    if width > 0. {
                        cell.w(px(width)).flex_none()
                    } else {
                        cell.flex_1().min_w_0()
                    }
                })
                .child(format!("{}{arrow}", tr(name)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let rises =
                        matches!(this.artifacts.listed.sort, Some((sorted, false)) if sorted == column);
                    this.artifacts.listed.sort = Some((column, rises));
                    cx.notify();
                }))
        });
        div()
            .flex()
            .items_center()
            .gap_2()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .id("artifact-check-all")
                    .debug_selector(|| "artifact-check-all".to_owned())
                    .w_6()
                    .flex_none()
                    .cursor_pointer()
                    .child(if all { "☑" } else { "☐" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        for slug in &shown {
                            if all {
                                this.artifacts.listed.checked.remove(slug);
                            } else {
                                this.artifacts.listed.checked.insert(slug.clone());
                            }
                        }
                        cx.notify();
                    })),
            )
            .children(columns)
    }

    /// The menu that narrows the list by type, by when it changed and by when its link ends.
    fn artifact_filters(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let filter = self.artifacts.listed.filter.clone();
        let types: BTreeSet<(String, String)> = self
            .artifacts
            .listed
            .items
            .iter()
            .map(|item| (item.type_label().to_owned(), item.content_type.clone()))
            .collect();
        let count = usize::from(!filter.types.is_empty())
            + usize::from(filter.updated != Updated::Any)
            + usize::from(filter.expires != Expires::Any);
        let label = if count == 0 {
            tr("Filters").to_owned()
        } else {
            format!("{} ({count})", tr("Filters"))
        };
        div()
            .debug_selector(|| "artifact-filters".to_owned())
            .child(
                Button::new("artifact-filters")
                    .outline()
                    .small()
                    .icon(IconName::ListFilter)
                    .label(label)
                    .dropdown_menu(move |mut menu, _, _| {
                        let item = |label: String, checked: bool, change: Change| {
                            let workbench = workbench.clone();
                            PopupMenuItem::new(label)
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    let _ = workbench.update(cx, |this, cx| {
                                        change(&mut this.artifacts.listed.filter);
                                        cx.notify();
                                    });
                                })
                        };
                        menu = menu.label(tr("Type"));
                        for (label, content_type) in &types {
                            let checked = filter.types.contains(content_type);
                            let content_type = content_type.clone();
                            menu = menu.item(item(
                                label.clone(),
                                checked,
                                Box::new(move |filter| {
                                    if !filter.types.remove(&content_type) {
                                        filter.types.insert(content_type.clone());
                                    }
                                }),
                            ));
                        }
                        menu = menu.separator().label(tr("Updated"));
                        for (when, label) in [
                            (Updated::Any, "Any time"),
                            (Updated::Today, "Today"),
                            (Updated::Week, "Past 7 days"),
                            (Updated::Month, "Past 30 days"),
                        ] {
                            menu = menu.item(item(
                                tr(label).to_owned(),
                                filter.updated == when,
                                Box::new(move |filter| filter.updated = when),
                            ));
                        }
                        menu = menu.separator().label(tr("Expires"));
                        for (when, label) in [
                            (Expires::Any, "Any"),
                            (Expires::Week, "Within 7 days"),
                            (Expires::Expired, "Expired"),
                        ] {
                            menu = menu.item(item(
                                tr(label).to_owned(),
                                filter.expires == when,
                                Box::new(move |filter| filter.expires = when),
                            ));
                        }
                        menu.separator().item(item(
                            tr("Clear filters").to_owned(),
                            false,
                            Box::new(|filter| *filter = Filter::default()),
                        ))
                    }),
            )
    }

    /// The one that was pressed, with all that is known of it.
    fn artifact_details(&self, now: i64, cx: &Context<Self>) -> Option<Div> {
        let open = self.artifacts.listed.open.as_ref()?;
        let item = self
            .artifacts
            .listed
            .items
            .iter()
            .find(|item| item.slug == *open)?;
        let line = |said: String| div().text_color(cx.theme().muted_foreground).child(said);
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(item.name.clone()),
                        )
                        .child(Self::artifact_text(
                            "artifact-details-close",
                            "Close",
                            cx,
                            |this, _, cx| {
                                this.artifacts.listed.open = None;
                                cx.notify();
                            },
                        )),
                )
                .child(line(item.url.clone()))
                .child(line(format!(
                    "{} · {} · {} · {}",
                    item.type_label(),
                    super::usage::bytes(item.bytes),
                    trf("Updated {}", &[&updated_said(item.updated, now)]),
                    trf("Link expires {}", &[&expires_said(item.expires, now)]),
                )))
                .child(Self::artifact_actions(item, usize::MAX, cx)),
        )
    }

    /// What stands in the place of the list, when there is none.
    fn artifacts_empty(&self, cx: &Context<Self>) -> Option<Div> {
        let listed = &self.artifacts.listed;
        let said = |heading: &'static str, more: &'static str| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(tr(heading))
                .child(tr(more))
        };
        let empty = if self.sharing().is_none() {
            said(
                "Artifacts",
                "Artifact sharing is not set up. Set artifacts.url in the settings.",
            )
        } else if listed.loading && listed.items.is_empty() {
            div().child(tr("Loading…"))
        } else if !listed.items.is_empty() || listed.error.is_some() {
            return None;
        } else if listed.cursor.is_some() {
            said(
                "More artifacts are available",
                "Load the next page to continue.",
            )
        } else {
            said(
                "No shared artifacts",
                "Open an HTML or Markdown file and select Share as artifact, or ask your agent to share it.",
            )
        };
        Some(nothing(empty, cx))
    }

    /// The title, the total and the way to ask again.
    fn artifacts_heading(&self, cx: &Context<Self>) -> Div {
        let listed = &self.artifacts.listed;
        let ready = self.sharing().is_some();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .pb_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Artifacts")),
            )
            // A total only when every page is here.
            .children(
                (listed.loaded
                    && !listed.loading
                    && listed.cursor.is_none()
                    && listed.error.is_none())
                .then(|| {
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(listed.items.len().to_string())
                }),
            )
            .child(div().flex_1())
            .children(ready.then(|| {
                Self::artifact_text("artifacts-refresh", "Refresh", cx, |this, window, cx| {
                    this.list_artifacts(None, window, cx);
                })
            }))
    }

    /// What is done with the marked ones.
    fn artifacts_selection(&self, cx: &Context<Self>) -> Option<Div> {
        let listed = &self.artifacts.listed;
        let marked: Vec<String> = listed.checked.iter().cloned().collect();
        (!marked.is_empty()).then(|| {
            div()
                .flex()
                .flex_none()
                .gap_2()
                .child(trf("{} selected", &[&marked.len().to_string()]))
                .child(Self::artifact_text(
                    "artifacts-delete-marked",
                    "Delete",
                    cx,
                    move |this, window, cx| {
                        this.ask_delete_artifacts(marked.clone(), window, cx);
                    },
                ))
                .child(Self::artifact_text(
                    "artifacts-clear-marked",
                    "Clear",
                    cx,
                    |this, _, cx| {
                        this.artifacts.listed.checked.clear();
                        cx.notify();
                    },
                ))
        })
    }

    fn artifacts_error(&self, cx: &Context<Self>) -> Option<Div> {
        let listed = &self.artifacts.listed;
        listed.error.clone().map(|error| {
            let retry = Self::artifact_text("artifacts-retry", "Retry", cx, |this, window, cx| {
                this.list_artifacts(None, window, cx);
            });
            div()
                .flex()
                .gap_2()
                .text_color(cx.theme().danger)
                .child(error)
                .child(retry)
        })
    }

    /// What is said when the search and the filters leave nothing.
    fn artifacts_unmatched(cx: &Context<Self>) -> Div {
        let clear = Self::artifact_text(
            "artifacts-unfilter",
            "Clear filters",
            cx,
            |this, window, cx| {
                this.artifacts.listed.filter = Filter::default();
                if let Some((input, _)) = &this.artifacts.listed.search {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                cx.notify();
            },
        );
        nothing(
            div()
                .flex()
                .gap_2()
                .child(tr("No matching artifacts"))
                .child(clear),
            cx,
        )
    }

    pub(super) fn artifacts_view(&self, cx: &Context<Self>) -> AnyElement {
        let listed = &self.artifacts.listed;
        let (now, today) = moment();
        let sought = listed
            .search
            .as_ref()
            .map_or_else(String::new, |(input, _)| input.read(cx).value().to_string());
        let shown = listed.shown(&sought, now, today);
        let slugs: Vec<String> = shown.iter().map(|item| item.slug.clone()).collect();
        let rows: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(at, item)| self.artifact_row(item, at, now, cx))
            .collect();
        let filled = !listed.items.is_empty();
        let none_match = filled && shown.is_empty();
        let more = listed.cursor.clone().map(|cursor| {
            let label = if listed.loading {
                "Loading…"
            } else {
                "Load more"
            };
            Self::artifact_text("artifacts-more", label, cx, move |this, window, cx| {
                if !this.artifacts.listed.loading {
                    this.list_artifacts(Some(cursor.clone()), window, cx);
                }
            })
        });
        div()
            .id("artifacts")
            .map(|page| Self::searched_page(page, cx))
            .debug_selector(|| "artifacts".to_owned())
            .track_focus(&self.overlay_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                cx.stop_propagation();
                if this.artifacts.listed.open.take().is_some() {
                } else if this.artifacts.listed.checked.is_empty() {
                    this.toggle_artifacts(window, cx);
                } else {
                    this.artifacts.listed.checked.clear();
                }
                cx.notify();
            }))
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_sm()
            .child(self.artifacts_heading(cx))
            .children(filled.then(|| {
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .children(
                        listed
                            .search
                            .as_ref()
                            .map(|(input, _)| div().w_64().child(Input::new(input))),
                    )
                    .child(self.artifact_filters(cx))
            }))
            .children(self.artifacts_selection(cx))
            .children(self.artifacts_error(cx))
            .children(self.artifacts_empty(cx))
            .children(filled.then(|| self.artifact_header(&slugs, cx)))
            .children(none_match.then(|| Self::artifacts_unmatched(cx)))
            .child(
                div()
                    .id("artifact-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .children(more),
            )
            .children(self.artifact_details(now, cx))
            .into_any_element()
    }
}

/// A change of the filters, chosen in their menu.
type Change = Box<dyn Fn(&mut Filter) + 'static>;

#[cfg(test)]
mod tests {
    use super::{Artifact, DAY, Expires, Filter, Listed, Updated, length};

    fn artifact(name: &str, updated: i64, expires: i64) -> Artifact {
        let item = serde_json::json!({
            "artifact": { "slug": name, "title": name, "sourceContentType": "text/markdown", "byteSize": 3 },
            "shareUrl": "https://example.invalid/a",
        });
        let mut read = Artifact::read(&item).expect("item");
        read.updated = Some(updated);
        read.expires = Some(expires);
        read
    }

    #[test]
    fn the_list_is_searched_narrowed_and_the_newest_is_first() {
        let now = 100 * DAY;
        let listed = Listed {
            items: vec![
                artifact("old", now - 40 * DAY, now - DAY),
                artifact("new", now - DAY, now + DAY),
            ],
            ..Listed::default()
        };
        let names = |listed: &Listed, sought: &str| -> Vec<String> {
            let shown = listed.shown(sought, now, now);
            shown.iter().map(|item| item.name.clone()).collect()
        };
        assert_eq!(names(&listed, ""), ["new", "old"]);
        assert_eq!(names(&listed, "OLD"), ["old"]);
        assert_eq!(names(&listed, "markdown").len(), 2);
        let narrowed = Listed {
            filter: Filter {
                updated: Updated::Month,
                expires: Expires::Week,
                ..Filter::default()
            },
            ..listed
        };
        assert_eq!(names(&narrowed, ""), ["new"]);
        assert_eq!(length(3 * DAY + 5), "3d");
    }
}
