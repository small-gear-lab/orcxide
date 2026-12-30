// The card of a link of a message under the pointer (a web page's preview, or an issue or pull request of GitHub),
// its words and how long what was read is kept follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/renderer/src/components/native-chat/links/previews/NativeChatWebLinkPeek.tsx
//   src/renderer/src/components/native-chat/links/previews/NativeChatGitHubLinkPeek.tsx
//   src/renderer/src/components/native-chat/links/previews/NativeChatGitHubPeekChecksStatus.tsx
//   src/renderer/src/components/native-chat/links/previews/use-url-peek-body.tsx
//   src/renderer/src/components/native-chat/tools/pull-requests/NativeChatOpenedPullRequestCard.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The card that says where a link leads.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use url::Url;

use super::rows::LinkOpener;
use super::{issue_links, opened};
use crate::github::Gh;
use crate::i18n::{tr, trf};
use crate::link_preview::{self, Picture, Preview};
use crate::workbench::web_picture::{by, github_avatar};

/// How long a preview is kept, how long that there is none, and how many are.
const FRESH: Duration = Duration::from_mins(10);
const UNAVAILABLE_FRESH: Duration = Duration::from_mins(1);
const MOST_KEPT: usize = 200;

/// Where the cards of a chat ask GitHub.
#[derive(Debug, Clone)]
pub(super) struct Asking {
    pub gh: Vec<String>,
    /// The work tree of the chat, when it is a project on GitHub: only then are issues and pull requests asked for.
    pub project: Option<PathBuf>,
}

/// An issue or a pull request of GitHub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Closed,
    Merged,
    Draft,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    pull: bool,
    title: String,
    state: State,
    author: String,
    /// In seconds since 1970.
    updated: Option<i64>,
    labels: Vec<(String, u32)>,
    comments: u64,
    additions: u64,
    deletions: u64,
    checks: Option<Checks>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Checks {
    passed: usize,
    failed: usize,
    pending: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Content {
    Page(Preview),
    Item(Item),
}

/// What was read behind a link.
#[derive(Debug, Clone)]
enum Read {
    Found(Arc<Content>),
    Nothing,
}

type Kept = HashMap<String, (Instant, Read)>;

static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);

fn kept(address: &str) -> Option<Read> {
    let found = KEPT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(address)
        .cloned();
    let (at, read) = found?;
    let fresh = match read {
        Read::Found(_) => FRESH,
        Read::Nothing => UNAVAILABLE_FRESH,
    };
    (at.elapsed() < fresh).then_some(read)
}

fn keep(address: &str, read: Read) {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.len() >= MOST_KEPT {
        let oldest = kept.iter().min_by_key(|(_, (at, _))| *at);
        if let Some(oldest) = oldest.map(|(address, _)| address.clone()) {
            kept.remove(&oldest);
        }
    }
    kept.insert(address.to_owned(), (Instant::now(), read));
}

/// The owner, the repository and the number of a link to an issue or a pull request on github.com.
fn github_item(address: &str) -> Option<(String, String, u64, bool)> {
    let url = Url::parse(address).ok()?;
    if url.scheme() != "https" || url.host_str()? != "github.com" {
        return None;
    }
    let mut parts = url.path_segments()?;
    let (owner, repository) = (parts.next()?, parts.next()?);
    let pull = match parts.next()? {
        "issues" => false,
        "pull" => true,
        _ => return None,
    };
    let number = parts.next()?.parse().ok()?;
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
    };
    (plain(owner) && plain(repository))
        .then(|| (owner.to_owned(), repository.to_owned(), number, pull))
}

fn seconds(time: &Value) -> Option<i64> {
    let time: jiff::Timestamp = time.as_str()?.parse().ok()?;
    Some(time.as_second())
}

