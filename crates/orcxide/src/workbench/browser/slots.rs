//! The profile of each tab. The tabs of a profile are those of a browser of its own, so the window keeps one set of tabs
//! for each browser, by the profile and the SSH host it goes through, and shows those of a workspace in one row.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c, choosing the profile of a tab and its
//! words: `src/renderer/src/components/browser-pane/assemble-chrome/toolbar/BrowserToolbarMenu.tsx`,
//! `.../profile-routing/browser-toolbar-profile-sub.tsx`, `.../profile-routing/browser-toolbar-profile-dialogs.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::route::{self, Spot};
use super::{Ask, Browser};
use crate::browser::profiles::{self, DEFAULT, Profile};
use crate::browser::tabs::{self, Tabs};
use crate::browser::{BrowserTab, Session, profile_directory, routed_directory};
use crate::i18n::{tr, trf};
use crate::saved::SavedBrowser;
use crate::workbench::Workbench;

/// Which browser tabs are of: that of a profile, which may go through an SSH host.
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Slot {
    pub(super) host: Option<String>,
    /// Empty before anything is asked of a browser.
    pub(super) profile: String,
}

/// What is asked about the profile of the tab that is shown, over its page.
pub(super) enum Asked {
    /// Whether it is to be switched to the profile of this id.
    Switch(String),
    /// What the profile that is made and switched to is called.
    New {
        name: Entity<InputState>,
        making: bool,
    },
}

/// The tabs of one browser that are to be opened again, and the places they had among all.
pub(super) struct Kept {
    pub(super) pages: SavedBrowser,
    pub(super) ranks: Vec<usize>,
}

/// The pages of `kept` that are of a workspace that `wanted` takes, by the profile they are of; those of a layout that
/// names none are of `usual`.
pub(super) fn by_profile(
    kept: &SavedBrowser,
    wanted: impl Fn(&str) -> bool,
    usual: &str,
) -> BTreeMap<String, Kept> {
    let of = |at: usize| {
        let named = kept.profiles.get(at).map_or("", String::as_str);
        if named.is_empty() { usual } else { named }.to_owned()
    };
    let owner = |at: usize| kept.workspaces.get(at).map_or("", String::as_str);
    let mut found = BTreeMap::new();
    for at in (0..kept.pages.len()).filter(|&at| wanted(owner(at))) {
        let profile = of(at);
        if found.contains_key(&profile) {
            continue;
        }
        let taken = |other: usize| wanted(owner(other)) && of(other) == profile;
        let ranks = (0..kept.pages.len()).filter(|&at| taken(at)).collect();
        if let Some(pages) = route::part(kept, taken) {
            found.insert(profile, Kept { pages, ranks });
        }
    }
    found
}

impl Browser {
    /// Keep the tabs of the browser that was looked at, and take up those of the browser of `slot`.
    pub(super) fn park(&mut self, slot: Slot) {
        if self.at == slot {
            return;
        }
        let left = std::mem::replace(&mut self.at, slot);
        let (tabs, owners) = self.parked.remove(&self.at).unwrap_or_default();
        let tabs = std::mem::replace(&mut self.tabs, tabs);
        let owners = std::mem::replace(&mut self.owners, owners);
        self.parked.insert(left, (tabs, owners));
    }

    /// No browser of this window has a tab.
    pub(super) fn has_no_tabs(&self) -> bool {
        self.tabs.is_empty() && self.parked.values().all(|(tabs, _)| tabs.is_empty())
    }

