//! "Import from your browser", with browser data made up in a temporary directory and a keyring that stands in.

use std::path::PathBuf;

use super::*;
use crate::browser::import::chromium::tests::{PASSWORD, cookie_database};
use crate::browser::import::decrypt::seal;
use crate::browser::import::refresh::{Site, Source, Written, record};
use crate::browser::import::secrets::Bus;
use crate::browser::import::secrets::tests::Keyring;
use crate::browser::import::sources::Places;
use crate::browser::import::sources::tests::scratch;
use crate::browser::passwords::chromium::tests::database as login_database;
use crate::browser::passwords::vault::tests::vaults;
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
    assert!(cx.debug_bounds("import-retry-cookies").is_some());
    // Only what failed is tried again, and another import can follow.
    assert!(cx.debug_bounds("import-retry-history").is_none());
    click(cx, "import-retry-cookies");
    assert!(cx.debug_bounds("import-cookies-result").is_some());
    click(cx, "import-more");
    assert!(cx.debug_bounds("import-cookies-result").is_none());
    assert!(cx.debug_bounds("import-submit").is_some());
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

#[gpui_kit::test]
fn saved_passwords_of_a_chromium_browser_are_brought_into_the_vault(cx: &mut TestAppContext) {
    let keyring = Keyring::default().with(&[("application", "chrome")], PASSWORD, false);
    let (bus, _server) = keyring.bus();
    let (view, root, cx) = imports("import-passwords", bus, cx);
    let login = |url, sealed| (url, "marta", sealed, false, 0);
    login_database(
        &root.join("home/.config/google-chrome/Default/Login Data"),
        &[
            login(
                "https://example.com/login",
                seal::cbc("v11", PASSWORD, b"made-up"),
            ),
            login("https://bound.test/", b"v20 sealed".to_vec()),
        ],
    );
    let (vaults, _) = vaults("import-passwords-vault");
    let held = vaults.clone();
    cx.update(|_, cx| view.update(cx, |this, _| this.passwords_in(held)));
    // "From another browser…" of the saved passwords: only those are switched on.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let profile = this.used_profile().expect("a profile");
            this.open_password_import(profile, window, cx);
        });
    });
    cx.run_until_parked();
    click(cx, "import-submit");
    assert!(cx.debug_bounds("import-passwords-result").is_some());
    assert!(cx.debug_bounds("import-cookies-result").is_none());
    assert!(cx.debug_bounds("import-history-result").is_none());
    // One was added and one could not be opened, which is nothing to try again.
    for again in [
        "import-retry-passwords",
        "import-retry-cookies",
        "import-retry-history",
    ] {
        assert!(cx.debug_bounds(again).is_none(), "{again}");
    }
    let (entries, _) = vaults.list("default").expect("listed");
    let said: Vec<_> = entries
        .iter()
        .map(|entry| (&*entry.origin, &*entry.username))
        .collect();
    assert_eq!(said, [("https://example.com", "marta")]);
    let password = vaults.password("default", &entries[0].id);
    assert_eq!(password.expect("opened"), "made-up");
}

#[gpui_kit::test]
fn a_browser_without_saved_passwords_says_so_and_no_key_is_made(cx: &mut TestAppContext) {
    let (view, _root, cx) = imports("import-no-passwords", Bus::None, cx);
    let (vaults, root) = vaults("import-no-passwords-vault");
    let held = vaults.clone();
    cx.update(|_, cx| view.update(cx, |this, _| this.passwords_in(held)));
    click(cx, "profile-import-0");
    click(cx, "import-cookies-switch");
    click(cx, "import-history-switch");
    click(cx, "import-submit");
    assert!(cx.debug_bounds("import-passwords-result").is_some());
    assert!(cx.debug_bounds("import-retry-passwords").is_some());
    assert!(!vaults.has_vault("default") && !root.join("kept").exists());
}

