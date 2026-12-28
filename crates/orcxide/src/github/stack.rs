// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/main/github/pull-requests/stacks/github-pr-stack.ts
//   src/main/github/pull-requests/stacks/github-pr-stack-async-merge.ts
//   src/main/github/pull-requests/stacks/github-stack-api-responses.ts
//   src/main/github/pull-requests/stacks/stacked-pr-creation.ts
//   src/shared/github/pull-requests/merge/pull-request-stack-merge.ts
//   src/shared/source-control/hosted-review/stacked-hosted-review-failure-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Stacked pull requests of GitHub: the stack a pull request is in, merging through it, and putting a new pull
//! request on top of one. Only github.com has them.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::Gh;
use super::item::{Target, clean};
use crate::i18n::{tr, trf};

/// The only host that has stacks.
const HOST: &str = "github.com";
const POLL: Duration = Duration::from_secs(1);
const DEADLINE: Duration = Duration::from_secs(180);

const QUERY: &str = "query($owner: String!, $repo: String!, $pr: Int!) { \
     repository(owner: $owner, name: $repo) { pullRequest(number: $pr) { stack { number size baseRefName \
     entries(first: 100) { nodes { position pullRequest { number title url state isDraft mergeable \
     reviewDecision mergeStateStatus statusCheckRollup { state } } } } } } } }";

/// One pull request of a stack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// From 1, which stands on the base of the stack.
    pub position: u64,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    pub draft: bool,
    /// What the checks come to, as GitHub names it; empty without checks.
    pub checks: String,
    pub mergeable: String,
    pub review_decision: String,
    pub merge_state: String,
}

impl Entry {
    /// The word the map says of it.
    pub fn status(&self) -> &'static str {
        match self.state.as_str() {
            "MERGED" => "merged",
            "CLOSED" => "closed",
            _ if self.draft => "draft",
            _ if self.mergeable == "CONFLICTING" => "conflicts",
            _ if matches!(self.checks.as_str(), "FAILURE" | "ERROR") => "checks failed",
            _ if matches!(self.checks.as_str(), "PENDING" | "EXPECTED") => "checks pending",
            _ => match self.review_decision.as_str() {
                "CHANGES_REQUESTED" => "changes requested",
                "REVIEW_REQUIRED" => "review needed",
                "APPROVED" => "approved",
                _ => "open",
            },
        }
    }

    /// Why it cannot be merged, to be said with its number.
    fn blocker(&self) -> Option<&'static str> {
        let said = if self.state != "MERGED" && self.draft {
            "#{} is still a draft."
        } else if self.state == "CLOSED" {
            "#{} is closed."
        } else if self.mergeable == "CONFLICTING" || self.merge_state == "DIRTY" {
            "#{} has merge conflicts."
        } else if self.review_decision == "CHANGES_REQUESTED" {
            "#{} has requested changes."
        } else if self.review_decision == "REVIEW_REQUIRED" {
            "#{} still needs review approval."
        } else if self.merge_state == "BEHIND" {
            "#{} must be updated."
        } else if self.merge_state == "BLOCKED" {
            "#{} is blocked."
        } else {
            return None;
        };
        Some(said)
    }
}

/// The stack of a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    pub number: u64,
    pub size: u64,
    /// The branch the lowest one goes into.
    pub base: String,
    /// Where the pull request that was asked about stands.
    pub position: u64,
    /// From the lowest.
    pub entries: Vec<Entry>,
}

impl Stack {
    /// The pull requests a merge through this one lands: this one and those below it.
    pub fn through(&self) -> impl Iterator<Item = &Entry> {
        (self.entries.iter()).filter(move |entry| entry.position <= self.position)
    }

    /// Whether all of those were told.
    pub fn complete(&self) -> bool {
        (self.through().map(|entry| entry.position)).eq(1..=self.position)
    }