    /// Give the tabs of `ids` that have none a place after the others.
    pub(super) fn rank<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        for id in ids {
            if !self.ranks.contains_key(id) {
                self.ranks.insert(id.to_owned(), self.next_rank);
                self.next_rank += 1;
            }
        }
    }

    /// Put the tab `id` where `rank` says among the others.
    pub(super) fn place_at(&mut self, id: &str, rank: usize) {
        self.ranks.insert(id.to_owned(), rank);
        self.next_rank = self.next_rank.max(rank + 1);
    }

    fn rank_of(&self, id: &str) -> usize {
        self.ranks.get(id).copied().unwrap_or(usize::MAX)
    }

    pub(in crate::workbench) fn is_pinned(&self, id: &str) -> bool {
        let mut parked = self.parked.values();
        self.owners.is_pinned(id) || parked.any(|(_, owners)| owners.is_pinned(id))
    }

    /// Pin the tab `id`, or not, as far as this window holds it. Gives the browser it is of.
    pub(super) fn pin(&mut self, id: &str, pinned: bool) -> Option<Slot> {
        let slot = self.slot_holding(id)?;
        let owners = if slot == self.at {
            &mut self.owners
        } else {
            &mut self.parked.get_mut(&slot)?.1
        };
        owners.pin(id, pinned);
        Some(slot)
    }

    /// The tabs of `workspace` in the browsers that go the way `host` says, in the order of the row.
    pub(super) fn row_of<'a>(
        &'a self,
        host: Option<&str>,
        workspace: &'a str,
    ) -> Vec<&'a BrowserTab> {
        let current = (self.at.host.as_deref() == host)
            .then(|| self.owners.of(workspace, &self.tabs))
            .into_iter()
            .flatten();
        // A tab of no workspace in a browser that is not looked at is not one to offer.
        let others = self
            .parked
            .iter()
            .filter(|(slot, _)| slot.host.as_deref() == host);
        let others = others.flat_map(|(_, (tabs, owners))| {
            tabs.iter()
                .filter(move |tab| owners.owner(&tab.id) == Some(workspace))
        });
        let mut row: Vec<&BrowserTab> = current.chain(others).collect();
        // The pinned ones come first, as in Orca.
        row.sort_by_key(|tab| (!self.is_pinned(&tab.id), self.rank_of(&tab.id)));
        row
    }

    /// The tabs of `workspace`, in their order.
    pub(super) fn tabs_of<'a>(&'a self, workspace: &'a str) -> Vec<&'a BrowserTab> {
        self.row_of(self.at.host.as_deref(), workspace)
    }

    /// The tab that `workspace` shows in the browsers that go the way `host` says.
    pub(super) fn front_in<'a>(
        &'a self,
        host: Option<&str>,
        workspace: &'a str,
    ) -> Option<&'a BrowserTab> {
        let front = |tabs: &'a [BrowserTab], owners: &'a Tabs| {
            let front = owners.shown(workspace)?;
            owners.of(workspace, tabs).find(|tab| tab.id == front)
        };
        let current = (self.at.host.as_deref() == host)
            .then(|| front(&self.tabs, &self.owners))
            .flatten();
        current.or_else(|| {
            let mut others = self
                .parked
                .iter()
                .filter(|(slot, _)| slot.host.as_deref() == host);
            others.find_map(|(_, (tabs, owners))| front(tabs, owners))
        })
    }

    /// Hand the tab of the id to the workspace of `key`, which shows it then, as far as this window holds it. Gives
    /// the browser it is of.
    pub(super) fn hand_over(&mut self, id: &str, key: &str) -> Option<Slot> {
        let slot = self.slot_holding(id)?;
        let owners = if slot == self.at {
            &mut self.owners
        } else {
            &mut self.parked.get_mut(&slot)?.1
        };
        owners.give(id, key);
        owners.show(id);
        Some(slot)
    }

    /// What the workspace of the tab `id` is kept as.
    pub(in crate::workbench) fn owner_of(&self, id: &str) -> Option<&str> {
        let slot = self.slot_holding(id)?;
        let owners = if slot == self.at {
            &self.owners
        } else {
            &self.parked.get(&slot)?.1
        };
        owners.owner(id)
    }

    /// The browser that has the tab `id`.
    pub(super) fn slot_holding(&self, id: &str) -> Option<Slot> {
        let has = |tabs: &[BrowserTab]| tabs.iter().any(|tab| tab.id == id);
        if has(&self.tabs) {
            return Some(self.at.clone());
        }
        let mut others = self.parked.iter();
        others
            .find(|(_, (tabs, _))| has(tabs))
            .map(|(slot, _)| slot.clone())
    }

    /// The tab `id` of the browser of `slot` is gone.
    pub(super) fn forget_tab(&mut self, slot: &Slot, id: &str) {
        if self.at == *slot {
            self.tabs.retain(|tab| tab.id != id);
        } else if let Some((tabs, _)) = self.parked.get_mut(slot) {
            tabs.retain(|tab| tab.id != id);
        }
    }
}

impl Workbench {
    /// The profile that new tabs are of, as the settings say.
    pub(in crate::workbench) fn usual_profile(&self) -> String {
        self.used_profile()
            .map_or_else(|| DEFAULT.to_owned(), |profile| profile.id)
    }

    /// The profile that new tabs of the workspace of `key` are of: its project's, where that one is still there.
    pub(in crate::workbench) fn profile_of(&self, key: &str) -> String {
        let project = self.sidebar.projects.iter().find(|project| {
            let mut worktrees = project.worktrees.iter();
            worktrees.any(|w| tabs::key(Some(&w.path)) == key)
        });
        project
            .and_then(|project| project.repository.settings.browser_profile.clone())
            .filter(|id| self.profile_list().iter().any(|p| p.id == *id))
            .unwrap_or_else(|| self.usual_profile())
    }

