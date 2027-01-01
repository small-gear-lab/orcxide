//! `orcxide browser tab profile ...`: the profiles of the browser, and which of them a tab is in.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a: `src/cli/specs/browser-tab-profile.ts`,
//! `src/cli/browser/browser-profile.ts`, `src/cli/browser/browser-format.ts` and
//! `src/main/runtime/browser/commands/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use toml_edit::{DocumentMut, Item, Table};

use super::super::{Call, Failure, Reply, SPEC, Spec, confirmed};
use super::{
    chosen, failed, in_workspace, keep_front, new_tab, reply, running, tell_window, text_of,
    workspace,
};
use crate::browser::passwords::Vaults;
use crate::browser::profiles::{self, DEFAULT, Profile};
use crate::browser::{Session, owner, profile_directory, profile_roots, session, tabs};
use crate::config::Config;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "browser tab profile list",
        summary: "List browser session profiles available to browser tabs",
        usage: "browser tab profile list [--json]",
        run: list,
        ..SPEC
    },
    Spec {
        path: "browser tab profile create",
        summary: "Create a browser session profile for browser tabs",
        usage: "browser tab profile create --label <name> [--scope <isolated|imported>] [--json]",
        flags: "label scope",
        run: create,
        ..SPEC
    },
    Spec {
        path: "browser tab profile delete",
        summary: "Delete a browser session profile used by browser tabs",
        usage: "browser tab profile delete --profile <id> --force [--json]",
        flags: "profile force",
        switches: "force",
        notes: &[
            "Its cookies, logins, history, storage and saved passwords are lost, so it is refused without --force.",
        ],
        run: delete,
        ..SPEC
    },
    Spec {
        path: "browser tab profile set-default",
        summary: "Set the default browser profile for new tabs",
        usage: "browser tab profile set-default --profile <id> [--json]",
        flags: "profile",
        run: set_default,
        ..SPEC
    },
    Spec {
        path: "browser tab profile set",
        summary: "Switch a browser tab to a different browser profile",
        usage: "browser tab profile set (--page <id> | --worktree <selector>) --profile <id> [--force] [--json]",
        flags: "profile page worktree force",
        switches: "force",
        notes: &[
            "The page is opened anew in the other profile: its history and what was typed in it are lost, so it is refused without --force.",
        ],
        run: set,
        ..SPEC
    },
    Spec {
        path: "browser tab profile show",
        summary: "Show the browser profile bound to a tab",
        usage: "browser tab profile show --page <id> [--worktree <selector>] [--json]",
        flags: "page worktree",
        run: show,
        ..SPEC
    },
    Spec {
        path: "browser tab profile use-default",
        summary: "Switch a browser tab back to the default browser profile",
        usage: "browser tab profile use-default --page <id> [--worktree <selector>] [--force] [--json]",
        flags: "page worktree force",
        switches: "force",
        notes: &[
            "The page is opened anew in that profile: its history and what was typed in it are lost, so it is refused without --force.",
        ],
        run: use_default,
        ..SPEC
    },
    Spec {
        path: "browser tab profile clone",
        summary: "Clone a browser tab into a different browser profile",
        usage: "browser tab profile clone --profile <id> [--page <id>] [--worktree <selector>] [--json]",
        flags: "profile page worktree",
        run: clone,
        ..SPEC
    },
];

/// Whether there is a profile `id`, as `--browser-profile` of `repo set` names one.
pub fn known(id: &str) -> Result<(), Failure> {
    Kept::read()?.find(id).map(drop)
}

/// Where the profiles are, and the browser program of the settings.
struct Kept {
    root: PathBuf,
    old: Vec<PathBuf>,
    program: Option<String>,
    /// The profile of new tabs.
    default: String,
}

impl Kept {
    fn read() -> Result<Self, Failure> {
        let config = Config::load().map_err(failed)?.browser;
        let (root, old) = profile_roots(config.program.as_deref()).map_err(failed)?;
        Ok(Self {
            root,
            old,
            program: config.program,
            default: config.profile.unwrap_or_else(|| DEFAULT.to_owned()),
        })
    }

