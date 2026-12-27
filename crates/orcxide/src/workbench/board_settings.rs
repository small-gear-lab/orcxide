// The settings of the board, their words and what they do to the cards follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/sidebar/workspace-board/surface/WorkspaceKanbanSettingsMenu.tsx
//   src/renderer/src/components/sidebar/workspace-board/surface/use-workspace-kanban-status-actions.ts
//   src/renderer/src/components/sidebar/workspace-status/presentation/workspace-status-icon-options.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The gear of the board: the statuses that are its columns, and whether the board moves Linear issues along.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::Status;
use orcxide_core::statuses::{self, COLORS, ICONS, StatusDefinition};

use super::Workbench;
use super::board::{color_of, icon_of, status_mark};
use crate::config::status_name;
use crate::i18n::{tr, trf};

/// What the open settings hold.
pub(super) struct BoardSettings {
    /// The field with the name of each status.
    names: Vec<(Status, Entity<InputState>, Subscription)>,
    /// The status whose color and icon are being chosen.
    looks: Option<Status>,
}

/// What a color of a status is called.
fn color_name(color: &str) -> &'static str {
    match color {
        "blue" => tr("Blue"),
        "sky" => tr("Sky"),
        "violet" => tr("Violet"),
        "amber" => tr("Amber"),
        "emerald" => tr("Emerald"),
        "rose" => tr("Rose"),
        "zinc" => tr("Zinc"),
        "conductor-done" => tr("Conductor Done"),
        "conductor-review" => tr("Conductor Review"),
        "conductor-progress" => tr("Conductor Progress"),
        _ => tr("Neutral"),
    }
}

/// What an icon of a status is called.
fn icon_name(icon: &str) -> &'static str {
    match icon {
        "circle" => tr("Circle"),
        "circle-progress" => tr("Progress"),
        "circle-dashed" => tr("Dashed"),
        "circle-ellipsis" => tr("Waiting"),
        "git-pull-request" => tr("Review"),
        "timer" => tr("Timer"),
        "flag" => tr("Flag"),
        "circle-alert" => tr("Alert"),
        "circle-pause" => tr("Paused"),
        "circle-play" => tr("Play"),
        "circle-check" | "conductor-done" => tr("Done"),
        "ban" => tr("Blocked"),
        "conductor-review" => tr("In review"),
        "conductor-progress" => tr("In progress"),
        _ => tr("Dot"),
    }
}

/// The statuses as the settings file keeps them.
fn written(statuses: &[StatusDefinition]) -> toml_edit::Value {
    let tables = statuses.iter().map(|status| {
        let mut table = toml_edit::InlineTable::new();
        table.insert("id", status.id.id().into());
        table.insert("label", status.label.as_str().into());
        table.insert("color", status.color.as_str().into());
        table.insert("icon", status.icon.as_str().into());
        toml_edit::Value::InlineTable(table)
    });
    toml_edit::Value::Array(tables.collect())
}

