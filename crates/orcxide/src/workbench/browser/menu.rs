//! The menu of the toolbar of the browser view.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Icon, Side, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::context::Wanted;
use super::{Ask, BrowserHardReload, FindInBrowser, ShowBrowserHistory};
use crate::browser::display::Scheme;
use crate::browser::links::web;
use crate::browser::viewport::{PRESETS, Preset};
use crate::browser::zoom::{self, Step};
use crate::i18n::tr;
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
        let url = self.outside_url(&self.browser.place.url);
        if let Some(url) = url.filter(|url| web(url)) {
            cx.open_url(&url);
        }
    }

    /// "Import browser data…": into the profile of the page.
    fn import_into_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.browser.place.url.clone();
        if let Some(profile) = self.tab_profile() {
            self.open_browser_import(profile, Some(&page), window, cx);
        }
    }

    /// The profiles as the "Profile" submenu lists them.
    fn menu_profiles(&self) -> Vec<Listed> {
        let roots = self.profile_roots_shown();
        let listed = self.profile_list().into_iter().map(|profile| {
            let source = roots.as_ref().and_then(|(root, _)| {
                let source = crate::browser::profiles::source(root, &profile.id)?;
                // The browser it was imported from, without the name of its profile.
                Some(source.split(" (").next().unwrap_or_default().to_owned())
            });
            let label = match source {
                Some(source) => format!("{} · {source}", profile.label),
                None => profile.label,
            };
            Listed {
                id: profile.id,
                label,
            }
        });
        listed.collect()
    }

    pub(super) fn browser_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        // Nothing is imported into the browser of an SSH host.
        let routed = self.browser.at.host.is_some();
        let screen = self.browser.viewport();
        let shown = self.browser.display;
        // What the system browser can be given: a file of this machine stays in the page that is shut in.
        let url = &self.browser.place.url;
        let outside = web(url) && self.outside_url(url).is_some();
        // "Refresh from {source}" of the profile of the page, where its cookies were imported.
        let used = self.tab_profile().filter(|_| !routed).map(|used| used.id);
        // "Profile": which the tab is of, and the others it can be switched to.
        let own = self.browser.at.profile.clone();
        let profiles = self.menu_profiles();
        let busy = self.browser.busy;
        let refresh = used.and_then(|id| {
            let label = self.refresh_entry(&id)?;
            Some((self.refreshing(&id), id, label))
        });
        Button::new("browser-menu")
            .debug_selector(|| "browser-menu".to_owned())
            .icon(IconName::Ellipsis)
            .ghost()
            .xsmall()
            .tooltip(tr("Browser menu"))
            .dropdown_menu(move |menu, window, cx| {
                let screens = workbench.clone();
                let appearance = workbench.clone();
                let fitted = shown.is_some_and(|shown| shown.fit_width);
                // Orca marks what is on at the right, and leaves the icons where they are.
                // Orca has it at the top: without logins the browser is of little use.
                let menu = menu
                    .check_side(Side::Right)
                    .item(
                        entry(
                            &workbench,
                            tr("Import browser data…"),
                            Self::import_into_page,
                        )
                        .icon(IconName::Import)
                        .disabled(routed),
                    )
                    .when_some(refresh.clone(), |menu, (busy, id, label)| {
                        menu.item(
                            entry(&workbench, label, move |this, _, cx| {
                                this.refresh_cookies(&id, false, cx);
                            })
                            .icon(IconName::RefreshCw)
                            .disabled(busy),
                        )
                    })
                    .item(
                        entry(&workbench, tr("Find on page"), Self::open_find)
                            .icon(IconName::Search)
                            .action(Box::new(FindInBrowser)),
                    )
                    .separator()
                    // A page without a site, such as an empty one, has none to keep a zoom for.
                    .item(zoom_row(workbench.clone(), shown.is_none()))
                    .item(
                        entry(&workbench, tr("Fit to Width"), move |this, window, cx| {
                            this.browse(Ask::FitWidth(!fitted), window, cx);
                        })
                        .icon(IconName::MoveHorizontal)
                        .checked(fitted)
                        .disabled(shown.is_none()),
                    );
                let menu = profile_menu(menu, &workbench, (&own, &profiles, busy), window, cx);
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

#[derive(Clone)]
struct Listed {
    id: String,
    /// What it is called, and the browser its cookies are of.
    label: String,
}

/// Orca's "Profile" submenu: the profiles, that of the tab marked, and a new one.
fn profile_menu(
    menu: PopupMenu,
    workbench: &WeakEntity<Workbench>,
    (own, profiles, busy): (&str, &[Listed], bool),
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let workbench = workbench.clone();
    let (own, profiles) = (own.to_owned(), profiles.to_vec());
    let icon = Some(Icon::new(IconName::UserRound));
    menu.submenu_with_icon(icon, tr("Profile"), window, cx, move |menu, _, _| {
        let menu = profiles.iter().fold(menu, |menu, listed| {
            let to = listed.id.clone();
            menu.item(
                entry(&workbench, listed.label.clone(), move |this, _, cx| {
                    this.ask_switch_profile(to.clone(), cx);
                })
                .checked(listed.id == own)
                // As Orca while a switch is made.
                .disabled(busy),
            )
        });
        menu.separator().item(
            entry(&workbench, tr("New Profile…"), Workbench::ask_new_profile)
                .icon(IconName::Plus)
                .disabled(busy),
        )
    })
}

/// Orca's one row of the zoom: out, what it is (a press resets it), in, and reset. It stays open while it is pressed.
fn zoom_row(workbench: WeakEntity<Workbench>, fixed: bool) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        let (percent, own) = workbench.upgrade().map_or((100, false), |workbench| {
            let browser = &workbench.read(cx).browser;
            (browser.zoom_percent(), browser.own_zoom.is_some())
        });
        let button = |id: &'static str, tooltip: &'static str, step: Step, off: bool| {
            let workbench = workbench.clone();
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .ghost()
                .xsmall()
                .tooltip(tr(tooltip))
                .disabled(fixed || off)
                .on_click(move |_, window, cx| {
                    // The press is the button's, not the row's, which would close the menu.
                    cx.stop_propagation();
                    let _ = workbench.update(cx, |this, cx| {
                        this.browse(Ask::Zoom(step), window, cx);
                    });
                })
        };
        h_flex()
            .flex_1()
            .justify_between()
            .gap_3()
            .child(tr("Zoom"))
            .child(
                h_flex()
                    .child(
                        button(
                            "browser-zoom-out",
                            "Zoom out",
                            Step::Out,
                            !zoom::can(percent, Step::Out),
                        )
                        .icon(IconName::Minus),
                    )
                    .child(
                        button("browser-zoom-percent", "Reset zoom", Step::Reset, false)
                            .label(format!("{percent}%")),
                    )
                    .child(
                        button(
                            "browser-zoom-in",
                            "Zoom in",
                            Step::In,
                            !zoom::can(percent, Step::In),
                        )
                        .icon(IconName::Plus),
                    )
                    .child(
                        button("browser-zoom-reset", "Reset zoom", Step::Reset, !own)
                            .icon(IconName::RotateCcw),
                    ),
            )
    })
    .icon(IconName::ZoomIn)
    .disabled(fixed)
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
