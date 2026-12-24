//! The menu of the toolbar of the browser view.

use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use super::Ask;
use super::context::Wanted;
use crate::browser::zoom::Step;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// An entry of a menu that does `then` with the window.
pub(super) fn entry(
    workbench: &WeakEntity<Workbench>,
    label: impl Into<SharedString>,
    then: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let workbench = workbench.clone();
    PopupMenuItem::new(label.into()).on_click(move |_, window, cx| {
        // A window that is gone has no menu to press.
        let _ = workbench.update(cx, |this, cx| then(this, window, cx));
    })
}

impl Workbench {
    pub(super) fn browser_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let percent = self.browser.zoom_percent();
        // A page without a host, such as an empty one, has nothing to keep a zoom for.
        let fixed = !self.browser.place.url.contains("://");
        Button::new("browser-menu")
            .debug_selector(|| "browser-menu".to_owned())
            .icon(IconName::Ellipsis)
            .ghost()
            .xsmall()
            .tooltip(tr("Browser menu"))
            .dropdown_menu(move |menu, _, _| {
                let zoom = |label: &'static str, step: Step| {
                    entry(&workbench, tr(label), move |this, window, cx| {
                        this.browse(Ask::Zoom(step), window, cx);
                    })
                    .disabled(fixed)
                };
                let history = entry(&workbench, tr("History"), Self::show_history);
                menu.item(entry(&workbench, tr("Find on page"), Self::open_find))
                    .separator()
                    .label(trf("Zoom {}%", &[&percent.to_string()]))
                    .item(zoom("Zoom In", Step::In))
                    .item(zoom("Zoom Out", Step::Out))
                    .item(zoom("Reset zoom", Step::Reset))
                    .separator()
                    .item(history)
                    .item(entry(
                        &workbench,
                        tr("Open browser devtools"),
                        |this, window, cx| {
                            this.browse(Ask::Context(Wanted::Inspect), window, cx);
                        },
                    ))
            })
    }
}