/// What `statusCheckRollup` says, check runs and commit statuses alike.
fn checks(rollup: &Value) -> Option<Checks> {
    let mut found = Checks {
        passed: 0,
        failed: 0,
        pending: 0,
    };
    for check in rollup.as_array()? {
        let said = |key| check.get(key).and_then(Value::as_str).unwrap_or_default();
        let done = said("status").is_empty() || said("status") == "COMPLETED";
        let outcome = if said("conclusion").is_empty() {
            said("state")
        } else {
            said("conclusion")
        };
        match outcome {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" if done => found.passed += 1,
            "FAILURE" | "ERROR" | "TIMED_OUT" | "ACTION_REQUIRED" | "CANCELLED"
            | "STARTUP_FAILURE"
                if done =>
            {
                found.failed += 1;
            }
            _ => found.pending += 1,
        }
    }
    (found
        != Checks {
            passed: 0,
            failed: 0,
            pending: 0,
        })
    .then_some(found)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

/// The issue or the pull request as `gh` has it, with the sign-in of the user.
fn item(gh: &Gh, owner: &str, repository: &str, number_of: u64, pull: bool) -> Option<Item> {
    let issue = if pull {
        None
    } else {
        let path = format!("repos/{owner}/{repository}/issues/{number_of}");
        Some(gh.json(&["api", &path]).ok()?)
    };
    if let Some(issue) = issue.as_ref().filter(|i| i["pull_request"].is_null()) {
        let labels = issue["labels"].as_array().into_iter().flatten();
        return Some(Item {
            pull: false,
            title: text(&issue["title"]),
            state: if issue["state"] == "closed" {
                State::Closed
            } else {
                State::Open
            },
            author: text(&issue["user"]["login"]),
            updated: seconds(&issue["updated_at"]),
            labels: labels
                .take(4)
                .map(|label| {
                    let color = u32::from_str_radix(&text(&label["color"]), 16);
                    (text(&label["name"]), color.unwrap_or(0x0088_8888))
                })
                .collect(),
            comments: number(&issue["comments"]),
            additions: 0,
            deletions: 0,
            checks: None,
        });
    }
    let address = format!("https://github.com/{owner}/{repository}/pull/{number_of}");
    let fields = "title,state,isDraft,author,updatedAt,additions,deletions,statusCheckRollup";
    let found = gh.json(&["pr", "view", &address, "--json", fields]).ok()?;
    let state = match text(&found["state"]).as_str() {
        "MERGED" => State::Merged,
        "CLOSED" => State::Closed,
        _ if found["isDraft"] == true => State::Draft,
        _ => State::Open,
    };
    Some(Item {
        pull: true,
        title: text(&found["title"]),
        state,
        author: text(&found["author"]["login"]),
        updated: seconds(&found["updatedAt"]),
        labels: Vec::new(),
        comments: 0,
        additions: number(&found["additions"]),
        deletions: number(&found["deletions"]),
        checks: checks(&found["statusCheckRollup"]),
    })
}

/// Read what stands behind a link. It asks the network and waits for it.
fn read(address: &str, asking: &Asking) -> Option<Content> {
    if let Some(project) = &asking.project
        && let Some((owner, repository, number, pull)) = github_item(address)
    {
        let gh = Gh::new(&asking.gh, project.clone());
        if let Some(found) = item(&gh, &owner, &repository, number, pull) {
            return Some(Content::Item(found));
        }
    }
    link_preview::preview(&link_preview::previewable(address)?).map(Content::Page)
}

/// The card of one link, which fills in as what it says is read.
pub(super) struct LinkCard {
    address: SharedString,
    /// None while it is read.
    content: Option<Read>,
}

impl LinkCard {
    /// The card of `address`; none for a link that has none.
    pub(super) fn of(address: &str, asking: &Asking, cx: &mut App) -> Option<Entity<Self>> {
        let item = asking.project.is_some() && github_item(address).is_some();
        if !item && link_preview::previewable(address).is_none() {
            return None;
        }
        let asking = asking.clone();
        let address = address.to_owned();
        Some(cx.new(|cx| {
            let content = kept(&address);
            if content.is_none() {
                let read_of = address.clone();
                let reading = cx.background_spawn(async move {
                    let content = read(&read_of, &asking)
                        .map_or(Read::Nothing, |found| Read::Found(Arc::new(found)));
                    keep(&read_of, content.clone());
                    content
                });
                cx.spawn(async move |this, cx| {
                    let content = reading.await;
                    let _ = this.update(cx, |card: &mut Self, cx| {
                        card.content = Some(content);
                        cx.notify();
                    });
                })
                .detach();
            }
            Self {
                address: address.into(),
                content,
            }
        }))
    }
}

fn picture(picture: &Picture) -> Option<Img> {
    let format = ImageFormat::from_mime_type(&picture.mime)?;
    let image = Image::from_bytes(format, picture.bytes.clone());
    Some(img(ImageSource::from(Arc::new(image))))
}

fn page(preview: Option<&Preview>, reading: bool, address: &str, cx: &App) -> Div {
    let url = Url::parse(address).ok();
    let host = url.as_ref().and_then(Url::host_str).unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(host).to_owned();
    let muted = cx.theme().muted_foreground;
    let site = preview.and_then(|p| p.site.clone()).unwrap_or(host);
    let icon = preview.and_then(|p| p.icon.as_ref()).and_then(picture);
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .children(
            preview
                .and_then(|p| p.image.as_ref())
                .and_then(picture)
                .map(|image| {
                    image
                        .w_full()
                        .h(rems(12.5))
                        .object_fit(ObjectFit::Cover)
                        .rounded_sm()
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .text_xs()
                .text_color(muted)
                .child(icon.map_or_else(
                    || Icon::new(IconName::Globe).size_3p5().into_any_element(),
                    |icon| icon.size_3p5().into_any_element(),
                ))
                .child(div().min_w_0().truncate().child(site)),
        )
        .map(|card| match preview {
            Some(preview) => card
                .children(preview.title.clone().map(|title| {
                    div()
                        .line_clamp(2)
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title)
                }))
                .children(preview.description.clone().map(|description| {
                    div()
                        .line_clamp(3)
                        .text_xs()
                        .text_color(muted)
                        .child(description)
                })),
            None if reading => card.child(waiting(cx)),
            None => card.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("No preview for this page.")),
            ),
        })
}

