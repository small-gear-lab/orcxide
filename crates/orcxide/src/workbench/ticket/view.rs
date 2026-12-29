//! The page of an issue of Linear or Jira: what it says at the left, what it is at the right.
//!
//! The layout and the words follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/task-page/linear/issue-workspace/`,
//! `src/renderer/src/components/task-page/linear/item-drawer/`,
//! `src/renderer/src/components/task-page/linear/issues/linear-issue-due-date.tsx`,
//! `src/renderer/src/components/task-page/jira/issue-workspace/` and
//! `src/renderer/src/components/clipboard/issue-copy-target-messages.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use orcxide_core::LinkSource;

use super::{Panel, Shown, Workbench};
use crate::github::ticket_text;
use crate::github::tickets::{Choice, Detail, Edit, Remark};
use crate::github::trackers::{Ticket, Tracker};
use crate::i18n::{tr, trf};
use crate::workbench::dialog::button;
use crate::workbench::finder::Sought;
use crate::workbench::review::activity;
use crate::workbench::web_picture::{Signed, by, document, picture_line, untrusted};
use crate::workbench::write::Field;

/// The points offered at once.
const ESTIMATES: [u32; 5] = [1, 2, 3, 5, 8];

/// A button that tests and the keys can find.
fn pressed(id: &'static str, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    button(id, label, false, cx).debug_selector(move || id.to_owned())
}

fn heading(text: &'static str, cx: &App) -> Div {
    div()
        .flex_none()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(tr(text))
}

/// A part of the page under its name.
fn part(name: &'static str, cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .flex_col()
        .items_start()
        .gap_1()
        .child(heading(name, cx))
}

/// The day Linear means by `due`, and whether it has passed for an issue that is still open.
fn due_date(due: &str, state_type: &str, today: Date) -> Option<(String, bool)> {
    let date: Date = due.parse().ok()?;
    let at = date.at(0, 0, 0, 0);
    let said = if date.year() == today.year() {
        crate::dates::day(at)
    } else {
        crate::dates::day_year(at)
    };
    let closed = matches!(state_type, "completed" | "canceled" | "duplicate");
    Some((said, date < today && !closed))
}

impl Workbench {
    /// The workspace that the issue was linked to.
    fn workspace_of_ticket(&self, tracker: Tracker, key: &str) -> Option<PathBuf> {
        let source = match tracker {
            Tracker::Linear => LinkSource::Linear,
            Tracker::Jira => LinkSource::Jira,
        };
        let mut projects = self.sidebar.projects.iter();
        projects.find_map(|project| {
            let mut details = project.details.iter();
            details
                .find(|(_, details)| {
                    (details.links.iter())
                        .any(|link| link.source == source && link.key.eq_ignore_ascii_case(key))
                })
                .map(|(path, _)| path.clone())
        })
    }