    fn list(&self) -> Vec<Profile> {
        profiles::list(&self.root, &self.old)
    }

    fn find(&self, id: &str) -> Result<Profile, Failure> {
        let found = self.list().into_iter().find(|profile| profile.id == id);
        found.ok_or_else(|| {
            Failure::new(
                "invalid_argument",
                format!("Browser profile {id} was not found"),
            )
            .next("Run `orcxide browser tab profile list`.")
        })
    }
}

/// What the profile `id` is called.
pub(super) fn label_of(id: &str) -> Option<String> {
    let kept = Kept::read().ok()?;
    kept.list()
        .into_iter()
        .find(|profile| profile.id == id)
        .map(|profile| profile.label)
}

/// The directory of the profile `id`, which there must be.
pub(super) fn directory_of(id: &str) -> Result<(PathBuf, Option<String>), Failure> {
    let kept = Kept::read()?;
    kept.find(id)?;
    let directory = profile_directory(Some(id), kept.program.as_deref()).map_err(failed)?;
    owner::held_by_command_line(&directory).map_err(failed)?;
    crate::browser::mark_driven(&directory);
    Ok((directory, kept.program))
}

/// The scope of Orca: the default one, one whose cookies were imported or that was made for that, or one of its own.
fn scope(kept: &Kept, id: &str) -> &'static str {
    if id == DEFAULT {
        "default"
    } else if profiles::source(&kept.root, id).is_some() || profiles::is_imported(&kept.root, id) {
        "imported"
    } else {
        "isolated"
    }
}

/// The browser that cookies came from, of what is noted as "Chromium (Work)".
fn family(source: &str) -> String {
    let name = source.split_once(" (").map_or(source, |(name, _)| name);
    name.to_lowercase()
}

fn list(_: &Call) -> Result<Reply, Failure> {
    let kept = Kept::read()?;
    let mut text = String::new();
    let mut found = Vec::new();
    for profile in kept.list() {
        let marker = if profile.id == kept.default {
            "* "
        } else {
            "  "
        };
        let scope = scope(&kept, &profile.id);
        let source = profiles::source(&kept.root, &profile.id).map(|source| family(&source));
        let _ = writeln!(
            text,
            "{marker}{}  {}  {scope}  source:{}",
            profile.id,
            profile.label,
            source.as_deref().unwrap_or("none")
        );
        found.push(json!({
            "id": profile.id,
            "label": profile.label,
            "scope": scope,
            "source": source.map(|family| json!({ "browserFamily": family })),
        }));
    }
    Ok(reply(
        json!({ "profiles": found, "defaultProfileId": kept.default }),
        text.trim_end(),
    ))
}

fn create(call: &Call) -> Result<Reply, Failure> {
    let label = call.required("label")?;
    let imported = match call.allowing_empty("scope") {
        None if !call.has("scope") => false,
        Some("isolated") => false,
        Some("imported") => true,
        _ => {
            return Err(Failure::argument(
                "--scope must be \"isolated\" or \"imported\"",
            ));
        }
    };
    let kept = Kept::read()?;
    let profile = profiles::create(&kept.root, &kept.old, label).map_err(failed)?;
    if imported {
        profiles::mark_imported(&kept.root, &profile.id).map_err(failed)?;
    }
    let scope = if imported { "imported" } else { "isolated" };
    Ok(reply(
        json!({ "profile": { "id": profile.id, "label": profile.label, "scope": scope } }),
        format!("Created profile {} ({})", profile.id, profile.label),
    ))
}

