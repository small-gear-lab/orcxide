//! What an empty tab of the browser shows: the dev servers that run in this workspace and the others, its pull
//! request and issue, and the pages that are visited most.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/browser-pane/new-tab/BrowserNewTabPage.tsx`, `browser-new-tab-workspace-card.tsx`,
//! `browser-new-tab-server-row.tsx` and `use-browser-new-tab-servers.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::HashMap;
use std::process::Command;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::browser::history::Visit;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::ports::url_of;
use crate::workbench::sidebar::small;

/// How long what a port answered is taken to hold.
const PROBE_TTL: Duration = Duration::from_secs(15);
const SUGGESTED_TILES: usize = 8;

#[derive(Default)]
pub(super) struct NewTab {
    /// What each address answered: the title of its page, or nothing where it gives no page.
    probed: HashMap<String, (Instant, Option<String>)>,
    others_open: bool,
    /// The page that was last removed from the history, to be put back.
    removed: Option<Visit>,
}

/// A server of a workspace that serves a page.
struct Server {
    address: String,
    url: String,
    title: String,
    context: String,
}

/// The title of the page in `answer`, the headers and the body of a response; nothing when it is not a page.
fn page_title(answer: &str) -> Option<String> {
    let lower = answer.to_ascii_lowercase();
    let html = lower
        .lines()
        .any(|line| line.starts_with("content-type:") && line.contains("text/html"));
    if !html {
        return None;
    }
    let title = lower.find("<title").and_then(|start| {
        let inside = start + lower[start..].find('>')? + 1;
        let end = inside + lower[inside..].find("</title")?;
        Some(
            answer[inside..end]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        )
    });
    let title = title.unwrap_or_default();
    let title = title
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    Some(title.replace("&#39;", "'").replace("&amp;", "&"))
}

fn probe(url: &str) -> Option<String> {
    // A server here, with a certificate of its own making maybe: only its title is taken.
    let output = Command::new("curl")
        .args([
            "-s",
            "-i",
            "-k",
            "-L",
            "--max-redirs",
            "3",
            "--max-time",
            "2",
        ])
        .args(["--max-filesize", "1048576", "--noproxy", "*", "--", url])
        .output()
        .ok()?;
    page_title(&String::from_utf8_lossy(&output.stdout))
}

fn label_of_visit(visit: &Visit) -> String {
    if !visit.title.trim().is_empty() {
        return visit.title.clone();
    }
    url::Url::parse(&visit.url)
        .ok()
        .and_then(|url| {
            url.host_str()
                .map(|host| host.trim_start_matches("www.").to_owned())
        })
        .unwrap_or_else(|| visit.url.clone())
}

fn section(label: &'static str, detail: Option<String>, cx: &App) -> Div {
    div().flex().flex_col().gap_1().child(
        div()
            .flex()
            .gap_1()
            .px_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(label)))
            .children(detail.map(|detail| div().truncate().child(format!("· {detail}")))),
    )
}

impl Workbench {
    /// Whether the tab that is looked at is empty.
    fn blank_tab(&self) -> bool {
        let tabs = &self.browser.tabs;
        let shown = tabs.iter().find(|tab| tab.id == self.browser.shown);
        shown.is_some_and(|tab| tab.url == "about:blank")
    }

