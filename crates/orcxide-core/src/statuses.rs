// The statuses of the workspaces, and how a list of them is kept sound, are ported from Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/shared/workspace/status/workspace-statuses.ts
//   src/shared/workspace/status/workspace-status-defaults.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where the work of a workspace stands: a status of the board, which the user can name, order, add and remove.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The most letters of the name of a status.
pub const MAX_LABEL: usize = 32;
/// The most bytes of an id: a name of [`MAX_LABEL`] and a number after it.
const MAX_ID: usize = 40;

pub const COLORS: [&str; 11] = [
    "neutral",
    "blue",
    "sky",
    "violet",
    "amber",
    "emerald",
    "rose",
    "zinc",
    "conductor-done",
    "conductor-review",
    "conductor-progress",
];

pub const ICONS: [&str; 16] = [
    "circle",
    "circle-dot",
    "circle-progress",
    "circle-dashed",
    "circle-ellipsis",
    "git-pull-request",
    "timer",
    "flag",
    "circle-alert",
    "circle-pause",
    "circle-play",
    "circle-check",
    "ban",
    "conductor-done",
    "conductor-review",
    "conductor-progress",
];

/// The id of a status: lower case letters of ASCII, digits, `_` and `-`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Status([u8; MAX_ID]);

impl Status {
    pub const TODO: Self = Self::fixed("todo");
    pub const IN_PROGRESS: Self = Self::fixed("in-progress");
    pub const IN_REVIEW: Self = Self::fixed("in-review");
    pub const DONE: Self = Self::fixed("completed");

    const fn fixed(id: &str) -> Self {
        let mut bytes = [0; MAX_ID];
        let mut at = 0;
        while at < id.len() {
            bytes[at] = id.as_bytes()[at];
            at += 1;
        }
        Self(bytes)
    }

    /// The status of `id`, if it can be the id of one.
    #[must_use]
    pub fn of(id: &str) -> Option<Self> {
        let sound = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_';
        (!id.is_empty() && id.len() <= MAX_ID && id.bytes().all(sound)).then(|| Self::fixed(id))
    }

    #[must_use]
    pub fn id(&self) -> &str {
        let end = self.0.iter().position(|b| *b == 0).unwrap_or(MAX_ID);
        std::str::from_utf8(&self.0[..end]).unwrap_or_default()
    }
}

impl Default for Status {
    fn default() -> Self {
        Self::IN_PROGRESS
    }
}

impl fmt::Debug for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

impl Serialize for Status {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(self.id())
    }
}

impl<'de> Deserialize<'de> for Status {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let said = String::deserialize(from)?;
        Ok(match said.as_str() {
            // As they were written before the statuses could be changed.
            "Todo" => Self::TODO,
            "InProgress" => Self::IN_PROGRESS,
            "InReview" => Self::IN_REVIEW,
            "Done" => Self::DONE,
            id => Self::of(id).unwrap_or_default(),
        })
    }
}

/// A column of the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusDefinition {
    pub id: Status,
    pub label: String,
    /// One of [`COLORS`].
    pub color: String,
    /// One of [`ICONS`].
    pub icon: String,
}

impl StatusDefinition {
    fn new(id: Status, label: &str, color: &str, icon: &str) -> Self {
        Self {
            id,
            label: label.to_owned(),
            color: color.to_owned(),
            icon: icon.to_owned(),
        }
    }
}

/// The statuses there are until the user changes them.
#[must_use]
pub fn defaults() -> Vec<StatusDefinition> {
    [
        (Status::TODO, "Todo", "neutral", "circle"),
        (
            Status::IN_PROGRESS,
            "In progress",
            "conductor-progress",
            "conductor-progress",
        ),
        (
            Status::IN_REVIEW,
            "In review",
            "conductor-review",
            "conductor-review",
        ),
        (Status::DONE, "Done", "conductor-done", "conductor-done"),
    ]
    .map(|(id, label, color, icon)| StatusDefinition::new(id, label, color, icon))
    .into()
}

/// What a status of the usual ids looks like unless told otherwise.
fn usual(id: Status) -> Option<StatusDefinition> {
    defaults().into_iter().find(|status| status.id == id)
}

/// A name without spaces around it or doubled in it, and no longer than [`MAX_LABEL`].
#[must_use]
pub fn label_of(said: &str) -> Option<String> {
    let words = said.split_whitespace().collect::<Vec<_>>().join(" ");
    (!words.is_empty()).then(|| words.chars().take(MAX_LABEL).collect())
}

fn slug(said: &str) -> String {
    let mut slug = String::new();
    for c in said.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(MAX_ID - 4);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { "status" } else { slug }.to_owned()
}

