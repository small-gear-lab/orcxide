use std::os::unix::fs::PermissionsExt as _;

use super::*;

/// A keyring of files in `root`, asked as `secret-tool` is.
const TOOL: &str = r#"#!/bin/sh
root=$(dirname "$0")/kept
mkdir -p "$root"
verb=$1
shift
case $1 in --label=*) shift;; esac
key=$(printf '%s_' "$@")
case $verb in
  store) cat > "$root/$key";;
  lookup) [ -f "$root/$key" ] || exit 1; cat "$root/$key";;
  clear) rm -f "$root/$key";;
esac
"#;

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-agy-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("folder");
        let tool = root.join("secret-tool");
        fs::write(&tool, TOOL).expect("tool");
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).expect("mode");
        Self(root)
    }

    fn agy(&self, file_store: bool) -> Agy {
        Agy {
            home: self.0.join("home"),
            vault: self.0.join("data/accounts.json"),
            tools: SecretTools {
                secret_tool: self.0.join("secret-tool"),
                ..SecretTools::default()
            },
            unified_allowed: true,
            file_store,
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn login(subject: &str, access: &str, unified: bool) -> String {
    let claims = format!(
        r#"{{"iss":"accounts.google.com","sub":"{subject}","email":"{subject}@example.com","email_verified":true}}"#
    );
    let jwt = format!("a.{}.c", URL_SAFE_NO_PAD.encode(claims));
    format!(
        r#"{{"auth_method":"consumer","unified":{unified},"id_token":"{jwt}","token":{{"access_token":"{access}","refresh_token":"r-{subject}"}}}}"#
    )
}

fn switches_between_two(name: &str, file_store: bool) {
    let home = Home::new(name);
    let agy = home.agy(file_store);
    // As `agy` signs in: in its file, or in its item of the keyring.
    let signs_in = |unified: bool, contents: &str| {
        if file_store {
            write_private(&agy.file(unified), contents).expect("file");
        } else {
            let account = Agy::slot_account(unified);
            let store = ["store", "service", "gemini", "username", account];
            agy.keyring(&store, Some(contents)).expect("keyring");
        }
    };
    assert!(agy.save_current().is_err());
    signs_in(false, &login("one", "first", false));
    let state = agy.save_current().expect("saved");
    let one = state.accounts[0].id.clone();
    assert_eq!(state.active.as_ref(), Some(&one));
    assert_eq!(state.accounts[0].email.as_deref(), Some("one@example.com"));
    // Another sign-in, not saved yet: a switch keeps it.
    signs_in(false, &login("two", "second", false));
    let state = agy.select(&one).expect("switched");
    assert_eq!(state.accounts.len(), 2);
    assert_eq!(state.active.as_ref(), Some(&one));
    let two = state.accounts[1].id.clone();
    // What `agy` renewed is what the account is switched back to with.
    signs_in(false, &login("one", "renewed", false));
    agy.select(&two).expect("switched");
    assert!(
        agy.current()
            .expect("read")
            .expect("some")
            .contents
            .contains("second")
    );
    agy.select(&one).expect("switched");
    assert!(
        agy.current()
            .expect("read")
            .expect("some")
            .contents
            .contains("renewed")
    );
    assert!(agy.remove(&one).is_err(), "the one in use stays");
    let state = agy.remove(&two).expect("removed");
    assert_eq!(state.accounts.len(), 1);
    // A sign-in of the unified kind moves the flag, and back.
    signs_in(true, &login("three", "third", true));
    write_private(&agy.flag(file_store), "").expect("flag");
    let three = agy.save_current().expect("saved").active.expect("active");
    agy.select(&one).expect("switched");
    assert!(!agy.flag(file_store).exists());
    agy.select(&three).expect("switched");
    assert!(agy.flag(file_store).exists());
    let kept = fs::read_to_string(&agy.vault).expect("vault");
    assert!(!kept.contains("third") && !kept.contains("r-"), "{kept}");
}

#[test]
fn the_keyring_is_switched_between_saved_accounts() {
    switches_between_two("keyring", false);
}

#[test]
fn the_file_of_agy_is_switched_where_it_keeps_files() {
    switches_between_two("files", true);
}

#[test]
fn what_go_keyring_encoded_is_read() {
    assert_eq!(decode("go-keyring-base64:aGk="), "hi");
    assert_eq!(decode("go-keyring-encoded:6869\n"), "hi");
    assert_eq!(decode("{}"), "{}");
}