impl Workbench {
    /// Open the settings of the board, or close them.
    pub(super) fn toggle_board_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.board.settings.take().is_none() {
            self.fill_board_settings(None, window, cx);
        }
        cx.notify();
    }

    /// Give every status a field with its name.
    fn fill_board_settings(
        &mut self,
        looks: Option<Status>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let statuses = self.prefs.board.statuses.clone();
        let names = statuses.iter().map(|status| {
            let (id, name) = (status.id, status_name(status));
            let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
            let typed = cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.rename_status(id, window, cx);
                }
            });
            (id, input, typed)
        });
        let names = names.collect();
        self.sidebar.board.settings = Some(BoardSettings { names, looks });
    }

    /// Show and keep the statuses as they are now.
    fn keep_board_statuses(
        &mut self,
        statuses: Vec<StatusDefinition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = written(&statuses);
        self.prefs.board.statuses = statuses;
        self.keep_board_setting("statuses", value, window, cx);
        if let Some(open) = &self.sidebar.board.settings {
            let looks = open.looks;
            self.fill_board_settings(looks, window, cx);
        }
        cx.notify();
    }

    /// Call the status what its field says, unless that is nothing.
    fn rename_status(&mut self, id: Status, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.sidebar.board.settings else {
            return;
        };
        let Some((_, input, _)) = open.names.iter().find(|(of, ..)| *of == id) else {
            return;
        };
        let input = input.clone();
        let said = statuses::label_of(&input.read(cx).value());
        let mut statuses = self.prefs.board.statuses.clone();
        let Some(status) = statuses.iter_mut().find(|s| s.id == id) else {
            return;
        };
        let now = status_name(status);
        match said {
            Some(said) if said != now => {
                status.label = said;
                self.keep_board_statuses(statuses, window, cx);
            }
            Some(_) => {}
            None => input.update(cx, |input, cx| input.set_value(now, window, cx)),
        }
    }

    fn change_status_looks(
        &mut self,
        id: Status,
        change: impl FnOnce(&mut StatusDefinition),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut statuses = self.prefs.board.statuses.clone();
        if let Some(status) = statuses.iter_mut().find(|s| s.id == id) {
            change(status);
            self.keep_board_statuses(statuses, window, cx);
        }
    }

    fn move_status(&mut self, at: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut statuses = self.prefs.board.statuses.clone();
        if at < statuses.len() && to < statuses.len() {
            let moved = statuses.remove(at);
            statuses.insert(to, moved);
            self.keep_board_statuses(statuses, window, cx);
        }
    }

    fn add_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut statuses = self.prefs.board.statuses.clone();
        let number = statuses.len() + 1;
        let id = statuses::make_id(&format!("Status {number}"), &statuses);
        statuses.push(StatusDefinition {
            id,
            label: trf("Status {}", &[&number.to_string()]),
            color: COLORS[(number - 1) % COLORS.len()].to_owned(),
            icon: "circle-dot".to_owned(),
        });
        self.keep_board_statuses(statuses, window, cx);
    }

    /// Take a status away; its workspaces go to the column beside it.
    fn remove_status(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut statuses = self.prefs.board.statuses.clone();
        if statuses.len() <= 1 || at >= statuses.len() {
            return;
        }
        let removed = statuses[at].id;
        let paths: Vec<PathBuf> = self
            .sidebar
            .projects
            .iter()
            .flat_map(|project| {
                let paths = project.worktrees.iter().map(|w| &w.path);
                paths.filter(|path| {
                    let own = project.details.get(*path).map_or_default(|d| d.status);
                    self.prefs.board.column(own) == removed
                })
            })
            .cloned()
            .collect();
        statuses.remove(at);
        let beside = statuses[at.min(statuses.len() - 1)].id;
        self.keep_board_statuses(statuses, window, cx);
        self.keep_statuses(paths, beside, window, cx);
    }

    /// The colors and the icons a status may have.
    fn status_looks(status: &StatusDefinition, cx: &Context<Self>) -> Div {
        let id = status.id;
        let name = status_name(status);
        let heading = |said: &'static str| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(said)
        };
        let colors = COLORS.iter().enumerate().map(|(at, &color)| {
            let chosen = status.color == color;
            let tip = trf("Set {} color to {}", &[&name, color_name(color)]);
            Button::new(("status-color", at))
                .debug_selector(move || format!("status-color-{color}"))
                .ghost()
                .xsmall()
                .selected(chosen)
                .tooltip(tip)
                .child(div().size_3().rounded_full().bg(color_of(color, cx)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let change = |s: &mut StatusDefinition| color.clone_into(&mut s.color);
                    this.change_status_looks(id, change, window, cx);
                }))
        });
        let icons = ICONS.iter().enumerate().map(|(at, &icon)| {
            let chosen = status.icon == icon;
            let tip = trf("Set {} icon to {}", &[&name, icon_name(icon)]);
            Button::new(("status-icon", at))
                .debug_selector(move || format!("status-icon-{icon}"))
                .ghost()
                .xsmall()
                .selected(chosen)
                .tooltip(tip)
                .icon(icon_of(icon))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let change = |s: &mut StatusDefinition| icon.clone_into(&mut s.icon);
                    this.change_status_looks(id, change, window, cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pl_6()
            .child(heading(tr("Color")))
            .child(div().flex().flex_wrap().gap_1().children(colors))
            .child(heading(tr("Icon")))
            .child(div().flex().flex_wrap().gap_1().children(icons))
    }

    fn status_row(&self, at: usize, open: &BoardSettings, cx: &Context<Self>) -> Div {
        let status = &self.prefs.board.statuses[at];
        let count = self.prefs.board.statuses.len();
        let id = status.id;
        let name = status_name(status);
        let field = open.names.iter().find(|(of, ..)| *of == id);
        let looks = (open.looks == Some(id)).then(|| Self::status_looks(status, cx));
        let button = |what: &'static str, icon: IconName, tip: String| {
            Button::new((what, at))
                .debug_selector(move || format!("{what}-{}", id.id()))
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tip)
        };
        let row = div()
            .flex()
            .items_center()
            .gap_1()
            .child(status_mark(status, cx))
            .child(
                div()
                    .debug_selector(move || format!("status-name-{}", id.id()))
                    .flex_1()
                    .min_w_0()
                    .children(field.map(|(_, input, _)| Input::new(input).small())),
            )
            .child(
                button(
                    "status-appearance",
                    IconName::Palette,
                    trf("Customize {} appearance", &[&name]),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(open) = &mut this.sidebar.board.settings {
                        open.looks = (open.looks != Some(id)).then_some(id);
                    }
                    cx.notify();
                })),
            )
            .child(
                button(
                    "status-left",
                    IconName::ArrowUp,
                    trf("Move {} left", &[&name]),
                )
                .disabled(at == 0)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.move_status(at, at.saturating_sub(1), window, cx);
                })),
            )
            .child(
                button(
                    "status-right",
                    IconName::ArrowDown,
                    trf("Move {} right", &[&name]),
                )
                .disabled(at + 1 >= count)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.move_status(at, at + 1, window, cx);
                })),
            )
            .child(
                button("status-remove", IconName::Trash, trf("Remove {}", &[&name]))
                    .disabled(count <= 1)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove_status(at, window, cx);
                    })),
            );
        div().flex().flex_col().gap_1().child(row).children(looks)
    }

    /// The settings of the board, over it while they are open.
    pub(super) fn board_settings(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let open = self.sidebar.board.settings.as_ref()?;
        let rows = (0..self.prefs.board.statuses.len()).map(|at| self.status_row(at, open, cx));
        let sync = Switch::new("board-sync")
            .checked(self.prefs.board.sync_linear_status)
            .on_click(cx.listener(|this, on: &bool, window, cx| {
                this.prefs.board.sync_linear_status = *on;
                this.keep_board_setting("sync_linear_status", (*on).into(), window, cx);
                cx.notify();
            }));
        let panel = div()
            .id("board-settings")
            .debug_selector(|| "board-settings".to_owned())
            .occlude()
            .absolute()
            .top_10()
            .right_2()
            .w_80()
            .max_h_4_5()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .shadow_md()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(tr("Sync board and issue status"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(tr("Moving a linked workspace updates its Linear issue status when a matching workflow state exists.")),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "board-sync".to_owned())
                            .child(sync),
                    ),
            )
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("Statuses")))
            .children(rows)
            .child(
                Button::new("status-add")
                    .debug_selector(|| "status-add".to_owned())
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .label(tr("Add status"))
                    .on_click(cx.listener(|this, _, window, cx| this.add_status(window, cx))),
            );
        Some(panel.into_any_element())
    }
}
