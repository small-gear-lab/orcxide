use gpui_kit::TestAppContext;
use orcxide_core::{Agy, SecretTools};

use super::{asked, press, workbench};
use crate::workbench::settings::Section;

#[gpui_kit::test]
fn the_accounts_of_antigravity_are_saved_switched_and_removed_after_asking(
    cx: &mut TestAppContext,
) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-agy-window-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let folder = root.join("home/.gemini/antigravity-cli");
    std::fs::create_dir_all(&folder).expect("folder");
    // A keyring of files, as `secret-tool` is asked.
    let tool = root.join("secret-tool");
    crate::stand_in::write(
        &tool,
        "#!/bin/sh\nroot=$(dirname \"$0\")/kept\nmkdir -p \"$root\"\nverb=$1\nshift\n\
         case $1 in --label=*) shift;; esac\nkey=$(printf '%s_' \"$@\")\ncase $verb in\n\
         store) cat > \"$root/$key\";;\nlookup) [ -f \"$root/$key\" ] || exit 1; cat \"$root/$key\";;\n\
         clear) rm -f \"$root/$key\";;\nesac\n",
    );
    let token = folder.join("antigravity-oauth-token");
    let login = |name: &str| {
        format!(
            r#"{{"auth_method":"consumer","id_token_email":"{name}@example.com","token":{{"access_token":"a-{name}","refresh_token":"r-{name}"}}}}"#
        )
    };
    view.update(cx, |this, _| {
        this.settings.accounts.agy.of = Some(Agy {
            home: root.join("home"),
            vault: root.join("accounts.json"),
            tools: SecretTools {
                secret_tool: tool.clone(),
                ..SecretTools::default()
            },
            unified_allowed: true,
            file_store: true,
        });
    });
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(crate::workbench::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            this.open_settings_at(Section::Accounts, window, cx);
        });
    });
    // Below the cards of the other agents.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1400.), gpui_kit::px(3000.)));
    let wait = |cx: &mut gpui_kit::VisualTestContext, wanted: &dyn Fn() -> bool| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !wanted() {
            cx.run_until_parked();
            assert!(std::time::Instant::now() < until, "did not happen");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cx.run_until_parked();
    };
    let vault = || std::fs::read_to_string(root.join("accounts.json")).unwrap_or_default();
    wait(cx, &|| true);
    std::fs::write(&token, login("one")).expect("login");
    press("agy-save", cx);
    wait(cx, &|| vault().contains("one@"));
    std::fs::write(&token, login("two")).expect("login");
    press("agy-save", cx);
    wait(cx, &|| vault().contains("two@"));
    press("agy-account-0", cx);
    let signed_in = || std::fs::read_to_string(&token).unwrap_or_default();
    wait(cx, &|| signed_in().contains("a-one"));
    press("agy-remove-1", cx);
    let said = asked(&view, cx).expect("asked first");
    assert!(said.contains("two@example.com"), "{said}");
    assert!(vault().contains("two@"));
    press("account-remove-confirm", cx);
    wait(cx, &|| !vault().contains("two@"));
    let _ = std::fs::remove_dir_all(&root);
}