    /// Put `text` on the clipboard and say what it is.
    fn copy_button(
        id: &'static str,
        label: &'static str,
        said: &'static str,
        text: String,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        pressed(id, tr(label), cx).on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            this.review.said = Some(tr(said).into());
            cx.notify();
        }))
    }

    /// A property as a button whose menu has the other values.
    fn property(
        id: &'static str,
        now: &str,
        choices: Vec<(String, bool, Edit)>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        Button::new(id)
            .debug_selector(move || id.to_owned())
            .label(now.to_owned())
            .small()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                choices.iter().fold(menu, |menu, (label, checked, edit)| {
                    let (workbench, edit) = (workbench.clone(), edit.clone());
                    let item = PopupMenuItem::new(label.clone()).checked(*checked);
                    menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.edit_ticket(edit.clone(), window, cx);
                        });
                    }))
                })
            })
    }

    fn assignee(&self, detail: &Detail, cx: &Context<Self>) -> Div {
        let now = if detail.assignee.is_empty() {
            tr("Unassigned")
        } else {
            &detail.assignee
        };
        let row = part("Assignee", cx);
        if detail.tracker == Tracker::Linear {
            let mut people = vec![(
                tr("Unassigned").to_owned(),
                detail.assignee.is_empty(),
                Edit::Assignee(None),
            )];
            people.extend(detail.people.iter().map(|person| {
                let edit = Edit::Assignee(Some(person.id.clone()));
                (person.name.clone(), person.name == detail.assignee, edit)
            }));
            return row.child(Self::property("ticket-assignee", now, people, cx));
        }
        let me = detail.me.clone();
        let sought = Sought::Assignee {
            key: detail.key.clone(),
            me: me.as_ref().map(|me| me.id.clone()),
        };
        let open = self
            .review
            .finder
            .as_ref()
            .filter(|finder| finder.sought == sought);
        let list = open.map(|finder| {
            let nobody = Choice {
                id: String::new(),
                name: tr("Unassigned").to_owned(),
            };
            Self::finder_view(
                finder,
                vec![nobody],
                |this, choice, window, cx| {
                    let person = Some(choice.id.clone()).filter(|id| !id.is_empty());
                    this.edit_ticket(Edit::Assignee(person), window, cx);
                },
                cx,
            )
            .w_full()
        });
        let to_me = me.filter(|me| me.name != detail.assignee).map(|me| {
            let label = trf("Assign to me ({})", &[&me.name]);
            pressed("ticket-assign-me", label, cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.edit_ticket(Edit::Assignee(Some(me.id.clone())), window, cx);
                },
            ))
        });
        row.child(pressed("ticket-assignee", now.to_owned(), cx).on_click(
            cx.listener(move |this, _, window, cx| this.toggle_finder(sought.clone(), window, cx)),
        ))
        .children(list)
        .children(to_me)
    }

    fn estimate(&self, shown: &Shown, detail: &Detail, cx: &Context<Self>) -> Div {
        let now = detail.estimate.map_or_else(
            || tr("Set estimate").to_owned(),
            |points| trf("Estimate {}", &[&points.to_string()]),
        );
        let open = (shown.open == Some(Panel::Estimate)).then(|| {
            let presets = ESTIMATES.into_iter().map(|points| {
                let id = SharedString::from(format!("estimate-{points}"));
                let selector = id.clone();
                button(id, points.to_string(), detail.estimate == Some(points), cx)
                    .debug_selector(move || selector.to_string())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_estimate(Some(points), window, cx);
                    }))
            });
            let field = Field::TicketEstimate(shown.key.clone());
            div()
                .flex()
                .flex_col()
                .gap_1()
                .w_full()
                .child(div().flex().flex_wrap().gap_1().children(presets))
                .children(self.review.lines.get(&field).map(Input::new))
                .children(
                    shown
                        .estimate_problem
                        .clone()
                        .map(|problem| div().text_color(cx.theme().danger).child(problem)),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .justify_end()
                        .child(pressed("estimate-clear", tr("Clear"), cx).on_click(
                            cx.listener(|this, _, window, cx| this.set_estimate(None, window, cx)),
                        ))
                        .child(pressed("estimate-save", tr("Save"), cx).on_click(
                            cx.listener(|this, _, window, cx| this.save_estimate(window, cx)),
                        )),
                )
        });
        part("Estimate", cx)
            .child(
                pressed("ticket-estimate", now, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.choose_estimate(window, cx))),
            )
            .children(open)
    }

    fn properties(&self, shown: &Shown, detail: &Detail, cx: &Context<Self>) -> Div {
        let or = |value: &str, absent: &'static str| {
            if value.is_empty() {
                tr(absent).to_owned()
            } else {
                value.to_owned()
            }
        };
        let options = |all: &[Choice], now: &str, to: &dyn Fn(&Choice) -> Edit| {
            all.iter()
                .map(|one| (one.name.clone(), one.name == now, to(one)))
                .collect::<Vec<_>>()
        };
        let states = options(&detail.states, &detail.state, &|state| {
            Edit::State(state.name.clone())
        });
        let mut priorities = options(&detail.priorities, &detail.priority, &|priority| {
            Edit::Priority(Some(priority.id.clone()))
        });
        // Linear has "no priority" among its own.
        if detail.tracker == Tracker::Jira {
            priorities.insert(
                0,
                (
                    tr("No priority").to_owned(),
                    detail.priority.is_empty(),
                    Edit::Priority(None),
                ),
            );
        }
        let linear = detail.tracker == Tracker::Linear;
        let due = due_date(
            &detail.due,
            &detail.state_type,
            TimeZone::system().to_datetime(Timestamp::now()).date(),
        );
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_3()
            .child(part("Status", cx).child(Self::property(
                "ticket-status",
                &or(&detail.state, "Status"),
                states,
                cx,
            )))
            .child(part("Priority", cx).child(Self::property(
                "ticket-priority",
                &or(&detail.priority, "No priority"),
                priorities,
                cx,
            )))
            .child(self.assignee(detail, cx))
            .when(linear, |all| all.child(self.estimate(shown, detail, cx)))
            .children(due.map(|(day, over)| {
                let (said, colour) = if over {
                    ("Overdue · {}", cx.theme().danger)
                } else {
                    ("Due {}", cx.theme().muted_foreground)
                };
                part("Due date", cx).child(div().text_color(colour).child(trf(said, &[&day])))
            }))
            .when(linear, |all| all.child(Self::team_labels(detail, cx)))
    }

    /// The labels of an issue of Linear, each of the team's to be put on or taken off.
    fn team_labels(detail: &Detail, cx: &Context<Self>) -> Div {
        let choices = detail
            .team_labels
            .iter()
            .map(|label| {
                let checked = detail.labels.contains(&label.name);
                let one = vec![label.id.clone()];
                let edit = if checked {
                    Edit::Labels {
                        add: Vec::new(),
                        remove: one,
                    }
                } else {
                    Edit::Labels {
                        add: one,
                        remove: Vec::new(),
                    }
                };
                (label.name.clone(), checked, edit)
            })
            .collect();
        let now = if detail.labels.is_empty() {
            tr("Add label").to_owned()
        } else {
            detail.labels.join(", ")
        };
        part("Labels", cx).child(Self::property("ticket-labels", &now, choices, cx))
    }

    fn project(&self, detail: &Detail, cx: &Context<Self>) -> Div {
        let now = if detail.project.is_empty() {
            tr("Add to project").to_owned()
        } else {
            detail.project.clone()
        };
        let open = self
            .review
            .finder
            .as_ref()
            .filter(|finder| finder.sought == Sought::Project);
        let list = open.map(|finder| {
            Self::finder_view(
                finder,
                Vec::new(),
                |this, choice, window, cx| {
                    this.edit_ticket(Edit::Project(choice.id.clone()), window, cx);
                },
                cx,
            )
            .w_full()
        });
        part("Project", cx)
            .child(pressed("ticket-project", now, cx).on_click(cx.listener(
                |this, _, window, cx| {
                    this.toggle_finder(Sought::Project, window, cx);
                },
            )))
            .children(list)
    }

    fn ticket_workspace(&self, path: Option<PathBuf>, cx: &Context<Self>) -> Div {
        let card = part("Workspace", cx);
        match path {
            Some(path) => {
                let name = self.workspace_name(&path);
                card.child(pressed("ticket-attached", name, cx).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.overlay = None;
                        this.show_workspace(Some(path.clone()), window, cx);
                    },
                )))
            }
            None => card.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("None yet")),
            ),
        }
    }

    fn actions(&self, detail: &Detail, cx: &Context<Self>) -> Div {
        let linear = detail.tracker == Tracker::Linear;
        let casing = self.prefs.source_control.jira_key_casing;
        let (identifier, said_identifier) = if linear {
            ("Copy identifier", "Identifier copied")
        } else {
            ("Copy key", "Key copied")
        };
        let branch = if linear {
            let proposed = Some(detail.branch.trim()).filter(|branch| !branch.is_empty());
            proposed.map_or_else(
                || Self::wanted(detail).workspace_name(casing),
                str::to_owned,
            )
        } else {
            ticket_text::jira_branch_name(&detail.key, &detail.title, casing)
        };
        let prompt = if linear {
            ticket_text::contained("linear", &ticket_text::linear_snapshot(detail))
        } else {
            ticket_text::jira_prompt(detail)
        };
        let url = detail.url.clone();
        let web = url.starts_with("https://") || url.starts_with("http://");
        let open = (web && !linear).then(|| {
            pressed("ticket-browser", trf("Open in {}", &["Jira"]), cx)
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        part("Actions", cx)
            .children(open)
            .child(Self::copy_button(
                "ticket-copy-url",
                "Copy URL",
                "URL copied",
                detail.url.clone(),
                cx,
            ))
            .child(Self::copy_button(
                "ticket-copy-key",
                identifier,
                said_identifier,
                detail.key.clone(),
                cx,
            ))
            .child(Self::copy_button(
                "ticket-copy-branch",
                "Copy suggested branch name",
                "Branch name copied",
                branch,
                cx,
            ))
            .child(Self::copy_button(
                "ticket-copy-prompt",
                "Copy prompt",
                "Prompt copied",
                prompt,
                cx,
            ))
    }

    /// The issue as a workspace is made for it.
    fn wanted(detail: &Detail) -> Ticket {
        Ticket {
            linear: crate::github::trackers::LinearFields::default(),
            tracker: detail.tracker,
            key: detail.key.clone(),
            title: detail.title.clone(),
            url: detail.url.clone(),
            state: detail.state.clone(),
            category: String::new(),
            status: String::new(),
            cells: crate::github::trackers::Cells::default(),
        }
    }

    fn ticket_heading(&self, shown: &Shown, cx: &Context<Self>) -> Div {
        let linear = shown.tracker == Tracker::Linear;
        let muted = cx.theme().muted_foreground;
        let detail = shown.detail.as_ref();
        let place = if linear {
            let organization = detail.map(|d| d.organization.as_str());
            let organization = organization.filter(|name| !name.is_empty());
            format!(
                "{} / {} · {}",
                organization.unwrap_or("Linear"),
                tr("Issues"),
                shown.key
            )
        } else {
            let url = detail.map_or("", |d| d.url.as_str());
            let host = url
                .split("//")
                .nth(1)
                .and_then(|rest| rest.split('/').next());
            let updated = detail.map_or_else(String::new, |d| activity::since(&d.updated));
            [host.unwrap_or("Jira"), &shown.key, &updated]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let heading = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                pressed("ticket-back", tr("Back"), cx)
                    .on_click(cx.listener(|this, _, window, cx| this.close_ticket(window, cx))),
            )
            .child(div().text_color(muted).child(place))
            .child(div().flex_1())
            .child(
                pressed("ticket-reload", tr("Reload"), cx)
                    .on_click(cx.listener(|this, _, window, cx| this.read_ticket(window, cx))),
            );
        let Some(detail) = detail else {
            return heading;
        };
        let url = detail.url.clone();
        let web = url.starts_with("https://") || url.starts_with("http://");
        let attached = linear
            .then(|| self.workspace_of_ticket(shown.tracker, &detail.key))
            .flatten();
        let wanted = Self::wanted(detail);
        let start = |id: &'static str, label: &'static str, primary: bool| {
            let wanted = wanted.clone();
            button(id, tr(label), primary, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.work_on_ticket(wanted.clone(), window, cx);
                }))
        };
        let of_linear = linear.then(|| {
            div()
                .flex()
                .gap_2()
                .child(Self::copy_button(
                    "ticket-link",
                    "Copy URL",
                    "URL copied",
                    detail.url.clone(),
                    cx,
                ))
                .children(web.then(|| {
                    pressed("ticket-browser", tr("Open on Linear"), cx)
                        .on_click(move |_, _, cx| cx.open_url(&url))
                }))
        });
        let heading = heading.children(of_linear);
        match attached {
            Some(path) => heading
                .child(
                    button("ticket-open-workspace", tr("Open workspace"), true, cx)
                        .debug_selector(|| "ticket-open-workspace".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.overlay = None;
                            this.show_workspace(Some(path.clone()), window, cx);
                        })),
                )
                .child(start("ticket-workspace", "Start new workspace", false)),
            None => heading.child(start("ticket-workspace", "Start workspace", true)),
        }
    }

    fn remark(
        index: usize,
        remark: &Remark,
        markdown: bool,
        signed: &Signed,
        cx: &Context<Self>,
    ) -> Div {
        let author = if remark.author.is_empty() {
            tr("Unknown").to_owned()
        } else {
            remark.author.clone()
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(div().text_color(cx.theme().muted_foreground).child(by(
                &remark.avatar,
                &author,
                format!("{author} · {}", activity::since(&remark.when)),
                cx,
            )))
            .child(Self::said(
                ("ticket-remark", index),
                &remark.body,
                markdown,
                // Linear's comments show only the links of pictures.
                (!markdown).then_some(signed),
            ))
    }

    /// Markdown as Linear has it; what is read of a Jira document is shown line by line. With `signed`, it is shown
    /// as a document, with its pictures.
    fn said(id: impl Into<ElementId>, text: &str, markdown: bool, signed: Option<&Signed>) -> Div {
        if markdown {
            return div().child(match signed {
                Some(signed) => document(id, text, signed),
                None => untrusted(id, text),
            });
        }
        let unsigned = Signed::default();
        let signed = signed.unwrap_or(&unsigned);
        div().children(text.lines().map(|line| {
            picture_line(line, signed).unwrap_or_else(|| {
                div()
                    .min_h(rems(1.2))
                    .child(SharedString::from(line.to_owned()))
                    .into_any_element()
            })
        }))
    }

    pub(in crate::workbench) fn ticket_view(
        &self,
        shown: &Shown,
        cx: &Context<Self>,
    ) -> AnyElement {
        let page = div()
            .id("ticket")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_sm()
            .child(self.ticket_heading(shown, cx))
            .children(
                shown
                    .problem
                    .clone()
                    .map(|said| div().flex_none().child(said)),
            )
            .children(
                self.review
                    .said
                    .clone()
                    .map(|said| div().flex_none().child(said)),
            );
        let Some(detail) = &shown.detail else {
            return page.into_any_element();
        };
        let linear = detail.tracker == Tracker::Linear;
        let aside = div()
            .id("ticket-aside")
            .w(rems(17.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_4()
            .overflow_y_scroll()
            .child(self.properties(shown, detail, cx))
            .when(linear, |aside| {
                let path = self.workspace_of_ticket(detail.tracker, &detail.key);
                aside
                    .child(self.project(detail, cx))
                    .child(self.ticket_workspace(path, cx))
            })
            .child(self.actions(detail, cx));
        page.children(
            detail
                .problems
                .iter()
                .map(|problem| div().text_color(cx.theme().danger).child(problem.clone())),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .gap_4()
                .child(self.ticket_body(shown, detail, cx))
                .child(aside),
        )
        .into_any_element()
    }

    fn description(&self, shown: &Shown, detail: &Detail, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let linear = detail.tracker == Tracker::Linear;
        let field = Field::TicketDescription(shown.key.clone());
        if shown.describing
            && let Some(input) = self.review.texts.get(&field)
        {
            return div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.drop_description(window, cx);
                    }
                }))
                .child(Textarea::new(input))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .justify_end()
                        .items_center()
                        .child(div().text_color(muted).child(tr("Ctrl+Enter to save")))
                        .child(pressed("description-save", tr("Save"), cx).on_click(
                            cx.listener(|this, _, window, cx| this.save_description(window, cx)),
                        )),
                );
        }
        let said = if detail.description.trim().is_empty() {
            div()
                .text_color(muted)
                .child(tr("No description provided."))
        } else {
            let signed = Signed::of(&self.tracker_variables());
            Self::said(
                "ticket-description",
                &detail.description,
                linear,
                Some(&signed),
            )
        };
        let room = div().flex().flex_none().flex_col().items_start().gap_1();
        room.child(said.w_full()).when(linear, |room| {
            room.child(
                pressed("description-edit", tr("Edit description"), cx)
                    .on_click(cx.listener(|this, _, window, cx| this.describe(window, cx))),
            )
        })
    }

    fn sub_issues(&self, shown: &Shown, detail: &Detail, cx: &Context<Self>) -> Div {
        let rows = detail.sub_issues.iter().enumerate().map(|(index, sub)| {
            let key = sub.key.clone();
            let tracker = detail.tracker;
            div()
                .id(("sub-issue", index))
                .debug_selector(move || format!("sub-issue-{index}"))
                .flex()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().accent))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(sub.state.clone()),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(sub.key.clone()),
                )
                .child(div().flex_1().min_w_0().truncate().child(sub.title.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_ticket(tracker, key.clone(), window, cx);
                }))
        });
        let field = Field::TicketSubIssue(shown.key.clone());
        let form =
            (shown.open == Some(Panel::SubIssue)).then(|| {
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .children(self.review.lines.get(&field).map(Input::new))
                    .child(pressed("sub-issue-create", tr("Create"), cx).on_click(
                        cx.listener(|this, _, window, cx| this.create_sub_issue(window, cx)),
                    ))
            });
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_1()
            .children(rows)
            .child(
                div().flex().child(
                    pressed("sub-issue-add", tr("Add sub-issues"), cx).on_click(
                        cx.listener(|this, _, window, cx| this.write_sub_issue(window, cx)),
                    ),
                ),
            )
            .children(form)
    }

    fn ticket_body(&self, shown: &Shown, detail: &Detail, cx: &Context<Self>) -> Stateful<Div> {
        let linear = detail.tracker == Tracker::Linear;
        let line = |field: Field| self.review.lines.get(&field).map(Input::new);
        let muted = cx.theme().muted_foreground;
        let signed = Signed::of(&self.tracker_variables());
        let comments = detail
            .comments
            .iter()
            .enumerate()
            .map(|(index, remark)| Self::remark(index, remark, linear, &signed, cx));
        let title = Field::TicketTitle(shown.key.clone());
        let title =
            div()
                .flex()
                .gap_2()
                .items_center()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.drop_title(window, cx);
                        this.focus_active(window, cx);
                    }
                }))
                .child(div().flex_1().children(line(title)))
                .map(|row| {
                    if linear {
                        row.child(div().text_color(muted).child(tr("↵ to save")))
                    } else {
                        row.child(pressed("title-save", tr("Save"), cx).on_click(
                            cx.listener(|this, _, window, cx| this.save_title(window, cx)),
                        ))
                    }
                });
        let labels = (!linear).then(|| {
            let save = pressed("labels-save", tr("Save"), cx)
                .on_click(cx.listener(|this, _, window, cx| this.save_labels(window, cx)));
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .child(heading("Labels", cx))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .children(line(Field::TicketLabels(shown.key.clone()))),
                        )
                        .child(save),
                )
        });
        let comment = Field::TicketComment(shown.key.clone());
        let updated = activity::since(&detail.updated);
        div()
            .id("ticket-body")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .overflow_y_scroll()
            .child(title)
            .children(labels)
            .child(self.description(shown, detail, cx))
            .when(linear, |body| {
                body.child(self.sub_issues(shown, detail, cx))
            })
            .child(heading(if linear { "Activity" } else { "Comments" }, cx))
            .when(linear && !updated.is_empty(), |body| {
                body.child(
                    div()
                        .flex_none()
                        .text_color(muted)
                        .child(trf("Updated {}", &[&updated])),
                )
            })
            .when(detail.comments.is_empty(), |body| {
                body.child(
                    div()
                        .flex_none()
                        .text_color(muted)
                        .child(tr("No comments yet.")),
                )
            })
            .children(comments)
            .children(self.review.texts.get(&comment).map(Textarea::new))
            .child(div().flex().flex_none().justify_end().child(
                button("ticket-comment", tr("Comment"), true, cx).on_click(
                    cx.listener(|this, _, window, cx| this.send_ticket_comment(window, cx)),
                ),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::due_date;
    use jiff::civil::Date;

    #[test]
    fn a_day_is_overdue_only_for_an_issue_that_is_open() {
        let today: Date = "2026-03-10".parse().expect("a day");
        let due = |day, state| due_date(day, state, today);
        assert_eq!(
            due("2026-03-09", "started"),
            Some(("Mar 9".to_owned(), true))
        );
        assert_eq!(
            due("2026-03-09", "completed"),
            Some(("Mar 9".to_owned(), false))
        );
        assert_eq!(
            due("2027-01-02", "started"),
            Some(("Jan 2, 2027".to_owned(), false))
        );
        assert_eq!(due("", "started"), None);
    }
}
