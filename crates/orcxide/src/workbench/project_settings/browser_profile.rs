// The setting and its words follow Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/settings/repository/RepositoryBrowserProfileSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Browser profile" of a project: the one its new tabs are of.

use std::path::Path;

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::super::Workbench;
use super::Form;
use crate::backend::Change;
use crate::i18n::{tr, trf};

impl Workbench {
    /// Keep the profile of a project at once; nothing follows the Browser setting.
    pub(in crate::workbench) fn choose_project_profile(
        &mut self,
        repository: &Path,
        chosen: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project_at(repository) else {
            return;
        };
        let name = project.repository.name.clone();
        let mut settings = project.repository.settings.clone();
        settings.browser_profile.clone_from(&chosen);
        let form = self.project_form.as_mut();
        if let Some(form) = form.filter(|form| form.repository == repository) {
            form.browser_profile = chosen;
        }
        let change = Change::Configure {
            repository: repository.to_owned(),
            name,
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    pub(super) fn browser_profile_section(&self, form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let profiles = self.profile_list();
        let name_of = |id: &str| {
            let found = profiles.iter().find(|profile| profile.id == id);
            found.map(|profile| profile.label.clone())
        };
        let usual = name_of(&self.usual_profile()).unwrap_or_default();
        let inherit = trf("Browser setting ({})", &[&usual]);
        let picked = form.browser_profile.clone();
        let named = picked.as_deref().and_then(name_of);
        let gone = picked.is_some() && named.is_none();
        let shown = named.unwrap_or_else(|| inherit.clone());
        let choices: Vec<(Option<String>, String)> = std::iter::once((None, inherit))
            .chain(
                profiles
                    .iter()
                    .map(|p| (Some(p.id.clone()), p.label.clone())),
            )
            .collect();
        let workbench = cx.weak_entity();
        let repository = form.repository.clone();
        let choose = Button::new("project-profile")
            .label(shown)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(menu, |menu, (id, name)| {
                    let (workbench, repository) = (workbench.clone(), repository.clone());
                    let (id, checked) = (id.clone(), *id == picked);
                    menu.item(PopupMenuItem::new(name.clone()).checked(checked).on_click(
                        move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.choose_project_profile(&repository, id.clone(), window, cx);
                            });
                        },
                    ))
                })
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Browser profile")),
            )
            .child(div().text_color(muted).child(tr(
                "New tabs, including agent tabs, use this profile. Use the same profile across projects to share logins.",
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(tr("Profile for new tabs"))
                    .child(choose),
            )
            .children(gone.then(|| {
                div().child(tr(
                    "The profile picked for this project was deleted, so new tabs follow the Browser setting.",
                ))
            }))
    }
}