    /// What is in the way of merging through, of the lowest pull request that has something.
    pub fn blocker(&self) -> Option<String> {
        self.through().find_map(|entry| {
            let said = entry.blocker()?;
            Some(trf(said, &[&entry.number.to_string()]))
        })
    }

    /// Whether merging through can be asked for, given what the pull request itself allows.
    pub fn can_merge(&self, direct: bool, queue: bool, viewer_can: Option<bool>) -> bool {
        viewer_can != Some(false)
            && self.blocker().is_none()
            && (self.complete() || direct || queue)
    }
}

fn line(value: &Value) -> String {
    clean(value.as_str().unwrap_or_default()).replace(['\n', '\t'], " ")
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn parsed(answer: &Value, number: u64) -> Option<Stack> {
    let stack = &answer["data"]["repository"]["pullRequest"]["stack"];
    let mut entries: Vec<Entry> = list(&stack["entries"]["nodes"])
        .filter_map(|node| {
            let pull = &node["pullRequest"];
            Some(Entry {
                position: node["position"].as_u64()?,
                number: pull["number"].as_u64()?,
                title: line(&pull["title"]),
                url: line(&pull["url"]),
                state: line(&pull["state"]),
                draft: pull["isDraft"] == true,
                checks: line(&pull["statusCheckRollup"]["state"]),
                mergeable: line(&pull["mergeable"]),
                review_decision: line(&pull["reviewDecision"]),
                merge_state: line(&pull["mergeStateStatus"]),
            })
        })
        .collect();
    entries.sort_by_key(|entry| entry.position);
    Some(Stack {
        number: stack["number"].as_u64()?,
        size: stack["size"].as_u64()?,
        base: line(&stack["baseRefName"]),
        position: (entries.iter())
            .find(|entry| entry.number == number)?
            .position,
        entries,
    })
}

/// The stack of the pull request at `target`; none when it is in none or GitHub does not say.
pub fn read(gh: &Gh, target: &Target) -> Option<Stack> {
    if target.host != HOST {
        return None;
    }
    let asked = [
        format!("query={QUERY}"),
        format!("owner={}", target.owner),
        format!("repo={}", target.name),
    ];
    let number = format!("pr={}", target.number);
    let mut arguments = vec!["api", "--hostname", &target.host, "graphql"];
    arguments.extend(asked.iter().flat_map(|one| ["-f", one]));
    arguments.extend(["-F", &number]);
    parsed(&gh.json(&arguments).ok()?, target.number)
}

/// The words that start a merge through the stack up to `target`.
pub fn merging(target: &Target, method: &str, queue: bool, head: &str) -> Vec<String> {
    let path = target.api(&format!("pulls/{}/merge-async", target.number));
    let mut words: Vec<String> = ["api", "--hostname", &target.host, "--method", "PUT", &path]
        .map(str::to_owned)
        .into();
    let mut field = |said: String| words.extend(["-f".to_owned(), said]);
    if queue {
        field("merge_action=merge_queue".to_owned());
    } else {
        field("merge_action=direct_merge".to_owned());
        field(format!("merge_method={}", method.to_lowercase()));
    }
    if !head.is_empty() {
        field(format!("sha={head}"));
    }
    words
}

enum Merge {
    Pending(String),
    Done,
}

fn result(answer: &Value) -> Result<Merge, String> {
    match (
        answer["status"].as_str(),
        answer["details"]["uuid"].as_str(),
    ) {
        (Some("merged" | "enqueued"), _) => Ok(Merge::Done),
        // The id goes into the address that is polled.
        (Some("pending"), Some(uuid))
            if uuid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') =>
        {
            Ok(Merge::Pending(uuid.to_owned()))
        }
        _ => Err(answer["details"]["message"].as_str().map_or_else(
            || tr("GitHub returned an invalid stack merge response.").to_owned(),
            clean,
        )),
    }
}

/// Merge through the stack, and wait until GitHub has done it.
pub fn merge(
    gh: &Gh,
    target: &Target,
    method: &str,
    queue: bool,
    head: &str,
) -> Result<(), String> {
    let unfinished =
        || tr("GitHub is still merging this stack. Refresh to check its status.").to_owned();
    let words = merging(target, method, queue, head);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let mut answered = result(&gh.json(&words)?)?;
    let deadline = Instant::now() + DEADLINE;
    while let Merge::Pending(uuid) = answered {
        if Instant::now() >= deadline {
            return Err(unfinished());
        }
        std::thread::sleep(POLL);
        let path = target.api(&format!("pulls/{}/merge-async/{uuid}", target.number));
        answered = match gh.json(&["api", "--hostname", &target.host, &path]) {
            Ok(answer) => result(&answer)?,
            // The merge was submitted: a poll that fails for a moment cannot make it fail.
            Err(error) if error.contains("HTTP 408") || error.contains("HTTP 5") => {
                Merge::Pending(uuid)
            }
            Err(error) if error.contains("HTTP 429") || error.contains("rate limit") => {
                return Err(unfinished());
            }
            Err(error) => return Err(clean(&error)),
        };
    }
    Ok(())
}

/// The repository that a new stacked pull request is made in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub owner: String,
    pub name: String,
}