/// Bars where the words will stand.
fn waiting(cx: &App) -> Div {
    let bar = |width: f32| {
        div()
            .h_3()
            .w(relative(width))
            .rounded_sm()
            .bg(cx.theme().muted)
    };
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(bar(0.9))
        .child(bar(1.0))
        .child(bar(0.6))
}

/// How long ago, as the cards of GitHub say it.
fn ago(then: i64) -> String {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    crate::workbench::age(now.saturating_sub(u64::try_from(then).unwrap_or_default()))
}

/// Where an issue stands: its repository and number, then its checks and its state.
fn issue_line(item: &Item, repository: String, number: String, cx: &App) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let (label, color) = match item.state {
        State::Open => ("Open", theme.success),
        State::Closed => ("Closed", muted),
        State::Merged => ("Merged", theme.info),
        State::Draft => ("Draft", muted),
    };
    let checks = item
        .checks
        .filter(|_| matches!(item.state, State::Open | State::Draft))
        .map(|checks| {
            let total = checks.passed + checks.failed + checks.pending;
            let (words, color) = if checks.failed > 0 {
                ("Checks failing", theme.danger)
            } else if checks.pending > 0 {
                ("Checks pending", theme.warning)
            } else {
                ("Checks passing", theme.success)
            };
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().size_2().rounded_full().bg(color))
                .child(format!("{} ({}/{total})", tr(words), checks.passed))
        });
    let kind = if item.pull {
        IconName::GitPullRequest
    } else {
        IconName::CircleDot
    };
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .text_color(muted)
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .min_w_0()
                .child(Icon::new(kind).size_3p5())
                .child(div().min_w_0().truncate().child(repository))
                .child(number),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .children(checks)
                .child(div().text_color(color).child(tr(label))),
        )
}

