//! `orcxide artifacts ...`: share an HTML or Markdown file by a link, through the service of the configuration.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 482c3f763: `src/cli/specs/artifacts.ts`,
//! `src/cli/artifacts/artifacts.ts` and `src/cli/artifacts/artifact-format.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::{Path, PathBuf};

use orcxide_core::Places;
use serde_json::{Value, json};

use super::orca::{Call, Failure, Reply, SPEC, Spec, confirmed};
use crate::artifacts::{Sharing, content_type};
use crate::config::Config;

const PUBLISH: &[&str] = &[
    "Publish only when the user explicitly asks to publish. A request for \"a link\" or \"a page\" is not that.",
    "Only a person can allow publishing from the command line: `from_commands = true` under `[artifacts]` of the configuration. On artifact_sharing_disabled nothing was uploaded: do not retry, deliver the file another way.",
];

pub const SPECS: &[Spec] = &[
    Spec {
        path: "artifacts share",
        summary: "Share an HTML or Markdown file",
        usage: "artifacts share <file> [--json]",
        flags: "file",
        positional: &["file"],
        notes: PUBLISH,
        examples: &["orcxide artifacts share ./report.html"],
        run: |call| share(&Service::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "artifacts update",
        summary: "Update a file previously shared from this computer",
        usage: "artifacts update <file> --force [--json]",
        flags: "file force",
        switches: "force",
        positional: &["file"],
        notes: PUBLISH,
        run: |call| update(&Service::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "artifacts unshare",
        summary: "Delete the artifact associated with a previously shared file",
        usage: "artifacts unshare <file> --force [--json]",
        flags: "file force",
        switches: "force",
        positional: &["file"],
        run: |call| unshare(&Service::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "artifacts list",
        summary: "List artifacts of the account of the token",
        usage: "artifacts list [--cursor <cursor>] [--json]",
        flags: "cursor",
        run: |call| list(&Service::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "artifacts delete",
        aliases: &["artifacts rm"],
        summary: "Delete an artifact of the account of the token",
        usage: "artifacts delete <id> --force [--json]",
        flags: "id force",
        switches: "force",
        positional: &["id"],
        run: |call| delete(&Service::of_user()?, call),
        ..SPEC
    },
];

/// The service of the configuration, with what was published through it.
struct Service {
    sharing: Sharing,
    publishes: bool,
}

impl Service {
    fn of_user() -> Result<Self, Failure> {
        let config = Config::load().map_err(Failure::runtime)?.artifacts;
        if config.url.is_empty() {
            return Err(Failure::new(
                "artifacts_not_configured",
                "No hosting service is named: set `url` under `[artifacts]` of the configuration.",
            ));
        }
        let none = || Failure::runtime("HOME is not set");
        let token = Config::user_file().ok_or_else(none)?;
        let records = Places::of_user().ok_or_else(none)?.registry;
        let sharing = Sharing::new(
            &config.url,
            token.with_file_name("artifacts-token"),
            records.with_file_name("artifact-shares.json"),
        )
        .map_err(Failure::argument)?;
        Ok(Self {
            sharing,
            publishes: config.from_commands,
        })
    }
}

/// The file that the command names, as the records know it.
fn file(call: &Call) -> Result<PathBuf, Failure> {
    let given: &Path = call.required("file")?.as_ref();
    let path = call.here.join(given);
    Ok(path.canonicalize().unwrap_or(path))
}

fn publish(service: &Service, file: &Path) -> Result<Reply, Failure> {
    if !service.publishes {
        return Err(Failure::new(
            "artifact_sharing_disabled",
            "Publishing from the command line is off. Nothing was uploaded.",
        )
        .next(
            "A person can set `from_commands = true` under `[artifacts]` of the configuration.",
        ));
    }
    if content_type(file).is_none() {
        return Err(Failure::argument(
            "Artifacts must be HTML or Markdown files.",
        ));
    }
    if !file.is_file() {
        return Err(Failure::argument(
            "Artifact file was not found or is not a file.",
        ));
    }
    let failed = |error| Failure::new("artifact_error", error);
    service.sharing.publish(file).map_err(failed)?;
    let url = service.sharing.link(file).unwrap_or_default();
    Ok(Reply {
        result: json!({"shareUrl": url}),
        text: url,
    })
}

fn share(service: &Service, call: &Call) -> Result<Reply, Failure> {
    let file = file(call)?;
    if let Some(url) = service.sharing.link(&file) {
        return Err(Failure::new(
            "already_shared",
            format!("This file is shared already at {url}."),
        )
        .next("Run `orcxide artifacts update <file> --force` to replace what is published."));
    }
    publish(service, &file)
}

fn shared_link(service: &Service, file: &Path) -> Result<String, Failure> {
    service.sharing.link(file).ok_or_else(|| {
        Failure::new(
            "artifact_not_found",
            "This file has not been shared from this computer.",
        )
    })
}

fn update(service: &Service, call: &Call) -> Result<Reply, Failure> {
    let file = file(call)?;
    let url = shared_link(service, &file)?;
    confirmed(call, &format!("what is published at {url} now"))?;
    publish(service, &file)
}

fn deleted() -> Reply {
    Reply {
        result: json!({"deleted": true}),
        text: "Artifact deleted.".to_owned(),
    }
}

fn unshare(service: &Service, call: &Call) -> Result<Reply, Failure> {
    let file = file(call)?;
    let url = shared_link(service, &file)?;
    confirmed(call, &format!("the published artifact at {url}"))?;
    let failed = |error| Failure::new("artifact_error", error);
    service.sharing.unshare(&file).map_err(failed)?;
    Ok(deleted())
}

fn delete(service: &Service, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("id")?;
    confirmed(call, &format!("the published artifact {id} and its link"))?;
    let failed =
        |error: String| Failure::new("artifact_error", format!("Could not delete {id}: {error}"));
    service.sharing.delete(id).map_err(failed)?;
    Ok(deleted())
}

fn list(service: &Service, call: &Call) -> Result<Reply, Failure> {
    let failed = |error| Failure::new("artifact_error", error);
    let page = service
        .sharing
        .list(call.optional("cursor"))
        .map_err(failed)?;
    let said = |value: &Value| {
        let text = value.as_str().unwrap_or_default();
        text.chars().filter(|c| !c.is_control()).collect::<String>()
    };
    let rows: Vec<String> = page["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let artifact = &item["artifact"];
            let name = ["title", "originalFileName", "slug"]
                .iter()
                .map(|key| said(&artifact[*key]))
                .find(|name| !name.is_empty())
                .unwrap_or_default();
            format!(
                "{name}\n  id: {}\n  updated: {}\n  url: {}",
                said(&artifact["slug"]),
                said(&artifact["updatedAt"]),
                said(&item["shareUrl"])
            )
        })
        .collect();
    let mut text = if rows.is_empty() {
        "No shared artifacts.".to_owned()
    } else {
        rows.join("\n\n")
    };
    let next = said(&page["nextCursor"]);
    if !next.is_empty() {
        text = format!("{text}\nMore artifacts: --cursor {next}");
    }
    Ok(Reply { result: page, text })
}

#[cfg(test)]
mod tests {
    use super::super::orca::test_call;
    use super::*;

    #[test]
    fn a_file_is_shared_updated_and_unshared() {
        let root = std::env::temp_dir().join(format!("orcxide-artcli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        std::fs::write(root.join("page.html"), "<p>one</p>").expect("page");
        let (url, seen) = crate::artifacts::tests::service();
        let mut service = Service {
            sharing: Sharing::new(&url, root.join("token"), root.join("records.json"))
                .expect("service"),
            publishes: false,
        };
        let call = |command, words: &[&str]| test_call(command, &root, words);
        let ran = |done: Result<Reply, Failure>| done.map(|reply| reply.text);

        let words = ["page.html"];
        let refused = ran(share(&service, &call("artifacts share", &words))).expect_err("off");
        assert_eq!(refused.code, "artifact_sharing_disabled");
        assert!(seen.lock().expect("seen").is_empty());
        service.publishes = true;
        let shared = ran(share(&service, &call("artifacts share", &words))).expect("shared");
        assert_eq!(shared, format!("{url}/a/one"));
        let refused = ran(share(&service, &call("artifacts share", &words))).expect_err("again");
        assert_eq!(refused.code, "already_shared");
        let refused = ran(update(&service, &call("artifacts update", &words))).expect_err("kept");
        assert!(refused.message.contains("/a/one"), "{}", refused.message);
        let forced = ["page.html", "--force"];
        ran(update(&service, &call("artifacts update", &forced))).expect("updated");
        let refused = ran(unshare(&service, &call("artifacts unshare", &words))).expect_err("kept");
        assert_eq!(refused.code, "confirmation_required");
        ran(unshare(&service, &call("artifacts unshare", &forced))).expect("unshared");
        let missing = ran(update(&service, &call("artifacts update", &forced))).expect_err("gone");
        assert_eq!(missing.code, "artifact_not_found");
        let refused = ran(delete(&service, &call("artifacts delete", &["one"]))).expect_err("kept");
        assert_eq!(refused.code, "confirmation_required");
        assert!(service.sharing.delete("../x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