impl Place {
    /// From `github.com/owner/name`.
    pub fn of(repository: &str) -> Option<Self> {
        let (owner, name) = repository
            .strip_prefix(HOST)?
            .strip_prefix('/')?
            .split_once('/')?;
        Some(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    fn api(gh: &Gh, arguments: &[&str]) -> Result<Value, String> {
        let mut words = vec!["api", "--hostname", HOST];
        words.extend(arguments);
        gh.json(&words)
    }

    /// The open pull requests of `branch`, into `base` when that is given.
    fn pulls(&self, gh: &Gh, branch: &str, base: Option<&str>) -> Result<Vec<u64>, String> {
        let head = encode(&format!("{}:{branch}", self.owner));
        let base = base.map_or_else(String::new, |base| format!("&base={}", encode(base)));
        let path = format!(
            "repos/{}/{}/pulls?head={head}{base}&state=open&per_page=2",
            self.owner, self.name
        );
        let found = Self::api(gh, &[&path])?;
        Ok(list(&found)
            .filter_map(|pull| pull["number"].as_u64())
            .collect())
    }

    /// The open pull request of `branch`, which another one can be stacked on.
    pub fn open_pull(&self, gh: &Gh, branch: &str) -> Option<u64> {
        self.pulls(gh, branch, None).ok()?.first().copied()
    }

    /// The stacks that pull request `number` is in.
    fn stacks(&self, gh: &Gh, number: u64) -> Result<Vec<Registered>, String> {
        let path = format!(
            "repos/{}/{}/stacks?pull_request={number}",
            self.owner, self.name
        );
        let found = Self::api(gh, &[&path])?;
        Ok(list(&found)
            .filter_map(|stack| {
                Some(Registered {
                    number: stack["number"].as_u64()?,
                    open: stack["open"] == true,
                    pulls: list(&stack["pull_requests"])
                        .filter_map(|pull| pull["number"].as_u64())
                        .collect(),
                })
            })
            .collect())
    }
}

/// `text` as a value in the query of an address.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

struct Registered {
    number: u64,
    open: bool,
    /// From the lowest.
    pulls: Vec<u64>,
}

/// Whether `current` stands right above `parent` in one stack already.
fn registered(parent: u64, current: u64, above: &[Registered], own: &[Registered]) -> bool {
    let (Some(one), Some(other)) = (above.first(), own.first()) else {
        return false;
    };
    let after = (one.pulls.iter())
        .position(|&number| number == parent)
        .and_then(|at| one.pulls.get(at + 1));
    one.number == other.number && after == Some(&current)
}

fn unsuitable(parent: u64, stacks: &[Registered]) -> Option<&'static str> {
    let stack = stacks.first()?;
    if stacks.len() > 1 {
        Some("The selected parent pull request belongs to multiple stacks.")
    } else if !stack.open {
        Some("The selected parent belongs to a closed stack.")
    } else if stack.pulls.last() != Some(&parent) {
        Some(
            "Choose the top pull request in the stack as the base branch before adding another layer.",
        )
    } else {
        None
    }
}

const CONFLICT: &str = "The pull request already belongs to a different GitHub stack.";

fn unavailable(error: &str) -> bool {
    let error = error.to_lowercase();
    error.contains("http 404") || error.contains("feature not supported")
}

/// What is known before a stacked pull request is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub parent: u64,
    /// The pull request the branch has already, which is then only registered.
    pub current: Option<u64>,
}

