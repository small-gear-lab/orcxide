//! The saved passwords of the browser, with made-up logins and a keyring that stands in, in a temporary directory.

use std::path::PathBuf;

use super::*;
use crate::browser::passwords::Vaults;
use crate::browser::passwords::login::{Capture, Form, FormKind, Outcome, Succeeded};
use crate::browser::passwords::vault::tests::vaults;
use crate::browser::passwords::watcher::{Event, Field, Rect, Role};
use gpui_kit::Modifiers;

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let found = cx.debug_bounds(selector);
    let at = found.unwrap_or_else(|| panic!("no {selector}")).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

/// The settings open on the browser, with the vaults of a temporary directory.
fn page<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workbench>,
    Vaults,
    PathBuf,
    &'a mut VisualTestContext,
) {
    let (vaults, root) = vaults(name);
    let (view, cx) = workbench(cx);
    let held = vaults.clone();
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(super::super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            this.profiles_under(root.join("browser"));
            this.passwords_in(held);
            let section = super::super::settings::Section::Browser;
            this.open_settings_at(section, window, cx);
        });
    });
    cx.simulate_resize(size(px(1200.), px(4000.)));
    cx.run_until_parked();
    (view, vaults, root, cx)
}

#[gpui_kit::test]
fn a_login_is_typed_listed_edited_and_deleted_once_agreed(cx: &mut TestAppContext) {
    let (view, vaults, _root, cx) = page("passwords-page", cx);
    assert!(cx.debug_bounds("passwords-empty").is_some());
    click(cx, "passwords-add");
    assert!(cx.debug_bounds("password-form").is_some());
    click(cx, "password-save");
    assert!(cx.debug_bounds("password-error").is_some(), "no site yet");
    for (field, typed) in [
        ("password-site", "example.com"),
        ("password-username", "marta"),
        ("password-value", "made-up-password"),
    ] {
        click(cx, field);
        cx.simulate_input(typed);
    }
    click(cx, "password-save");
    assert!(cx.debug_bounds("password-form").is_none());
    let entries = vaults.list("default").expect("listed").0;
    assert_eq!(entries[0].origin, "https://example.com");
    assert_eq!(entries[0].username, "marta");
    assert_eq!(
        vaults.password("default", &entries[0].id).as_deref(),
        Ok("made-up-password")
    );
    // Copying puts it on the clipboard, which is emptied later unless something else was copied.
    click(cx, "password-copy-0");
    let held = |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(held(cx).as_deref(), Some("made-up-password"));
    cx.executor().advance_clock(Duration::from_secs(121));
    cx.run_until_parked();
    assert_eq!(held(cx).unwrap_or_default(), "");
    // Deleting says what goes.
    click(cx, "password-delete-0");
    let lines = cx.read_entity(&view, |this, _| {
        this.confirmation
            .as_ref()
            .map(|asked| format!("{:?}", asked.lines))
    });
    let lines = lines.expect("asked");
    assert!(
        lines.contains("example.com") && lines.contains("marta"),
        "{lines}"
    );
    click(cx, "cancel");
    assert_eq!(vaults.list("default").expect("listed").0.len(), 1);
    click(cx, "password-delete-0");
    click(cx, "password-delete-confirm");
    assert_eq!(vaults.list("default").expect("listed").0, []);
    assert!(cx.debug_bounds("passwords-empty").is_some());
}

#[gpui_kit::test]
fn a_csv_file_is_imported_and_all_of_it_deleted_only_once_agreed(cx: &mut TestAppContext) {
    let (view, vaults, root, cx) = page("passwords-csv", cx);
    let file = root.join("made-up.csv");
    std::fs::write(
        &file,
        "url,username,password\nhttps://a.test,a,one\nhttps://b.test,b,two\nnot-a-site,c,three\n",
    )
    .expect("file");
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.import_password_file("default".to_owned(), file, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("passwords-said").is_some());
    assert_eq!(vaults.list("default").expect("listed").0.len(), 2);
    click(cx, "passwords-delete-all");
    click(cx, "cancel");
    assert!(vaults.has_vault("default"));
    click(cx, "passwords-delete-all");
    click(cx, "passwords-delete-all-confirm");
    assert!(!vaults.has_vault("default"));
}

#[gpui_kit::test]
fn a_profile_takes_its_passwords_with_it_and_says_so(cx: &mut TestAppContext) {
    let (view, vaults, root, cx) = page("passwords-profile", cx);
    let profiles = root.join("browser");
    let made = crate::browser::profiles::create(&profiles, &[], "Work").expect("made");
    vaults
        .add(&made.id, "https://a.test", "a", "made-up")
        .expect("saved");
    cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    click(cx, "profile-remove-1");
    let lines = cx.read_entity(&view, |this, _| {
        this.confirmation
            .as_ref()
            .map(|asked| format!("{:?}", asked.lines))
    });
    assert!(lines.expect("asked").contains("saved passwords"));
    click(cx, "profile-remove-confirm");
    assert!(!vaults.has_vault(&made.id));
}

#[gpui_kit::test]
fn a_keyring_that_does_not_answer_is_said_and_nothing_can_be_added(cx: &mut TestAppContext) {
    let (view, _vaults, root, cx) = page("passwords-locked", cx);
    std::fs::write(root.join("locked"), "").expect("locked");
    // A new window on the same directory has not read the key.
    let locked = Vaults::new(
        Some(root.join("vaults")),
        crate::browser::passwords::key::tests::stand_in(&root),
    );
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.passwords_in(locked);
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("passwords-off").is_some());
    click(cx, "passwords-add");
    assert!(cx.debug_bounds("password-form").is_none());
}