    /// The profiles there are, the default first.
    pub(in crate::workbench) fn profile_list(&self) -> Vec<Profile> {
        let roots = self.profile_roots_shown();
        roots.map_or_else(Vec::new, |(root, old)| profiles::list(&root, &old))
    }

    /// The browser that has the tab that `spot` was last seen to show.
    pub(super) fn slot_of(&self, spot: &Spot) -> Slot {
        let front = self.profile_roots_shown().and_then(|(root, old)| {
            let front = tabs::front_profile(&root, &spot.key)?;
            // One that was removed since has no tabs.
            let there = profiles::list(&root, &old)
                .iter()
                .any(|profile| profile.id == front);
            there.then_some(front)
        });
        Slot {
            host: spot.through().map(str::to_owned),
            profile: front.unwrap_or_else(|| self.profile_of(&spot.key)),
        }
    }

    /// Keep that the workspace of `key` shows a tab of `profile`, for the next start and for the commands of an agent.
    pub(super) fn keep_front(&self, key: &str, profile: &str) {
        if let Some((root, _)) = self.profile_roots_shown() {
            tabs::keep_front_profile(&root, key, profile);
        }
    }

    /// The profile of the tab that is shown.
    pub(in crate::workbench) fn tab_profile(&self) -> Option<Profile> {
        let id = &self.browser.at.profile;
        if id.is_empty() {
            return self.used_profile();
        }
        self.profile_list()
            .into_iter()
            .find(|profile| profile.id == *id)
    }

    /// The profile of the tab `tab`, whichever is shown: what a page says is kept and filled in its own.
    pub(super) fn profile_of_tab(&self, tab: &str) -> Option<Profile> {
        match self.browser.slot_holding(tab) {
            Some(slot) if slot != self.browser.at && !slot.profile.is_empty() => {
                let mut list = self.profile_list().into_iter();
                list.find(|profile| profile.id == slot.profile)
            }
            // One that is not listed yet was just opened in the browser that is looked at.
            _ => self.tab_profile(),
        }
    }

    /// Where the browser of `slot` keeps its profile.
    pub(super) fn directory_of(&self, slot: &Slot) -> Result<PathBuf, String> {
        let program = self.browser_config()?.program;
        let (name, program) = (Some(slot.profile.as_str()), program.as_deref());
        slot.host.as_deref().map_or_else(
            || profile_directory(name, program),
            |host| routed_directory(name, program, host),
        )
    }