fn delete(call: &Call) -> Result<Reply, Failure> {
    let id = call.required("profile")?;
    let kept = Kept::read()?;
    let found = kept.list().into_iter().find(|profile| profile.id == id);
    let Some(profile) = found.filter(|profile| profile.id != DEFAULT) else {
        return Err(failed(format!("Profile {id} was not deleted")));
    };
    confirmed(
        call,
        &format!(
            "the browser profile \"{}\" with its cookies, logins, history, storage and saved passwords, and the tabs that are open in it",
            profile.label
        ),
    )?;
    // Before anything goes: a setting that cannot be changed would be left naming a profile that is not there.
    if kept.default == id {
        keep_default(None)?;
    }
    profiles::remove(&kept.root, &kept.old, id).map_err(failed)?;
    let vaults = Vaults::of_user();
    if vaults.has_vault(id) && vaults.delete(id).is_err() {
        return Err(failed("Could not delete password data".to_owned()));
    }
    Ok(reply(
        json!({ "deleted": true, "profileId": id }),
        format!("Deleted profile {id}"),
    ))
}

/// Keep `id` as the profile of new tabs in the settings of the user; none for the default one.
fn keep_default(id: Option<&str>) -> Result<(), Failure> {
    let file = Config::user_file().ok_or_else(|| Failure::runtime("there is no home directory"))?;
    keep_default_in(&file, id)
}

fn keep_default_in(file: &Path, id: Option<&str>) -> Result<(), Failure> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(Failure::runtime(error)),
    };
    let mut document: DocumentMut = text.parse().map_err(Failure::runtime)?;
    let browser = document
        .entry("browser")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| Failure::runtime("browser is not a table"))?;
    match id {
        Some(id) => {
            browser.insert("profile", toml_edit::value(id));
        }
        None => {
            browser.remove("profile");
        }
    }
    let written = document.to_string();
    // A file that would not be read afterwards is not written.
    Config::parse(&written).map_err(Failure::runtime)?;
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory).map_err(Failure::runtime)?;
    }
    fs::write(file, written).map_err(Failure::runtime)
}

fn set_default(call: &Call) -> Result<Reply, Failure> {
    let id = call.required("profile")?;
    let profile = Kept::read()?.find(id)?;
    keep_default((id != DEFAULT).then_some(id))?;
    // What an administrator set stays over what the user chose.
    if Kept::read()?.default != id {
        return Err(failed(
            "The default browser profile is set by your administrator.".to_owned(),
        ));
    }
    Ok(reply(
        json!({ "profileId": id, "profileLabel": profile.label }),
        format!("Default browser profile set to {} ({id})", profile.label),
    ))
}