fn login(username: &str, password: &str) -> Event {
    Event::Login(Outcome::Succeeded(Box::new(Succeeded {
        origin: "https://example.com".to_owned(),
        capture: Capture {
            form: Form {
                signature: "f".to_owned(),
                kind: FormKind::Login,
                username_field_name: None,
                password_field_name: None,
                action: None,
            },
            username: Some(username.to_owned()),
            password: Some(password.to_owned()),
            new_password: None,
        },
        username: Some(username.to_owned()),
    })))
}

fn field(role: Role) -> Event {
    Event::Focused(Box::new(Field {
        document: "d".to_owned(),
        origin: "https://example.com".to_owned(),
        token: "t".to_owned(),
        role,
        rect: Rect {
            x: 0.,
            y: 0.,
            width: 100.,
            height: 20.,
        },
        viewport_width: 800.,
    }))
}

fn hear(cx: &mut VisualTestContext, view: &Entity<Workbench>, event: Event) {
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.hear_of_passwords(event, window, cx));
    });
    cx.run_until_parked();
}

fn answer(cx: &mut VisualTestContext, view: &Entity<Workbench>, save: Option<bool>) {
    cx.update(|_, cx| view.update(cx, |this, cx| this.answer_password_offer(save, cx)));
    cx.run_until_parked();
}

fn offered(cx: &VisualTestContext, view: &Entity<Workbench>) -> Option<(bool, String)> {
    cx.read_entity(view, Workbench::password_offered)
}

#[gpui_kit::test]
fn a_login_that_worked_is_offered_saved_updated_or_never_asked_again(cx: &mut TestAppContext) {
    let (view, vaults, _root, cx) = page("passwords-offer", cx);
    let password = |id: &str| vaults.password("default", id).expect("there");
    hear(cx, &view, login("marta", "first"));
    assert_eq!(offered(cx, &view), Some((false, "marta".to_owned())));
    assert!(!vaults.has_vault("default"), "nothing is saved unasked");
    answer(cx, &view, Some(true));
    let id = vaults.list("default").expect("listed").0[0].id.clone();
    assert_eq!(password(&id), "first");
    // The same login is not asked about.
    hear(cx, &view, login("marta", "first"));
    assert_eq!(offered(cx, &view), None);
    hear(cx, &view, login("marta", "second"));
    assert_eq!(offered(cx, &view), Some((true, "marta".to_owned())));
    answer(cx, &view, None);
    assert_eq!(password(&id), "first", "Not now keeps what is saved");
    hear(cx, &view, login("marta", "second"));
    answer(cx, &view, Some(true));
    assert_eq!(password(&id), "second");
    // An offer goes by itself after five minutes, or when its login turns out to have failed.
    hear(cx, &view, login("iida", "x"));
    cx.executor().advance_clock(Duration::from_secs(301));
    cx.run_until_parked();
    assert_eq!(offered(cx, &view), None);
    hear(cx, &view, login("iida", "x"));
    hear(cx, &view, Event::Login(Outcome::Retracted));
    assert_eq!(offered(cx, &view), None);
    hear(cx, &view, login("iida", "x"));
    answer(cx, &view, Some(false));
    hear(cx, &view, login("iida", "x"));
    assert_eq!(offered(cx, &view), None);
    assert_eq!(
        vaults.list("default").expect("listed").1,
        ["https://example.com"]
    );
}

#[gpui_kit::test]
fn a_sign_in_field_lists_the_saved_logins_and_the_keys_go_into_the_list_by_down(
    cx: &mut TestAppContext,
) {
    let (view, vaults, _root, cx) = page("passwords-picker", cx);
    let listed =
        |cx: &mut VisualTestContext| cx.read_entity(&view, |this, _| this.password_list_shown());
    let key = |cx: &mut VisualTestContext, key: &'static str| {
        cx.update(|_, cx| view.update(cx, |this, cx| this.key_for_passwords(key, cx)))
    };
    hear(cx, &view, field(Role::Password));
    assert_eq!(listed(cx), None, "nothing is saved");
    for name in ["a", "b"] {
        vaults
            .add("default", "https://example.com", name, "made-up")
            .expect("saved");
    }
    vaults
        .add("default", "https://other.test", "c", "made-up")
        .expect("saved");
    hear(cx, &view, field(Role::NewPassword));
    assert_eq!(listed(cx), None, "a new password is not a saved one");
    hear(cx, &view, field(Role::Username));
    let (mut names, selected) = listed(cx).expect("shown");
    names.sort();
    assert_eq!(
        (names, selected),
        (vec!["a".to_owned(), "b".to_owned()], None)
    );
    // Enter is the page's until Down was pressed.
    assert!(!key(cx, "enter"));
    assert!(key(cx, "down"));
    assert_eq!(listed(cx).expect("shown").1, Some(0));
    assert!(!key(cx, "escape"));
    assert_eq!(listed(cx), None);
    hear(cx, &view, field(Role::Password));
    hear(cx, &view, Event::Blurred("t".to_owned()));
    assert_eq!(listed(cx), None);
}