fn issue(item: &Item, address: &str, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let (repository, number) = github_item(address).map_or_else(Default::default, |found| {
        (format!("{}/{}", found.0, found.1), format!("#{}", found.2))
    });
    let author = Some(item.author.clone()).filter(|author| !author.is_empty());
    let footer = [
        item.updated.map(|at| trf("updated {}", &[&ago(at)])),
        (item.pull && (item.additions > 0 || item.deletions > 0))
            .then(|| format!("+{} -{}", item.additions, item.deletions)),
        (!item.pull).then(|| match item.comments {
            1 => tr("1 comment").to_owned(),
            count => trf("{} comments", &[&count.to_string()]),
        }),
    ];
    let footer: Vec<String> = footer.into_iter().flatten().collect();
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(issue_line(item, repository, number, cx))
        .child(
            div()
                .line_clamp(2)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(item.title.clone()),
        )
        .children((!item.labels.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(item.labels.iter().map(|(name, color)| {
                    div()
                        .px_1p5()
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(*color))
                        .text_xs()
                        .child(name.clone())
                }))
        }))
        .child({
            let mut rest = footer.join(" · ");
            let line = div().flex().items_center().text_xs().text_color(muted);
            line.children(author.map(|author| {
                let picture = github_avatar(address, &author);
                if !rest.is_empty() {
                    rest.insert_str(0, " · ");
                }
                let name = author.clone();
                by(&picture, &author, name, cx)
            }))
            .child(rest)
        })
}

impl Render for LinkCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let frame = div()
            .debug_selector(|| "link-card".to_owned())
            .w(rems(24.))
            .p_4()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_md();
        let body = match &self.content {
            Some(Read::Found(content)) => match &**content {
                Content::Item(item) => issue(item, &self.address, cx),
                Content::Page(preview) => page(Some(preview), false, &self.address, cx),
            },
            Some(Read::Nothing) => page(None, false, &self.address, cx),
            None => page(None, true, &self.address, cx),
        };
        frame.child(body)
    }
}

/// How often an open pull request is read while its line is on the screen, and the most between reads that fail.
const OPEN_REFRESH: Duration = Duration::from_mins(1);
const MOST_REFRESH: Duration = Duration::from_mins(15);

/// What was read of a pull request that the agent opened.
struct Opened {
    /// `repo#3`, or `owner/other#5` for one of another repository than the chat's.
    name: String,
    item: Option<Item>,
    settled: bool,
}

/// Read one of `address`, only of a repository of the chat's own remotes.
fn opened_item(address: &str, asking: &Asking) -> (String, Option<Item>) {
    let Some((owner, repository, number)) = opened::pull_request(address) else {
        return (address.to_owned(), None);
    };
    let project = asking.project.as_deref();
    let own = project.and_then(issue_links::Repository::at);
    let theirs = own.as_ref().is_some_and(|own| {
        !own.owner.eq_ignore_ascii_case(&owner) || !own.name.eq_ignore_ascii_case(&repository)
    });
    let name = if theirs {
        format!("{owner}/{repository}#{number}")
    } else {
        format!("{repository}#{number}")
    };
    let found = project
        .filter(|_| own.is_some() && !theirs)
        .and_then(|project| {
            let gh = Gh::new(&asking.gh, project.to_path_buf());
            item(&gh, &owner, &repository, number, true)
        });
    (name, found)
}