/// The id of the profile whose directory is `directory`.
pub(super) fn id_of(directory: &Path) -> String {
    let name = directory.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Open the page `url` in a new tab of the workspace of the command in the profile `id`; the tab and its browser.
fn open_in(call: &Call, id: &str, url: &str) -> Result<(PathBuf, Session, String), Failure> {
    let (directory, program) = directory_of(id)?;
    let started = Session::connect(&directory).is_err();
    let session = session(&directory, program.as_deref()).map_err(failed)?;
    let mut session = in_workspace(call, session)?;
    new_tab(&mut session, started)?;
    if !url.is_empty() && url != "about:blank" {
        session.navigate(url).map_err(failed)?;
    }
    let page = session.shown();
    Ok((directory, session, page))
}

/// Move the chosen tab to the profile `id`: its page is opened anew there, and the tab is closed.
fn switch(call: &Call, id: &str) -> Result<Reply, Failure> {
    let profile = Kept::read()?.find(id)?;
    let (directory, tab) = chosen(call)?;
    let old = text_of(&tab, "browserPageId").to_owned();
    let said = |page: &str| {
        reply(
            json!({ "browserPageId": page, "profileId": id, "profileLabel": profile.label }),
            format!("Switched {page} to {}", profile.label),
        )
    };
    // Nothing is opened anew for the profile it is in.
    if id_of(&directory) == id {
        return Ok(said(&old));
    }
    confirmed(
        call,
        &format!(
            "the history of the tab \"{}\" at {} and what was typed in it, as it is opened anew in the other profile",
            text_of(&tab, "title"),
            text_of(&tab, "url")
        ),
    )?;
    let mut left = running(call, &directory)?;
    let shown = tab["active"] == true;
    let (new_directory, mut opened, page) = open_in(call, id, text_of(&tab, "url"))?;
    left.discard_page(&old).map_err(failed)?;
    if shown {
        opened.show(&page).map_err(failed)?;
        keep_front(call, &new_directory)?;
        tell_window(call, None)?;
    }
    Ok(said(&page))
}

fn set(call: &Call) -> Result<Reply, Failure> {
    let id = call.required("profile")?;
    switch(call, id)
}

fn use_default(call: &Call) -> Result<Reply, Failure> {
    call.required("page")?;
    let kept = Kept::read()?;
    // One that was removed meanwhile is no profile to go back to.
    let id = if kept.find(&kept.default).is_ok() {
        kept.default.as_str()
    } else {
        DEFAULT
    };
    switch(call, id)
}

fn show(call: &Call) -> Result<Reply, Failure> {
    call.required("page")?;
    let (directory, tab) = chosen(call)?;
    let page = text_of(&tab, "browserPageId");
    let owner = tabs::Tabs::read(&directory)
        .owner(page)
        .map(str::to_owned)
        .or(workspace(call)?)
        .filter(|owner| !owner.is_empty());
    let id = id_of(&directory);
    let label = label_of(&id).unwrap_or_else(|| id.clone());
    Ok(reply(
        json!({ "browserPageId": page, "worktreeId": owner, "profileId": id, "profileLabel": label }),
        format!(
            "page: {page}\nworktree: {}\nprofileId: {id}\nprofile: {label}",
            owner.as_deref().unwrap_or("unknown")
        ),
    ))
}

fn clone(call: &Call) -> Result<Reply, Failure> {
    let id = call.required("profile")?;
    let profile = Kept::read()?.find(id)?;
    let (_, tab) = chosen(call)?;
    let old = text_of(&tab, "browserPageId").to_owned();
    let front = directory_of(id)?.0;
    // What was in front of the profile that the copy goes to stays there: the copy opens behind it.
    let before = Session::connect(&front).ok().map(|session| {
        let mut session = session;
        session.for_agent();
        session
    });
    let before = match (before, workspace(call)?) {
        (Some(mut session), Some(workspace)) => {
            session.in_workspace(workspace);
            Some(session.front())
        }
        (Some(session), None) => Some(session.front()),
        (None, _) => None,
    };
    let (_, mut opened, page) = open_in(call, id, text_of(&tab, "url"))?;
    if let Some(before) = before
        && opened
            .pages()
            .map_err(failed)?
            .iter()
            .any(|tab| tab.id == before)
    {
        opened.show(&before).map_err(failed)?;
    }
    let result: Value = json!({ "browserPageId": page, "sourceBrowserPageId": old,
        "profileId": id, "profileLabel": profile.label });
    Ok(reply(
        result,
        format!("Cloned {old} to {page} ({})", profile.label),
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{family, keep_default_in};

    #[test]
    fn the_default_profile_is_written_beside_what_the_settings_hold() {
        let file = std::env::temp_dir().join(format!(
            "orcxide-default-profile-{}/config.toml",
            std::process::id()
        ));
        let directory = file.parent().expect("directory");
        let _ = fs::remove_dir_all(directory);
        fs::create_dir_all(directory).expect("directory");
        fs::write(&file, "# mine\n[browser]\nprofile = \"profile-1\" # work\n").expect("file");
        assert!(keep_default_in(&file, Some("profile-2")).is_ok());
        let written = fs::read_to_string(&file).expect("file");
        assert!(written.starts_with("# mine\n") && written.contains("profile = \"profile-2\""));
        assert!(keep_default_in(&file, None).is_ok());
        assert!(
            !fs::read_to_string(&file)
                .expect("file")
                .contains("profile =")
        );
        let _ = fs::remove_dir_all(directory);
        assert_eq!(family("Chromium (Work)"), "chromium");
    }
}
