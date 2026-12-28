// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/source-control/BaseRefPicker.tsx
//   src/renderer/src/components/right-sidebar/source-control/panel/change-scope-menu.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Change Base Ref" of the menu of what is compared: the branch that the changes of a workspace are compared with.

use std::path::PathBuf;

use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::tr;
use crate::workbench::Workbench;

/// What there is to choose from.
pub(super) struct Bases {
    directory: PathBuf,
    names: Vec<String>,
    /// What was chosen for this workspace.
    chosen: Option<String>,
    /// What it is compared with now.
    current: Option<String>,
}

/// So many are listed; more are found by their name.
const LISTED: usize = 50;

impl Workbench {
    fn open_bases(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(filter) = self.diff.fields.as_ref().map(|f| f.filter.clone()) {
            filter.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let directory = self.diff.directory.clone();
        let reading = cx.background_spawn(async move {
            let names = orcxide_core::base_choices(&directory)?;
            Ok::<_, orcxide_core::Error>(Bases {
                names,
                chosen: orcxide_core::chosen_base(&directory),
                current: orcxide_core::comparison_base(&directory).ok(),
                directory,
            })
        });
        cx.spawn(async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(bases) if bases.directory == this.diff.directory => {
                        this.diff.log.bases = Some(bases);
                    }
                    Ok(_) => {}
                    Err(error) => this.diff.log.said = Some(error.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_base_ref(&mut self, base: Option<String>, window: &Window, cx: &mut Context<Self>) {
        self.diff.log.bases = None;
        self.diff.log.open = false;
        let directory = self.diff.directory.clone();
        let choosing =
            cx.background_spawn(
                async move { orcxide_core::choose_base(&directory, base.as_deref()) },
            );
        cx.spawn_in(window, async move |this, cx| {
            let chosen = choosing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = chosen {
                    this.diff.log.said = Some(error.to_string().into());
                }
                this.read_changes(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The row of the menu that opens the list; none where no branch is checked out.
    pub(super) fn change_base_row(&self, cx: &Context<Self>) -> Option<AnyElement> {
        (self.diff.source.branch.is_some() && self.diff.log.bases.is_none()).then(|| {
            Self::base_row(
                "change-base".into(),
                tr("Change Base Ref").into(),
                false,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.open_bases(window, cx)))
            .into_any_element()
        })
    }

    fn base_row(
        id: SharedString,
        name: SharedString,
        current: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selector = id.clone();
        div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .flex()
            .flex_none()
            .justify_between()
            .gap_2()
            .pl_5()
            .pr_1()
            .py_0p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(div().min_w_0().truncate().child(name))
            .when(current, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Current")),
                )
            })
    }

    /// The branches, in place of the commits.
    pub(super) fn base_rows(&self, bases: &Bases, cx: &Context<Self>) -> Vec<AnyElement> {
        let filter = self.diff.fields.as_ref().map(|f| &f.filter);
        let query = filter
            .map_or_default(|f| f.read(cx).value())
            .trim()
            .to_lowercase();
        let mut rows = vec![
            div()
                .px_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr("Pick a base branch below"))
                .into_any_element(),
        ];
        rows.extend(filter.map(|f| Input::new(f).small().into_any_element()));
        if bases.chosen.is_some() {
            rows.push(
                Self::base_row(
                    "use-primary-base".into(),
                    tr("Use Primary").into(),
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.choose_base_ref(None, window, cx);
                }))
                .into_any_element(),
            );
        }
        let found = bases
            .names
            .iter()
            .filter(|name| name.to_lowercase().contains(&query))
            .take(LISTED);
        rows.extend(found.map(|name| {
            let current = bases
                .current
                .as_ref()
                .is_some_and(|current| current == name || current.ends_with(&format!("/{name}")));
            let id = SharedString::from(format!("base-{name}"));
            let picked = name.clone();
            Self::base_row(id, name.clone().into(), current, cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_base_ref(Some(picked.clone()), window, cx);
                }))
                .into_any_element()
        }));
        rows
    }
}
