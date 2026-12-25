//! "New Markdown" of the menu of the button for a new tab: an empty file, or one of a template of the workspace.

use std::path::PathBuf;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::templates::{Template, new_markdown, templates};

use super::Workbench;
use crate::i18n::{tr, trf};

impl Workbench {
    /// Where a new file goes: the top of the workspace.
    fn markdown_root(&self, cx: &App) -> Option<PathBuf> {
        let here = self.workspace().path.clone();
        here.or_else(|| self.active_view()?.read(cx).working_directory())
    }

    /// The entry for a new file, or one for the empty file and one for each template.
    pub(super) fn new_markdown_entries(
        &self,
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let Some(root) = self.markdown_root(cx) else {
            return menu;
        };
        let entry = |label: SharedString, template: Option<Template>| {
            let workbench = workbench.clone();
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                let template = template.clone();
                let _ = workbench.update(cx, |this, cx| {
                    this.add_markdown(template.as_ref(), window, cx);
                });
            })
        };
        let menu = menu
            .separator()
            .item(entry(tr("New Markdown").into(), None));
        templates(&root).into_iter().fold(menu, |menu, template| {
            let label = trf("New Markdown: {}", &[&template.name]);
            menu.item(entry(label.into(), Some(template)))
        })
    }

    /// Make the file and open it to be typed in.
    pub(super) fn add_markdown(
        &mut self,
        template: Option<&Template>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.markdown_root(cx) else {
            return;
        };
        match new_markdown(&root, &root, template) {
            Ok(path) => {
                self.view_file(&path, window, cx);
                self.show_source(window, cx);
            }
            Err(error) => {
                self.sidebar
                    .report(trf("Not saved: {}", &[&error.to_string()]));
                cx.notify();
            }
        }
    }
}