#[gpui_kit::test]
fn the_history_of_a_browser_that_is_not_listed_is_brought_over_from_its_folder(
    cx: &mut TestAppContext,
) {
    let (view, root, cx) = imports("import-folder", Bus::None, cx);
    let profile = root.join("home/other/Profile 1");
    std::fs::create_dir_all(&profile).expect("directory");
    let history = rusqlite::Connection::open(profile.join("History")).expect("database");
    history
        .execute_batch(
            "CREATE TABLE urls (url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER,
                 hidden INTEGER DEFAULT 0);
             INSERT INTO urls VALUES ('https://other.example.com/b', 'B', 1, 13300000000000000, 0)",
        )
        .expect("history");
    click(cx, "profile-import-0");
    let choose = |cx: &mut VisualTestContext, folder: PathBuf| {
        cx.update(|_, cx| view.update(cx, |this, cx| this.import_from_folder(&folder, cx)));
        cx.run_until_parked();
    };
    // A folder without a profile is not taken.
    choose(cx, root.join("home/nothing"));
    assert!(cx.debug_bounds("import-path-problem").is_some());
    click(cx, "import-submit");
    assert!(cx.debug_bounds("import-cookies-result").is_some());
    click(cx, "import-more");
    // A path that is pasted into the field is used at once.
    let paste = |cx: &mut VisualTestContext, text: String| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
        click(cx, "import-path");
        cx.simulate_keystrokes("ctrl-a ctrl-v");
        cx.run_until_parked();
    };
    paste(cx, "chrome://version".to_owned());
    assert!(cx.debug_bounds("import-path-problem").is_some());
    assert!(cx.debug_bounds("import-pages").is_none());
    paste(cx, root.join("home/other").display().to_string());
    assert!(cx.debug_bounds("import-path-problem").is_none());
    assert!(cx.debug_bounds("import-pages").is_some());
    click(cx, "import-submit");
    assert!(cx.debug_bounds("import-history-result").is_some());
    assert!(cx.debug_bounds("import-cookies-result").is_none());
    assert!(cx.debug_bounds("import-passwords-result").is_none());
}

#[gpui_kit::test]
fn cookies_an_agent_asks_for_are_read_only_after_a_yes(cx: &mut TestAppContext) {
    use crate::browser::import::asked::{self, Request, Wanted};

    let (view, root, cx) = imports("import-asked", Bus::None, cx);
    let store = crate::automations::Store::new(root.join("store"));
    let held = store.clone();
    cx.update(|_, cx| view.update(cx, |this, _| this.bots.automations = Some(held)));
    let request = |id: &str| Request {
        id: id.to_owned(),
        wanted: Wanted::Import {
            family: "chrome".to_owned(),
            directory: None,
            sites: vec!["nothing.test".to_owned()],
        },
        profile: None,
        at: jiff::Timestamp::now().as_second(),
        answer: None,
    };
    let look = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.answer_cookie_requests(window, cx));
        });
        cx.run_until_parked();
    };
    let asked_for = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            this.confirmation.as_ref().map(|c| c.title.clone())
        })
    };
    // Turned away: nothing is read, and the command is told.
    asked::ask(&store, request("no")).expect("asked");
    look(cx);
    assert_eq!(
        asked_for(cx).as_deref(),
        Some(crate::i18n::trf("An agent wants your {} sign-in", &["nothing.test"]).as_str())
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    look(cx);
    let answer = asked::answered(&store, "no").expect("answered");
    assert!(!answer.done, "{answer:?}");
    // Allowed: the source is read for the sites that were named, and it has none of this one.
    asked::ask(&store, request("yes")).expect("asked");
    look(cx);
    click(cx, "allow-cookies");
    look(cx);
    let answer = asked::answered(&store, "yes").expect("answered");
    assert!(answer.said.contains("nothing.test"), "{answer:?}");
    // A command that gave up takes its question along.
    asked::ask(&store, request("gone")).expect("asked");
    look(cx);
    assert!(asked_for(cx).is_some());
    asked::forget(&store, "gone");
    look(cx);
    assert_eq!(asked_for(cx), None);
}