/// Whether a pull request of `head` can be stacked on the one of `base`.
pub fn prepare(gh: &Gh, place: &Place, base: &str, head: &str) -> Result<Plan, String> {
    if base.is_empty() || head.is_empty() || base == head {
        return Err(
            tr("Choose a different parent branch before creating a stacked pull request.")
                .to_owned(),
        );
    }
    let unverified = |error: String| {
        tr(if unavailable(&error) {
            "GitHub stacked pull requests are not available for this repository."
        } else {
            "orcxide could not verify the parent pull request. Retry in a moment."
        })
        .to_owned()
    };
    let parents = place.pulls(gh, base, None).map_err(unverified)?;
    let currents = place.pulls(gh, head, Some(base)).map_err(unverified)?;
    let [parent] = *parents.as_slice() else {
        let said = if parents.is_empty() {
            "The parent branch {} does not have an open pull request. Create that pull request first."
        } else {
            "orcxide found multiple open pull requests for the parent branch {}."
        };
        return Err(trf(said, &[base]));
    };
    if currents.len() > 1 {
        let said = "orcxide found multiple open pull requests for the current branch {}.";
        return Err(trf(said, &[head]));
    }
    let current = currents.first().copied();
    let above = place.stacks(gh, parent).map_err(unverified)?;
    let own = match current {
        Some(current) => place.stacks(gh, current).map_err(unverified)?,
        None => Vec::new(),
    };
    let plan = Plan { parent, current };
    if current.is_some_and(|current| registered(parent, current, &above, &own)) {
        return Ok(plan);
    }
    if !own.is_empty() {
        return Err(tr(CONFLICT).to_owned());
    }
    unsuitable(parent, &above).map_or(Ok(plan), |said| Err(tr(said).to_owned()))
}

