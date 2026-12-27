//! The saved passwords of the browser, with made-up logins and a keyring that stands in, in a temporary directory.

use std::path::PathBuf;

use super::*;
use crate::browser::passwords::Vaults;
use crate::browser::passwords::vault::tests::vaults;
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