#[gpui_kit::test]
fn a_refresh_over_changed_sites_says_what_is_overwritten(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    use crate::browser::import::asked::{self, Request, Wanted};
    use crate::browser::import::refresh::{self, Site, Source, Written};

    let (view, root, cx) = imports("import-asked-refresh", Bus::None, cx);
    let store = crate::automations::Store::new(root.join("store"));
    let held = store.clone();
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.bots.automations = Some(held);
            let profile = this.used_profile().expect("a profile");
            let target = this.import_target(&profile.id).expect("its folder");
            std::fs::create_dir_all(&target).expect("folder");
            let site = Site {
                imported_at: 1,
                cookies: Vec::new(),
            };
            let written = Written {
                source: Source {
                    family: "chrome".to_owned(),
                    directory: "Default".to_owned(),
                    name: "Default".to_owned(),
                },
                full: false,
                at: 1,
                refreshed: false,
                sites: BTreeMap::from([("example.com".to_owned(), site)]),
            };
            refresh::record(&target, written, false).expect("recorded");
        });
    });
    for (include_changed, warned) in [(false, false), (true, true)] {
        let id = format!("refresh-{include_changed}");
        let request = Request {
            id: id.clone(),
            wanted: Wanted::Refresh { include_changed },
            profile: None,
            at: jiff::Timestamp::now().as_second(),
            answer: None,
        };
        asked::ask(&store, request).expect("asked");
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.answer_cookie_requests(window, cx));
        });
        cx.run_until_parked();
        let lines = cx.read_entity(&view, |this, _| {
            let shown = this.confirmation.as_ref().expect("a question");
            format!("{:?}", shown.lines)
        });
        assert_eq!(lines.contains("Warning"), warned, "{lines}");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.answer_cookie_requests(window, cx));
        });
        assert!(!asked::answered(&store, &id).expect("answered").done);
    }
}

#[gpui_kit::test]
fn an_exported_file_is_looked_at_and_brought_in(cx: &mut TestAppContext) {
    let (view, root, cx) = imports("import-exported", Bus::None, cx);
    let (vaults, _) = vaults("import-exported-vault");
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.settings.passwords.vaults = vaults.clone();
        });
    });
    click(cx, "profile-import-0");
    let take = |cx: &mut VisualTestContext, name: &str, text: &str| {
        let file = root.join(name);
        std::fs::write(&file, text).expect("written");
        cx.update(|_, cx| view.update(cx, |this, cx| this.import_export(&file, cx)));
        cx.run_until_parked();
        file
    };
    take(cx, "notes.txt", "x");
    assert!(cx.debug_bounds("import-file-problem").is_some());
    // A file of passwords becomes the source, with only what it holds.
    take(
        cx,
        "logins.csv",
        "url,username,password\nhttps://example.com,me,made-up\n",
    );
    assert!(cx.debug_bounds("import-file-problem").is_none());
    assert!(cx.debug_bounds("import-from-file").is_some());
    assert!(cx.debug_bounds("import-file-note").is_some());
    assert!(cx.debug_bounds("import-cookies").is_none());
    assert!(cx.debug_bounds("import-history").is_none());
    click(cx, "import-submit");
    assert!(cx.debug_bounds("import-passwords-result").is_some());
    assert!(cx.debug_bounds("import-file-note").is_some());
    let (saved, _) = vaults.list("default").expect("list");
    assert_eq!(saved.len(), 1);
    // A file that changed since it was looked at is not read.
    click(cx, "import-more");
    let file = take(
        cx,
        "more.csv",
        "url,username,password\nhttps://example.org,me,made-up\n",
    );
    std::fs::write(&file, "url,username,password\nhttps://other.test,me,x\n").expect("changed");
    click(cx, "import-submit");
    assert!(cx.debug_bounds("import-retry-passwords").is_some());
    assert_eq!(vaults.list("default").expect("list").0.len(), 1);
}