/// An id for a status named `label` that none of `statuses` has.
#[must_use]
pub fn make_id(label: &str, statuses: &[StatusDefinition]) -> Status {
    let base = slug(label);
    let ids = std::iter::once(base.clone()).chain((2..).map(|number| format!("{base}-{number}")));
    ids.filter_map(|id| Status::of(&id))
        .find(|id| statuses.iter().all(|status| status.id != *id))
        .unwrap_or_default()
}

/// A status as it is written, of which any part may be missing or unknown.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Written {
    id: String,
    label: String,
    color: String,
    icon: String,
}

/// The statuses of a written list, each with an id of its own and a known color and icon; the usual ones when there
/// is none.
///
/// # Errors
///
/// When what is written is no list of statuses.
pub fn read<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<StatusDefinition>, D::Error> {
    let written = Vec::<Written>::deserialize(from)?;
    let mut statuses: Vec<StatusDefinition> = Vec::new();
    for said in written {
        let at = statuses.len();
        let label = label_of(&said.label).unwrap_or_else(|| format!("Status {}", at + 1));
        let wanted = said.id.trim().to_lowercase();
        let id = Status::of(&wanted)
            .filter(|id| statuses.iter().all(|status| status.id != *id))
            .unwrap_or_else(|| {
                make_id(if wanted.is_empty() { &label } else { &wanted }, &statuses)
            });
        let usual = usual(id);
        let color = if COLORS.contains(&said.color.as_str()) {
            said.color
        } else {
            usual
                .as_ref()
                .map_or_else(|| COLORS[at % COLORS.len()].to_owned(), |u| u.color.clone())
        };
        let icon = if ICONS.contains(&said.icon.as_str()) {
            said.icon
        } else {
            usual.map_or_else(|| "circle-dot".to_owned(), |u| u.icon)
        };
        statuses.push(StatusDefinition {
            id,
            label,
            color,
            icon,
        });
    }
    if statuses.is_empty() {
        return Ok(defaults());
    }
    Ok(statuses)
}

/// The column that a workspace of `status` is in: its own, or when there is none any more the one for work in
/// progress, or else the first.
#[must_use]
pub fn column_of(status: Status, statuses: &[StatusDefinition]) -> Status {
    let has = |wanted| statuses.iter().any(|s| s.id == wanted);
    if has(status) {
        status
    } else if has(Status::IN_PROGRESS) {
        Status::IN_PROGRESS
    } else {
        statuses.first().map_or_default(|s| s.id)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn what_was_kept_before_is_still_read() {
        let old: Vec<Status> =
            serde_json::from_value(json!(["Todo", "InProgress", "InReview", "Done", "blocked"]))
                .expect("read");
        let blocked = Status::of("blocked").expect("an id");
        assert_eq!(
            old,
            [
                Status::TODO,
                Status::IN_PROGRESS,
                Status::IN_REVIEW,
                Status::DONE,
                blocked
            ]
        );
        assert_eq!(
            serde_json::to_value(Status::DONE).expect("written"),
            json!("completed")
        );
    }

    #[test]
    fn a_written_list_is_made_sound() {
        let said = json!([
            { "id": "todo", "label": "  To   do " },
            { "id": "todo", "label": "Blocked!", "color": "rose", "icon": "ban" },
            { "label": "", "color": "mauve", "icon": "star" },
        ]);
        let statuses = read(said).expect("read");
        let of = |at: usize| {
            let s = &statuses[at];
            (
                s.id.id().to_owned(),
                s.label.clone(),
                s.color.clone(),
                s.icon.clone(),
            )
        };
        let owned = |a: &str, b: &str, c: &str, d: &str| {
            (a.to_owned(), b.to_owned(), c.to_owned(), d.to_owned())
        };
        assert_eq!(of(0), owned("todo", "To do", "neutral", "circle"));
        assert_eq!(of(1), owned("todo-2", "Blocked!", "rose", "ban"));
        assert_eq!(of(2), owned("status-3", "Status 3", "sky", "circle-dot"));
        assert_eq!(read(json!([])).expect("read"), defaults());
    }

    #[test]
    fn a_status_that_is_gone_counts_as_work_in_progress() {
        let mut statuses = defaults();
        let gone = Status::of("gone").expect("an id");
        assert_eq!(column_of(gone, &statuses), Status::IN_PROGRESS);
        statuses.remove(1);
        assert_eq!(column_of(gone, &statuses), Status::TODO);
        assert_eq!(make_id("Todo", &statuses).id(), "todo-2");
    }
}
