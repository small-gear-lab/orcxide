//! The profiles of the browser in the settings.

use super::*;
use gpui_kit::Modifiers;

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let found = cx.debug_bounds(selector);
    let at = found.unwrap_or_else(|| panic!("no {selector}")).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_profile_is_removed_only_after_it_is_said_what_goes_with_it(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-profile-page-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let profiles = root.join("browser");
    let made = crate::browser::profiles::create(&profiles, &[], "Work").expect("made");
    let kept = profiles.join(&made.id);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(super::super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            this.profiles_under(profiles.clone());
            let section = super::super::settings::Section::Browser;
            this.open_settings_at(section, window, cx);
        });
    });
    cx.simulate_resize(size(px(1200.), px(3000.)));
    cx.run_until_parked();
    // The default one cannot be removed.
    assert!(cx.debug_bounds("profile-remove-0").is_none());
    click(cx, "profile-remove-1");
    assert!(kept.exists());
    let asked = cx.read_entity(&view, |this, _| {
        this.confirmation
            .as_ref()
            .map(|asked| (asked.title.clone(), format!("{:?}", asked.lines)))
    });
    let (title, lines) = asked.expect("asked");
    assert_eq!(title, "Remove profile “Work”?");
    assert!(
        lines.contains("cookies") && lines.contains("logins"),
        "{lines}"
    );
    click(cx, "cancel");
    assert!(kept.exists());
    click(cx, "profile-remove-1");
    click(cx, "profile-remove-confirm");
    assert!(!kept.exists());
    // Clearing cookies asks first too.
    click(cx, "profile-clear");
    let title = cx.read_entity(&view, |this, _| {
        this.confirmation.as_ref().map(|asked| asked.title.clone())
    });
    let wanted = crate::i18n::trf("Clear cookies in {} on this computer?", &["Default"]);
    assert_eq!(title, Some(wanted));
}

#[gpui_kit::test]
fn the_profiles_are_found_by_the_search_of_the_settings_and_google_is_cleared_only_once_agreed(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-profile-sought-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(super::super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            this.profiles_under(root.join("browser"));
            let section = super::super::settings::Section::General;
            this.open_settings_at(section, window, cx);
        });
    });
    cx.simulate_resize(size(px(1200.), px(3000.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("profile-add").is_none());
    cx.simulate_input("cookies");
    cx.run_until_parked();
    assert!(cx.debug_bounds("profile-add").is_some());
    click(cx, "profile-google");
    let title = cx.read_entity(&view, |this, _| {
        this.confirmation.as_ref().map(|asked| asked.title.clone())
    });
    let wanted = crate::i18n::trf("Clear Google cookies from {}?", &["Default"]);
    assert_eq!(title, Some(wanted));
    click(cx, "cancel");
    assert!(!root.join("browser/default").exists(), "untouched");
}