    /// Close the tab `id` of the browser of `slot`, without looking at that browser.
    pub(super) fn close_elsewhere(&mut self, slot: &Slot, id: String, cx: &mut Context<Self>) {
        self.browser.forget_tab(slot, &id);
        self.browser.listening.drop_of(std::slice::from_ref(&id));
        let directory = self.directory_of(slot);
        let closing = cx
            .background_spawn(async move { Session::connect(&directory?)?.close_page(&id, None) });
        cx.spawn(async move |this, cx| {
            if let Err(problem) = closing.await {
                let _ = this.update(cx, |this, cx| {
                    this.browser.said = Some(problem.into());
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Ask whether the tab that is shown is to be of the profile `id`.
    pub(super) fn ask_switch_profile(&mut self, id: String, cx: &mut Context<Self>) {
        // Not while a page loads: what the tab would be switched with is not yet what it shows.
        if !self.browser.busy && id != self.browser.at.profile && !self.browser.shown.is_empty() {
            self.browser.profile_asked = Some(Asked::Switch(id));
            cx.notify();
        }
    }

    /// Ask what a profile that the tab is switched to is to be called.
    pub(super) fn ask_new_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Profile name")));
        name.update(cx, |input, cx| input.focus(window, cx));
        self.browser.profile_asked = Some(Asked::New {
            name,
            making: false,
        });
        cx.notify();
    }

    fn profile_answered_no(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser.profile_asked = None;
        self.focus_page(window, cx);
        cx.notify();
    }

    fn profile_answered_yes(&mut self, window: &Window, cx: &mut Context<Self>) {
        match &mut self.browser.profile_asked {
            Some(Asked::Switch(id)) => {
                let id = id.clone();
                self.browser.profile_asked = None;
                let label = self.label_of(&id);
                self.switch_profile(&id, trf("Switched to {} profile", &[&label]), window, cx);
            }
            Some(Asked::New { name, making }) => {
                let label = name.read(cx).value().trim().to_owned();
                if label.is_empty() || *making {
                    return;
                }
                *making = true;
                let roots = self.profile_roots_shown();
                let done = cx.background_spawn(async move {
                    let (root, old) = roots?;
                    profiles::create(&root, &old, &label).ok()
                });
                cx.spawn_in(window, async move |this, cx| {
                    let made = done.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        // Given up meanwhile: the profile stays, the tab too.
                        if !matches!(this.browser.profile_asked, Some(Asked::New { .. })) {
                            return;
                        }
                        this.browser.profile_asked = None;
                        match made {
                            Some(made) => {
                                let said =
                                    trf("Created and switched to {} profile", &[&made.label]);
                                this.switch_profile(&made.id, said, window, cx);
                            }
                            None => {
                                this.browser.said = Some(tr("Failed to create profile.").into());
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            None => {}
        }
        cx.notify();
    }

    fn label_of(&self, id: &str) -> String {
        let found = self.profile_list().into_iter().find(|p| p.id == id);
        found.map_or_else(|| id.to_owned(), |profile| profile.label)
    }

    /// Load the page of the tab that is shown in a tab of the profile `id`, which takes its place.
    fn switch_profile(&mut self, id: &str, said: String, window: &Window, cx: &mut Context<Self>) {
        let url = self.browser.place.url.clone();
        let url = if url.is_empty() {
            "about:blank".to_owned()
        } else {
            url
        };
        self.browser.replacing = Some((self.browser.at.clone(), self.browser.shown.clone()));
        self.keep_front(&self.browser.spot.key.clone(), id);
        let slot = Slot {
            host: self.browser.at.host.clone(),
            profile: id.to_owned(),
        };
        self.enter(slot);
        self.browse(Ask::Link(url), window, cx);
        self.browser.said = Some(said.into());
    }

    /// Turn to the browser of `slot`: what was seen and asked is of another.
    pub(super) fn enter(&mut self, slot: Slot) {
        if self.browser.at == slot {
            return;
        }
        self.browser.park(slot);
        self.browser.waiting.clear();
        self.browser.picture = None;
        self.browser.place = super::Place::default();
        self.browser.find = super::Find::default();
    }

    /// The new tab of a switch is shown: it takes the place of the old one, which is closed.
    pub(super) fn replace_switched(&mut self, window: &Window, cx: &mut Context<Self>) {
        let at = &self.browser.at;
        let Some((slot, old)) = self.browser.replacing.take_if(|(slot, _)| slot != at) else {
            return;
        };
        let shown = self.browser.shown.clone();
        let rank = self.browser.rank_of(&old);
        self.browser.place_at(&shown, rank);
        let screen = self.browser.viewports.get(&old).copied();
        self.close_elsewhere(&slot, old, cx);
        if let Some(screen) = screen {
            self.browse(Ask::Viewport(Some(screen)), window, cx);
        }
    }

    /// The page could not be loaded in the other profile: the tab stays as it was.
    pub(super) fn give_up_switch(
        &mut self,
        failed: &Slot,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // What was still asked of the old profile when the switch was made is another matter.
        let replacing = self.browser.replacing.take_if(|(old, _)| old != failed);
        let Some((slot, _)) = replacing else {
            return;
        };
        self.keep_front(&self.browser.spot.key.clone(), &slot.profile);
        self.enter(slot);
        self.browse(Ask::Turn, window, cx);
    }

    /// The dialogs of the "Profile" menu.
    pub(super) fn profile_dialog(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let asked = self.browser.profile_asked.as_ref()?;
        let button = |id: &'static str, label: &'static str, yes: bool| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_3()
                .cursor_pointer()
                .border_1()
                .border_color(cx.theme().border)
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if yes {
                        this.profile_answered_yes(window, cx);
                    } else {
                        this.profile_answered_no(window, cx);
                    }
                }))
        };
        let (title, yes) = match asked {
            Asked::Switch(_) => (tr("Switch Profile"), tr("Switch")),
            Asked::New { making, .. } => (
                tr("New Browser Profile"),
                if *making {
                    tr("Creating…")
                } else {
                    tr("Create")
                },
            ),
        };
        let shown = div()
            .id("browser-profile-dialog")
            .occlude()
            .absolute()
            .top_2()
            .left_2()
            .right_2()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().ring)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let yes = match event.keystroke.key.as_str() {
                    "enter" if !event.is_held => true,
                    "escape" => false,
                    _ => return,
                };
                cx.stop_propagation();
                if yes {
                    this.profile_answered_yes(window, cx);
                } else {
                    this.profile_answered_no(window, cx);
                }
            }))
            .child(title)
            .when(matches!(asked, Asked::Switch(_)), |shown| {
                shown.child(tr(
                    "Switching profiles will reload this page. Any unsaved form data will be lost.",
                ))
            })
            .map(|shown| match asked {
                Asked::New { name, .. } => shown.child(Input::new(name)),
                Asked::Switch(_) => shown,
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("browser-profile-cancel", tr("Cancel"), false))
                    .child(button("browser-profile-ok", yes, true)),
            );
        Some(shown)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`, which brings in a `test` of the toolkit's.
    use super::{Browser, BrowserTab, SavedBrowser, Slot, by_profile};

    fn tab(id: &str) -> BrowserTab {
        BrowserTab {
            id: id.to_owned(),
            title: String::new(),
            url: format!("https://{id}.example/"),
            opener: None,
        }
    }

    fn slot(profile: &str) -> Slot {
        Slot {
            host: None,
            profile: profile.to_owned(),
        }
    }

    /// Two profiles: "a" and "c" of the usual one, "b" of another, all of the workspace "/w".
    fn two_profiles() -> Browser {
        let mut browser = Browser::default();
        browser.park(slot("default"));
        browser.tabs = vec![tab("a"), tab("c")];
        for id in ["a", "c"] {
            browser.owners.give(id, "/w");
        }
        browser.owners.show("c");
        browser.park(slot("work"));
        browser.tabs = vec![tab("b"), tab("blank")];
        browser.tabs[1].url = "about:blank".to_owned();
        browser.owners.give("b", "/w");
        browser.owners.show("b");
        for (rank, id) in ["a", "b", "c"].into_iter().enumerate() {
            browser.place_at(id, rank);
        }
        browser.park(slot("default"));
        browser.shown = "c".to_owned();
        browser
    }

    fn ids(tabs: &[&BrowserTab]) -> Vec<String> {
        tabs.iter().map(|tab| tab.id.clone()).collect()
    }

    #[test]
    fn a_tab_handed_to_another_workspace_leaves_the_row_of_its_own() {
        let mut browser = two_profiles();
        // One of the browser that is up, and one of a parked one.
        assert_eq!(browser.hand_over("c", "/other"), Some(slot("default")));
        assert_eq!(browser.hand_over("b", "/other"), Some(slot("work")));
        assert_eq!(ids(&browser.tabs_of("/w")), ["a"]);
        assert_eq!(ids(&browser.tabs_of("/other")), ["b", "c"]);
        assert_eq!(browser.hand_over("gone", "/other"), None);
    }

    #[test]
    fn the_tabs_of_every_profile_stand_in_one_row_in_their_places() {
        let mut browser = two_profiles();
        assert_eq!(ids(&browser.tabs_of("/w")), ["a", "b", "c"]);
        assert_eq!(browser.front_in(None, "/w").map(|tab| &*tab.id), Some("c"));
        assert_eq!(browser.slot_holding("b"), Some(slot("work")));
        // Those of an SSH host are another row.
        assert_eq!(ids(&browser.row_of(Some("host"), "/w")), [] as [&str; 0]);
        browser.forget_tab(&slot("work"), "b");
        assert_eq!(ids(&browser.tabs_of("/w")), ["a", "c"]);
    }

    #[test]
    fn each_page_is_kept_with_its_profile_and_opened_again_in_it() {
        let kept = two_profiles().pages_to_keep(100).expect("pages");
        // The empty tab that nobody opened, in the browser that is not looked at, is left out.
        assert_eq!(
            kept.pages,
            [
                "https://a.example/",
                "https://b.example/",
                "https://c.example/"
            ]
        );
        assert_eq!(kept.profiles, ["default", "work", "default"]);
        assert_eq!((kept.shown, kept.fronts.clone()), (2, vec![1, 2]));
        let parts = by_profile(&kept, |_| true, "default");
        assert_eq!(parts.keys().collect::<Vec<_>>(), ["default", "work"]);
        assert_eq!(parts["default"].ranks, [0, 2]);
        assert_eq!(parts["work"].ranks, [1]);
        assert_eq!(parts["work"].pages.pages, ["https://b.example/"]);
        assert_eq!(parts["work"].pages.profiles, ["work"]);
        // A layout from before names no profiles: its pages are of the usual one.
        let old = SavedBrowser {
            profiles: Vec::new(),
            ..kept
        };
        let parts = by_profile(&old, |_| true, "other");
        assert_eq!(parts.keys().collect::<Vec<_>>(), ["other"]);
        assert_eq!(parts["other"].ranks, [0, 1, 2]);
    }
}
