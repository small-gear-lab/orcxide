//! The menu of the toolbar of the browser view.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Side, Sizable as _};
use gpui_kit::*;

use super::context::Wanted;
use super::{Ask, BrowserHardReload, FindInBrowser, ShowBrowserHistory};
use crate::browser::display::Scheme;
use crate::browser::links::web;
use crate::browser::viewport::{PRESETS, Preset};
use crate::browser::zoom::Step;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::settings::Section;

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
    /// "Open in default browser": give the address of the page to the browser of the system.
    fn open_page_outside(&self, cx: &App) {
        if web(&self.browser.place.url) {
            cx.open_url(&self.browser.place.url);
        }
    }

    pub(super) fn browser_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let percent = self.browser.zoom_percent();
        // A page without a host, such as an empty one, has nothing to keep a zoom for.
        let fixed = !self.browser.place.url.contains("://");
        let screen = self.browser.viewport();
        let shown = self.browser.display;
        // What the system browser can be given: a file of this machine stays in the page that is shut in.
        let outside = web(&self.browser.place.url);
        Button::new("browser-menu")
            .debug_selector(|| "browser-menu".to_owned())
            .icon(IconName::Ellipsis)
            .ghost()
            .xsmall()
            .tooltip(tr("Browser menu"))
            .dropdown_menu(move |menu, window, cx| {
                let zoom = |label: &'static str, step: Step| {
                    entry(&workbench, tr(label), move |this, window, cx| {
                        this.browse(Ask::Zoom(step), window, cx);
                    })
                    .disabled(fixed)
                };
                let screens = workbench.clone();
                let appearance = workbench.clone();
                let fitted = shown.is_some_and(|shown| shown.fit_width);
                // Orca marks what is on at the right, and leaves the icons where they are.
                let menu = menu
                    .check_side(Side::Right)
                    .item(
                        entry(&workbench, tr("Find on page"), Self::open_find)
                            .icon(IconName::Search)
                            .action(Box::new(FindInBrowser)),
                    )
                    .separator()
                    .label(trf("Zoom {}%", &[&percent.to_string()]))
                    .item(zoom("Zoom In", Step::In).icon(IconName::ZoomIn))
                    .item(zoom("Zoom Out", Step::Out))
                    .item(zoom("Reset zoom", Step::Reset))
                    .item(
                        entry(&workbench, tr("Fit to Width"), move |this, window, cx| {
                            this.browse(Ask::FitWidth(!fitted), window, cx);
                        })
                        .icon(IconName::MoveHorizontal)
                        .checked(fitted)
                        .disabled(shown.is_none()),
                    );
                let monitor = Some(Icon::new(IconName::Monitor));
                let label = tr("Viewport Size");
                let menu = menu.submenu_with_icon(monitor, label, window, cx, move |menu, _, _| {
                    let choice = |label: &'static str, to: Option<&'static Preset>| {
                        entry(&screens, tr(label), move |this, window, cx| {
                            this.browse(Ask::Viewport(to), window, cx);
                        })
                        .checked(screen == to)
                    };
                    PRESETS.iter().fold(
                        menu.item(choice("Default", None)).separator(),
                        |menu, to| menu.item(choice(to.label, Some(to))),
                    )
                });
                // A page without a site has none to keep an appearance for.
                let menu = if shown.is_none() {
                    menu.item(
                        PopupMenuItem::new(tr("Appearance"))
                            .icon(IconName::SunMoon)
                            .disabled(true),
                    )
                } else {
                    let icon = Some(Icon::new(IconName::SunMoon));
                    menu.submenu_with_icon(icon, tr("Appearance"), window, cx, move |menu, _, _| {
                        let choice = |label: &'static str, to: Option<Scheme>| {
                            entry(&appearance, tr(label), move |this, window, cx| {
                                this.browse(Ask::Appearance(to), window, cx);
                            })
                            .checked(shown.is_some_and(|shown| shown.color_scheme == to))
                        };
                        menu.item(choice("Match Orcxide", None))
                            .separator()
                            .item(choice("Light", Some(Scheme::Light)))
                            .item(choice("Dark", Some(Scheme::Dark)))
                    })
                };
                of_the_page(menu, &workbench, outside)
            })
    }
}

/// The last entries of the menu, about the page as a whole.
fn of_the_page(menu: PopupMenu, workbench: &WeakEntity<Workbench>, outside: bool) -> PopupMenu {
    menu.separator()
        .item(
            entry(workbench, tr("Hard Reload"), |this, window, cx| {
                this.browse(Ask::HardReload, window, cx);
            })
            .icon(IconName::RotateCcw)
            .action(Box::new(BrowserHardReload)),
        )
        .item(
            entry(
                workbench,
                tr("Open browser devtools"),
                |this, window, cx| {
                    this.browse(Ask::Context(Wanted::Inspect), window, cx);
                },
            )
            .icon(IconName::SquareCode),
        )
        .item(
            entry(workbench, tr("Open in default browser"), |this, _, cx| {
                this.open_page_outside(cx);
            })
            .icon(IconName::ExternalLink)
            .disabled(!outside),
        )
        .separator()
        .item(
            entry(workbench, tr("History"), Workbench::show_history)
                .icon(IconName::RotateCcwClock)
                .action(Box::new(ShowBrowserHistory)),
        )
        .item(
            entry(workbench, tr("Browser Settings…"), |this, window, cx| {
                this.open_settings_at(Section::Browser, window, cx);
            })
            .icon(IconName::Settings),
        )
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use crate::workbench::tests::workbench;

    #[gpui_kit::test]
    fn only_a_web_page_is_given_to_the_browser_of_the_system(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        let mut open = |url: &str| {
            view.update(cx, |this, cx| {
                url.clone_into(&mut this.browser.place.url);
                this.open_page_outside(cx);
            });
        };
        open("file:///etc/passwd");
        open("about:blank");
        assert_eq!(cx.opened_url(), None);
        view.update(cx, |this, cx| {
            "https://example.com/a".clone_into(&mut this.browser.place.url);
            this.open_page_outside(cx);
        });
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/a"));
    }
}