impl Opened {
    /// Read `address` now, and again while the pull request is open and this is kept.
    fn follow(address: &SharedString, asking: Asking, cx: &Context<Self>) -> Self {
        let read_of = address.clone();
        cx.spawn(async move |this, cx| {
            let mut wait = OPEN_REFRESH;
            loop {
                let (address, asking) = (read_of.clone(), asking.clone());
                let (name, found) = cx
                    .background_spawn(async move { opened_item(&address, &asking) })
                    .await;
                let failed = found.is_none();
                let done = this.update(cx, |opened: &mut Self, cx| {
                    let ended = found
                        .as_ref()
                        .is_some_and(|i| matches!(i.state, State::Merged | State::Closed));
                    opened.name = name;
                    // A read that failed keeps what was read before.
                    opened.item = found.or_else(|| opened.item.take());
                    opened.settled = true;
                    cx.notify();
                    ended
                });
                if done.unwrap_or(true) {
                    return;
                }
                wait = if failed {
                    (wait * 2).min(MOST_REFRESH)
                } else {
                    OPEN_REFRESH
                };
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
        let name = opened::pull_request(address).map_or_else(
            || address.to_string(),
            |(_, repository, number)| format!("{repository}#{number}"),
        );
        Self {
            name,
            item: None,
            settled: false,
        }
    }
}

/// The line of a pull request that the agent opened.
#[derive(IntoElement)]
pub(super) struct PullLine {
    pub at: (usize, usize),
    pub address: String,
    /// The last command that may have changed it: with another, it is read anew.
    pub change: String,
    pub asking: Asking,
    /// Whether it is the only one of its turn, which says so itself.
    pub alone: bool,
    pub opens: LinkOpener,
}

impl RenderOnce for PullLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            at: (end, at),
            address,
            change,
            asking,
            alone,
            opens,
        } = self;
        let address: SharedString = address.into();
        let key = ElementId::Name(format!("pull-{address}-{change}").into());
        let read = address.clone();
        let opened =
            window.use_keyed_state(key, cx, move |_, cx| Opened::follow(&read, asking, cx));
        let opened = opened.read(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let tone = opened.item.as_ref().map_or(muted, |item| match item.state {
            State::Open => theme.success,
            State::Merged => theme.info,
            State::Closed => theme.danger,
            State::Draft => muted,
        });
        let name = if alone {
            trf("Opened {}", &[&opened.name])
        } else {
            opened.name.clone()
        };
        let waiting = (!opened.settled).then(|| div().h_3().w_40().rounded_sm().bg(theme.muted));
        let counts = opened.item.as_ref().map(|item| {
            div()
                .flex()
                .gap_1()
                .child(
                    div()
                        .text_color(theme.success)
                        .child(format!("+{}", item.additions)),
                )
                .child(
                    div()
                        .text_color(theme.danger)
                        .child(format!("−{}", item.deletions)),
                )
        });
        div()
            .id(("opened-pull", end * 100 + at))
            .debug_selector(move || format!("opened-pull-{end}-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .cursor_pointer()
            .child(
                Icon::new(IconName::GitPullRequest)
                    .size_3p5()
                    .text_color(tone),
            )
            .child(div().flex_none().text_color(muted).child(name))
            .children(
                opened
                    .item
                    .as_ref()
                    .map(|item| div().min_w_0().truncate().child(item.title.clone())),
            )
            .children(waiting)
            .children(counts)
            .on_click(move |click, window, cx| opens(&address, click, window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Asking, Checks, State, checks, github_item, item};
    use crate::github::Gh;

    #[test]
    fn a_link_of_github_is_read_as_its_issue_or_pull_request() {
        assert_eq!(
            github_item("https://github.com/o/r/issues/12#issuecomment-1"),
            Some(("o".to_owned(), "r".to_owned(), 12, false))
        );
        assert_eq!(github_item("https://github.com/o/r/tree/main"), None);
        assert_eq!(github_item("https://evil.example/o/r/pull/1"), None);
        let rollup = serde_json::json!([
            {"status": "COMPLETED", "conclusion": "SUCCESS"},
            {"status": "IN_PROGRESS", "conclusion": ""},
            {"state": "FAILURE"},
        ]);
        assert_eq!(
            checks(&rollup),
            Some(Checks {
                passed: 1,
                failed: 1,
                pending: 1
            })
        );
        // A number of an issue's address may be that of a pull request, which is then asked for.
        let root = std::env::temp_dir().join(format!("orcxide-link-card-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("created");
        crate::stand_in::write(
            root.join("gh"),
            "#!/bin/sh\ncase $1 in\napi) echo '{\"pull_request\":{}}';;\n*) echo '{\"title\":\"Mend\",\"state\":\"OPEN\",\"isDraft\":true,\"additions\":3}';;\nesac\n",
        );
        let asking = Asking {
            gh: vec![root.join("gh").display().to_string()],
            project: Some(root.clone()),
        };
        let found = item(&Gh::new(&asking.gh, root.clone()), "o", "r", 5, false).expect("found");
        assert_eq!(
            (
                found.pull,
                found.title.as_str(),
                found.state,
                found.additions
            ),
            (true, "Mend", State::Draft, 3)
        );
        std::fs::remove_dir_all(root).expect("removed");
    }
}