    /// Ask the ports that were not asked lately what they serve, while an empty tab is looked at.
    pub(in crate::workbench) fn probe_servers(&mut self, cx: &Context<Self>) {
        if !self.blank_tab() {
            return;
        }
        let new_tab = &mut self.browser.new_tab;
        let mut due = Vec::new();
        for (_, listeners) in self.usage.workspaces_with_ports() {
            for listener in listeners {
                let url = url_of(&listener.address(), listener.port);
                let known = new_tab.probed.get(&url);
                if known.is_none_or(|(at, _)| at.elapsed() >= PROBE_TTL) {
                    let title = known.and_then(|(_, title)| title.clone());
                    new_tab.probed.insert(url.clone(), (Instant::now(), title));
                    due.push(url);
                }
            }
        }
        for url in due {
            let asked = url.clone();
            let probing = cx.background_spawn(async move { probe(&asked) });
            cx.spawn(async move |this, cx| {
                let title = probing.await;
                let _ = this.update(cx, |this, cx| {
                    let probed = &mut this.browser.new_tab.probed;
                    probed.insert(url, (Instant::now(), title));
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Those of this workspace, and those of the others.
    fn dev_servers(&self) -> (Vec<Server>, Vec<Server>) {
        let here = self.workspace().path.clone();
        let (mut own, mut others) = (Vec::new(), Vec::new());
        for (path, listeners) in self.usage.workspaces_with_ports() {
            let ours = Some(path) == here.as_ref();
            for listener in listeners {
                let address = listener.address();
                let url = url_of(&address, listener.port);
                let Some((_, Some(title))) = self.browser.new_tab.probed.get(&url) else {
                    continue;
                };
                let process = Some(&listener.process).filter(|name| !name.is_empty());
                let title = Some(title.clone()).filter(|title| !title.is_empty());
                let server = Server {
                    title: title
                        .or_else(|| process.cloned())
                        .unwrap_or_else(|| address.clone()),
                    context: if ours {
                        process.cloned().unwrap_or_default()
                    } else {
                        self.workspace_name(path)
                    },
                    address,
                    url,
                };
                if ours { &mut own } else { &mut others }.push(server);
            }
        }
        (own, others)
    }

    fn page_row(
        id: (&'static str, usize),
        icon: IconName,
        title: String,
        detail: String,
        url: String,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (name, at) = id;
        div()
            .id(id)
            .debug_selector(move || format!("{name}-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().secondary))
            .child(
                Icon::new(icon)
                    .size_5()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().truncate().child(title))
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(detail),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_visited(url.clone(), window, cx);
            }))
    }

    fn workspace_pages(&self, cx: &Context<Self>) -> Option<Div> {
        let (own, others) = self.dev_servers();
        let linked = self.linked_pages();
        if own.is_empty() && others.is_empty() && linked.is_empty() {
            return None;
        }
        let name = self.workspace().path.clone();
        let name = name.map(|path| self.workspace_name(&path));
        let server_row = |group: &'static str, at: usize, server: Server, cx: &Context<Self>| {
            let detail = if server.context.is_empty() {
                server.address
            } else {
                format!("{} · {}", server.address, server.context)
            };
            Self::page_row(
                (group, at),
                IconName::Globe,
                server.title,
                detail,
                server.url,
                cx,
            )
        };
        let mut rows =
            section("This workspace", name, cx).debug_selector(|| "new-tab-workspace".to_owned());
        for (at, server) in own.into_iter().enumerate() {
            rows = rows.child(server_row("new-tab-server", at, server, cx));
        }
        for (at, (title, detail, url)) in linked.into_iter().enumerate() {
            let row = Self::page_row(
                ("new-tab-linked", at),
                IconName::GitPullRequest,
                title,
                detail,
                url,
                cx,
            );
            rows = rows.child(row);
        }
        if others.is_empty() {
            return Some(rows);
        }
        let open = self.browser.new_tab.others_open;
        let said = trf(
            "{} running in other workspaces",
            &[&others.len().to_string()],
        );
        rows = rows.child(
            div()
                .id("new-tab-elsewhere")
                .debug_selector(|| "new-tab-elsewhere".to_owned())
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .text_xs()
                .cursor_pointer()
                .text_color(cx.theme().muted_foreground)
                .child(said)
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size_3p5(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.browser.new_tab.others_open = !this.browser.new_tab.others_open;
                    cx.notify();
                })),
        );
        if open {
            for (at, server) in others.into_iter().enumerate() {
                rows = rows.child(server_row("new-tab-other", at, server, cx));
            }
        }
        Some(rows)
    }

    fn suggested_tiles(&self, cx: &Context<Self>) -> Option<Div> {
        let pages = self
            .browser
            .visits
            .history
            .top_sites(SUGGESTED_TILES, super::history::now());
        if pages.is_empty() {
            return None;
        }
        let tiles = pages.into_iter().enumerate().map(|(at, visit)| {
            let url = visit.url.clone();
            let removed = visit.url.clone();
            div()
                .id(("new-tab-tile", at))
                .debug_selector(move || format!("new-tab-tile-{at}"))
                .w_40()
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .child(
                    Icon::new(IconName::Globe)
                        .size_5()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .child(label_of_visit(visit)),
                )
                .child(
                    small(("new-tab-remove", at), IconName::X)
                        .debug_selector(move || format!("new-tab-remove-{at}"))
                        .tooltip(|window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tr("Remove from history"))
                                .build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.remove_suggestion(&removed, cx);
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_visited(url.clone(), window, cx);
                }))
        });
        Some(section("Suggested", None, cx).child(div().flex().flex_wrap().gap_2().children(tiles)))
    }

    fn remove_suggestion(&mut self, url: &str, cx: &mut Context<Self>) {
        let history = &self.browser.visits.history;
        let removed = history
            .rows("")
            .into_iter()
            .find(|visit| visit.url == url)
            .cloned();
        if let Err(problem) = self.browser.visits.history.remove(url) {
            self.browser.said = Some(problem.into());
        }
        self.browser.new_tab.removed = removed;
        cx.notify();
    }

    fn undo_removal(&mut self, cx: &mut Context<Self>) {
        let Some(visit) = self.browser.new_tab.removed.take() else {
            return;
        };
        if let Err(problem) = self.browser.visits.history.merge(vec![visit]) {
            self.browser.said = Some(problem.into());
        }
        cx.notify();
    }

    /// The page of an empty tab, over the blank one of the browser.
    pub(in crate::workbench) fn new_tab_page(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        if !self.blank_tab() || self.browser.gate.is_some() {
            return None;
        }
        let rows = self.workspace_pages(cx);
        let tiles = self.suggested_tiles(cx);
        let empty = rows.is_none() && tiles.is_none();
        let muted = cx.theme().muted_foreground;
        let undo = self.browser.new_tab.removed.as_ref().map(|visit| {
            let said = trf("Removed “{}” from history", &[&label_of_visit(visit)]);
            div()
                .flex()
                .justify_center()
                .items_center()
                .gap_2()
                .text_xs()
                .child(div().text_color(muted).child(said))
                .child(
                    div()
                        .id("new-tab-undo")
                        .debug_selector(|| "new-tab-undo".to_owned())
                        .cursor_pointer()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Undo"))
                        .on_click(cx.listener(|this, _, _, cx| this.undo_removal(cx))),
                )
        });
        let page = div()
            .id("new-tab-page")
            .debug_selector(|| "new-tab-page".to_owned())
            .absolute()
            .inset_0()
            .occlude()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .flex()
            .flex_col()
            .items_center()
            .gap_6()
            .px_3()
            .pt_12()
            .pb_8();
        Some(page.when(empty, |page| {
            page.child(Icon::new(IconName::Globe).size_5().text_color(muted))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("New Tab")))
                .child(
                    div()
                        .max_w_96()
                        .text_center()
                        .text_color(muted)
                        .child(tr("Search or enter an address above. Sites you visit, dev servers running in this workspace, and its PR and issue will show up here.")),
                )
        })
        .children(rows.map(|rows| rows.w_full().max_w(px(680.))))
        .children(tiles.map(|tiles| tiles.w_full().max_w(px(680.))))
        .children(undo))
    }
}

#[cfg(test)]
mod tests {
    use super::page_title;

    #[test]
    fn only_a_page_has_a_title() {
        let page =
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<TITLE>Vite &amp; \n React</TITLE>";
        assert_eq!(page_title(page).as_deref(), Some("Vite & React"));
        let json = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{}";
        assert_eq!(page_title(json), None);
    }
}