/// Put pull request `current` on the stack above `parent`, making the stack where there is none.
pub fn register(gh: &Gh, place: &Place, parent: u64, current: u64) -> Result<(), String> {
    let failed = |error: String| {
        tr(if unavailable(&error) {
            "The pull request was created, but GitHub stacks are not available for this repository."
        } else {
            "The pull request was created, but GitHub could not add it to the stack. Retry to finish stack registration."
        })
        .to_owned()
    };
    let above = place.stacks(gh, parent).map_err(failed)?;
    let own = place.stacks(gh, current).map_err(failed)?;
    if registered(parent, current, &above, &own) {
        return Ok(());
    }
    let created = tr(
        "The pull request was created, but GitHub could not add it to the stack. Retry to finish stack registration.",
    );
    if !own.is_empty() {
        return Err(format!("{created} {}", tr(CONFLICT)));
    }
    if let Some(said) = unsuitable(parent, &above) {
        return Err(format!("{created} {}", tr(said)));
    }
    let base = format!("repos/{}/{}/stacks", place.owner, place.name);
    let (path, pulls) = above.first().map_or_else(
        || (base.clone(), vec![parent, current]),
        |stack| (format!("{base}/{}/add", stack.number), vec![current]),
    );
    let fields: Vec<String> = (pulls.iter())
        .map(|number| format!("pull_requests[]={number}"))
        .collect();
    let mut words = vec!["--method", "POST", &path];
    words.extend(fields.iter().flat_map(|one| ["-F", one]));
    Place::api(gh, &words).map_err(failed)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn pull(position: u64, number: u64, draft: bool, review: &str) -> Value {
        json!({"position": position, "pullRequest": {"number": number, "title": "t", "url": "u",
            "state": "OPEN", "isDraft": draft, "reviewDecision": review}})
    }

    fn stack(nodes: &[Value], number: u64) -> Option<Stack> {
        let answer = json!({"data": {"repository": {"pullRequest": {"stack": {
            "number": 4, "size": 3, "baseRefName": "main", "entries": {"nodes": nodes}}}}}});
        parsed(&answer, number)
    }

    #[test]
    fn a_merge_through_the_stack_is_held_by_what_is_below_and_not_by_what_is_above() {
        let nodes = vec![
            pull(3, 9, true, ""),
            pull(1, 7, false, "APPROVED"),
            pull(2, 8, false, "REVIEW_REQUIRED"),
        ];
        let top = stack(&nodes, 8).expect("in a stack");
        assert_eq!((top.position, top.through().count()), (2, 2));
        assert!(top.complete());
        assert_eq!(
            top.blocker().as_deref(),
            Some("#8 still needs review approval.")
        );
        assert!(!top.can_merge(true, false, None));
        let bottom = stack(&nodes, 7).expect("in a stack");
        assert_eq!(bottom.blocker(), None);
        assert!(bottom.can_merge(false, false, None));
        assert!(!bottom.can_merge(true, false, Some(false)));
        // With a hole below, only what the pull request itself allows opens the button.
        let holed = stack(&[pull(2, 8, false, "")], 8).expect("in a stack");
        assert!(!holed.complete());
        assert!(!holed.can_merge(false, false, None));
        assert!(holed.can_merge(true, false, None));
    }

    #[test]
    fn a_stack_is_merged_by_the_queue_without_a_method() {
        let target = Target::of("https://github.com/o/n/pull/8").expect("a pull request");
        let words = merging(&target, "SQUASH", true, "abc").join(" ");
        assert!(
            words.ends_with("repos/o/n/pulls/8/merge-async -f merge_action=merge_queue -f sha=abc")
        );
        let words = merging(&target, "SQUASH", false, "").join(" ");
        assert!(words.ends_with("-f merge_action=direct_merge -f merge_method=squash"));
    }

    #[test]
    fn what_github_answers_to_a_merge_is_told_apart() {
        assert!(matches!(
            result(&json!({"status": "enqueued"})),
            Ok(Merge::Done)
        ));
        let pending = json!({"status": "pending", "details": {"uuid": "1-a"}});
        assert!(matches!(result(&pending), Ok(Merge::Pending(uuid)) if uuid == "1-a"));
        // What is no id is not put into an address.
        let odd = json!({"status": "pending", "details": {"uuid": "../x"}});
        assert!(result(&odd).is_err());
        let failed = json!({"status": "failed", "details": {"message": "No."}});
        assert_eq!(result(&failed).err().as_deref(), Some("No."));
    }

    #[test]
    fn only_the_top_of_one_open_stack_takes_another() {
        let one = |open, pulls: &[u64]| Registered {
            number: 4,
            open,
            pulls: pulls.to_vec(),
        };
        assert_eq!(unsuitable(8, &[]), None);
        assert_eq!(unsuitable(8, &[one(true, &[7, 8])]), None);
        assert!(unsuitable(7, &[one(true, &[7, 8])]).is_some());
        assert!(unsuitable(8, &[one(false, &[7, 8])]).is_some());
        assert!(registered(
            7,
            8,
            &[one(true, &[7, 8])],
            &[one(true, &[7, 8])]
        ));
        assert!(!registered(
            6,
            7,
            &[one(true, &[7, 8])],
            &[one(true, &[7, 8])]
        ));
        assert_eq!(Place::of("ghe.test/o/n"), None);
        assert_eq!(encode("o:a/b"), "o%3Aa%2Fb");
    }
}
