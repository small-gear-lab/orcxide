//! "Import from your browser", with browser data made up in a temporary directory and a keyring that stands in.

use std::path::PathBuf;

use super::*;
use crate::browser::import::chromium::tests::{PASSWORD, cookie_database};
use crate::browser::import::refresh::{Site, Source, Written, record};
use crate::browser::import::secrets::Bus;
use crate::browser::import::secrets::tests::Keyring;
use crate::browser::import::sources::Places;
use crate::browser::import::sources::tests::scratch;
use gpui_kit::Modifiers;

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let found = cx.debug_bounds(selector);
    let at = found.unwrap_or_else(|| panic!("no {selector}")).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

/// A home with a Chrome that has one cookie and one page of history, and the settings open on the browser.
fn imports<'a>(
    name: &str,
    bus: Bus,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, PathBuf, &'a mut VisualTestContext) {
    let root = scratch(name);
    let places = Places::new(root.join("home"), None);
    let chrome = root.join("home/.config/google-chrome");
    cookie_database(
        &chrome.join("Default"),
        &[(".example.com", "session", "made-up")],
    );
    let history = rusqlite::Connection::open(chrome.join("Default/History")).expect("database");
    history
        .execute_batch(
            "CREATE TABLE urls (url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER,
                 hidden INTEGER DEFAULT 0);
             INSERT INTO urls VALUES ('https://example.com/a', 'A', 3, 13300000000000000, 0)",
        )
        .expect("history");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(super::super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            this.profiles_under(root.join("browser"));
            this.import_from(places, bus);
            let section = super::super::settings::Section::Browser;
            this.open_settings_at(section, window, cx);
        });
    });
    cx.simulate_resize(size(px(1200.), px(3000.)));
    cx.run_until_parked();
    (view, root, cx)
}

#[gpui_kit::test]
fn history_is_brought_over_and_the_keyring_is_not_asked_without_cookies(cx: &mut TestAppContext) {
    let (view, _root, cx) = imports("dialog-history", Bus::None, cx);
    click(cx, "profile-import-0");
    assert!(cx.debug_bounds("browser-import").is_some());
    click(cx, "import-cookies-switch");
    click(cx, "import-submit");
    assert!(cx.debug_bounds("import-history-result").is_some());
    assert!(cx.debug_bounds("import-cookies-result").is_none());
    let found = cx.read_entity(&view, |this, _| this.pages_of_history("example.com/a"));
    assert_eq!(found, 1);
    click(cx, "import-done");
    assert!(cx.debug_bounds("browser-import").is_none());
}

#[gpui_kit::test]
fn cookies_that_cannot_be_decrypted_are_said_and_can_be_retried(cx: &mut TestAppContext) {
    let (_view, root, cx) = imports("import-undecryptable", Bus::None, cx);
    click(cx, "profile-import-0");
    click(cx, "import-history-switch");
    click(cx, "import-submit");
    assert!(cx.debug_bounds("import-cookies-result").is_some());
    assert!(cx.debug_bounds("import-retry").is_some());
    // Nothing was written, so no browser was started.
    assert!(!root.join("browser/default").join("orcxide-source").exists());
}

#[gpui_kit::test]
fn nothing_is_imported_for_no_category_or_no_chosen_site(cx: &mut TestAppContext) {
    let (view, _root, cx) = imports("import-nothing", Bus::None, cx);
    click(cx, "profile-import-0");
    click(cx, "import-sites");
    click(cx, "import-choose-sites");
    assert!(cx.debug_bounds("import-site-0").is_some());
    click(cx, "import-submit");
    assert!(cx.debug_bounds("import-history-result").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("browser-import").is_none());
    cx.read_entity(&view, |this, _| {
        assert!(this.browser.imports.dialog.is_none());
    });
}

#[gpui_kit::test]
fn the_browser_that_is_found_is_named_and_the_file_import_is_offered(cx: &mut TestAppContext) {
    let keyring = Keyring::default().with(&[("application", "chrome")], PASSWORD, false);
    let (bus, _server) = keyring.bus();
    let (_view, _root, cx) = imports("import-offer", bus, cx);
    click(cx, "profile-import-0");
    assert!(cx.debug_bounds("import-source").is_some());
    click(cx, "import-source");
    assert!(cx.debug_bounds("import-option-0").is_some());
    assert!(cx.debug_bounds("import-file").is_some());
    click(cx, "import-cancel");
    assert!(cx.debug_bounds("browser-import").is_none());
}

#[gpui_kit::test]
fn a_sign_in_page_is_offered_the_login_of_another_browser_until_that_is_answered(
    cx: &mut TestAppContext,
) {
    let (view, _root, cx) = imports("import-sign-in", Bus::None, cx);
    let show = |cx: &mut VisualTestContext, url: &'static str| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.show_address_for_test(url, window, cx));
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    };
    show(cx, "https://example.com/login");
    assert!(cx.debug_bounds("sign-in-offer").is_some());
    // Without the key of the other browser nothing comes over, which is said where it was offered.
    click(cx, "sign-in-import");
    assert!(cx.debug_bounds("sign-in-failure").is_some());
    click(cx, "sign-in-not-now");
    assert!(cx.debug_bounds("sign-in-offer").is_none());
    show(cx, "https://example.com/");
    show(cx, "https://example.com/login");
    assert!(cx.debug_bounds("sign-in-offer").is_none(), "answered");
    // A site the other browsers have nothing of is offered nothing.
    show(cx, "https://other.test/login");
    assert!(cx.debug_bounds("sign-in-offer").is_none());
}

#[gpui_kit::test]
fn an_empty_tab_offers_the_import_until_the_hint_is_closed(cx: &mut TestAppContext) {
    let (view, _root, cx) = imports("import-hint", Bus::None, cx);
    let show = |cx: &mut VisualTestContext, url: &'static str| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.show_address_for_test(url, window, cx));
        });
        cx.run_until_parked();
    };
    show(cx, "https://example.com/");
    assert!(cx.debug_bounds("import-hint").is_none());
    show(cx, "about:blank");
    assert!(cx.debug_bounds("import-hint").is_some());
    click(cx, "import-hint");
    assert!(cx.debug_bounds("browser-import").is_some());
    click(cx, "import-cancel");
    click(cx, "import-hint-hide");
    assert!(cx.debug_bounds("import-hint").is_none());
}

#[gpui_kit::test]
fn a_refresh_says_when_what_was_imported_from_is_gone(cx: &mut TestAppContext) {
    let (view, root, cx) = imports("import-refresh", Bus::None, cx);
    assert!(cx.debug_bounds("profile-refresh-0").is_none(), "new");
    let gone = Written {
        source: Source {
            family: "brave".to_owned(),
            directory: "Default".to_owned(),
            name: "Person 1".to_owned(),
        },
        full: true,
        at: 1,
        refreshed: false,
        sites: [("example.com".to_owned(), Site::default())].into(),
    };
    record(&root.join("browser/default"), gone, false).expect("kept");
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    click(cx, "profile-refresh-0");
    assert!(cx.debug_bounds("refresh-notice").is_some());
    // "Choose source…" opens the import dialog of that profile.
    click(cx, "refresh-choose");
    assert!(cx.debug_bounds("browser-import").is_some());
}