#[gpui_kit::test]
fn a_browser_that_lacks_passwords_takes_them_from_a_file(cx: &mut TestAppContext) {
    let (view, root, cx) = imports("import-add-export", Bus::None, cx);
    let profile = root.join("folder");
    std::fs::create_dir_all(&profile).expect("directory");
    rusqlite::Connection::open(profile.join("History"))
        .expect("database")
        .execute_batch(
            "CREATE TABLE urls (url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER,
                 hidden INTEGER DEFAULT 0)",
        )
        .expect("history");
    click(cx, "profile-import-0");
    assert!(cx.debug_bounds("import-needs-export").is_none());
    cx.update(|_, cx| view.update(cx, |this, cx| this.import_from_folder(&profile, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("import-needs-export").is_some());
    let file = root.join("logins.csv");
    std::fs::write(
        &file,
        "url,username,password\nhttps://example.com,me,made-up\n",
    )
    .expect("written");
    cx.update(|_, cx| view.update(cx, |this, cx| this.import_export(&file, cx)));
    cx.run_until_parked();
    // The folder stays the source, and its history is still brought.
    assert!(cx.debug_bounds("import-from-file").is_none());
    assert!(cx.debug_bounds("import-history").is_some());
    assert!(cx.debug_bounds("import-file-note").is_some());
}

#[gpui_kit::test]
fn an_unpacked_extension_is_loaded_turned_off_and_removed_after_a_question(
    cx: &mut TestAppContext,
) {
    let (view, root, cx) = imports("extensions-card", Bus::None, cx);
    assert!(cx.debug_bounds("extensions").is_some());
    let folder = root.join("made-extension");
    std::fs::create_dir_all(&folder).expect("directory");
    std::fs::write(
        folder.join("manifest.json"),
        r#"{"manifest_version": 3, "name": "Made up", "version": "1"}"#,
    )
    .expect("manifest");
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.load_unpacked_extension("default", &folder, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("extension-0").is_some());
    click(cx, "extension-switch-0");
    let profile = root.join("browser/default");
    let listed = crate::browser::extensions::list(&profile);
    assert!(!listed[0].enabled);
    // Removing asks first, naming the extension, and Cancel keeps it.
    click(cx, "extension-remove-0");
    cx.read_entity(&view, |this, _| {
        let asked = this.confirmation.as_ref().expect("asked");
        assert!(asked.title.contains("Made up"));
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(crate::browser::extensions::list(&profile).len(), 1);
    click(cx, "extension-remove-0");
    click(cx, "extension-remove-confirm");
    assert_eq!(crate::browser::extensions::list(&profile), []);
    assert!(folder.join("manifest.json").is_file());
}

#[gpui_kit::test]
fn extensions_of_the_other_browser_are_listed_and_added_only_after_a_yes(cx: &mut TestAppContext) {
    let (view, root, cx) = imports("extensions-import", Bus::None, cx);
    let ids = ["a".repeat(32), "b".repeat(32)];
    let source = root.join("home/.config/google-chrome");
    crate::browser::import::extensions::tests::profile_with(
        &source.join("Default"),
        &[(&ids[0], "Blocker"), (&ids[1], "Reader")],
    );
    click(cx, "profile-import-0");
    cx.run_until_parked();
    click(cx, "import-extensions-count");
    assert!(cx.debug_bounds("import-extension-1").is_some());
    click(cx, "import-extension-1");
    cx.read_entity(&view, |this, _| {
        let dialog = this.browser.imports.dialog.as_ref().expect("dialog");
        let ticked = dialog.extensions.ticked("Default");
        assert_eq!(ticked.len(), 1);
        assert_eq!(ticked[0].name, "Blocker");
    });
    // As after a download: nothing is added until it is said yes to.
    let target = root.join("browser/default");
    let ask = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.ask_about_extensions(vec![crate::browser::extensions::store::tests::staged(
                    &target, &ids[0], "Blocker",
                )]);
                cx.notify();
            });
        });
        cx.run_until_parked();
    };
    ask(&view, cx);
    assert!(cx.debug_bounds("import-asked-0").is_some());
    click(cx, "import-decline");
    assert_eq!(crate::browser::extensions::list(&target), []);
    assert!(cx.debug_bounds("import-extensions-result").is_some());
    ask(&view, cx);
    click(cx, "import-approve");
    assert_eq!(crate::browser::extensions::list(&target).len(), 1);
}
