// The button that shares a file, what it asks first and its wording follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/artifacts/ArtifactPublishButton.tsx
//   src/renderer/src/components/artifacts/ArtifactPublishedLinkPanel.tsx
//   src/renderer/src/components/artifacts/artifact-publish-flow.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Sharing the file that is shown by a link.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::file_view::FileView;
use crate::artifacts::{Change, Sharing, content_type};
use crate::i18n::{tr, trf};

#[derive(Default)]
pub(super) struct Artifacts {
    /// The address of the service, as it was written in the settings.
    url: String,
    /// Where the published files are noted.
    records: Option<PathBuf>,
    links: BTreeMap<PathBuf, String>,
    busy: bool,
    /// The page of what was published.
    pub(super) listed: super::artifacts_page::Listed,
}

/// What is asked of the service.
#[derive(Clone, Copy)]
enum Ask {
    Publish,
    Unshare,
}

impl Workbench {
    pub fn set_artifact_service(&mut self, url: String) {
        self.artifacts.url = url;
        self.read_artifact_links();
    }

    pub fn set_artifact_records(&mut self, file: PathBuf) {
        self.artifacts.records = Some(file);
        self.read_artifact_links();
    }

    pub(super) fn sharing(&self) -> Option<Sharing> {
        let records = self.artifacts.records.clone()?;
        let token = self
            .settings_files()?
            .user
            .with_file_name("artifacts-token");
        Sharing::new(&self.artifacts.url, token, records).ok()
    }

    pub(super) fn read_artifact_links(&mut self) {
        self.artifacts.links = self.sharing().map_or_default(|s| s.links());
    }

    /// The buttons in the bar of a file that can be shared.
    pub(super) fn artifact_buttons(&self, file: &FileView, cx: &Context<Self>) -> Vec<AnyElement> {
        if content_type(&file.path).is_none() {
            return Vec::new();
        }
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .child(tr(label))
        };
        if self.artifacts.busy {
            return vec![button("artifact-busy", "Sharing…").into_any_element()];
        }
        let path = file.path.clone();
        let Some(link) = self.artifacts.links.get(&file.path).cloned() else {
            return vec![
                button("artifact-share", "Share as artifact")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_publishing(path.clone(), window, cx);
                    }))
                    .into_any_element(),
            ];
        };
        let unshared = path.clone();
        vec![
            button("artifact-copy", "Copy link")
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                }))
                .into_any_element(),
            button("artifact-update", "Update shared content")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_service(Ask::Publish, path.clone(), window, cx);
                }))
                .into_any_element(),
            button("artifact-unshare", "Unshare")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.confirm_unsharing(unshared.clone(), window, cx);
                }))
                .into_any_element(),
        ]
    }

    fn say_of_file(&mut self, path: &Path, said: String, cx: &mut Context<Self>) {
        if let Some(file) = self.files.iter_mut().find(|file| file.path == path) {
            file.said = Some(said.into());
        }
        cx.notify();
    }

    fn confirm_publishing(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.sharing().is_none() {
            let said = tr("Artifact sharing is not set up. Set artifacts.url in the settings.");
            self.say_of_file(&path, said.to_owned(), cx);
            return;
        }
        let lines = vec![
            Line::Text(
                tr("This publishes the current file at a link anyone with the URL can view.")
                    .to_owned(),
            ),
            Line::Text(self.artifacts.url.clone()),
        ];
        let publish = Choice::new(
            "artifact-generate",
            "Generate link",
            false,
            move |this, window, cx| this.ask_service(Ask::Publish, path.clone(), window, cx),
        );
        self.confirm_artifact(tr("Share as artifact"), lines, publish, window, cx);
    }

    fn confirm_unsharing(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prefs.confirmations.artifacts {
            self.ask_service(Ask::Unshare, path, window, cx);
            return;
        }
        let lines = vec![Line::Text(tr("The link stops working.").to_owned())];
        let unshare = Choice::new(
            "artifact-unshare-confirm",
            "Unshare",
            true,
            move |this, window, cx| this.ask_service(Ask::Unshare, path.clone(), window, cx),
        );
        let ticket = self.next_id();
        let title = tr("Unshare").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![unshare], ticket, cx)
            .skippable("confirmations.artifacts");
        self.ask_confirmation(confirmation, window, cx);
    }

    fn confirm_artifact(
        &mut self,
        title: &str,
        lines: Vec<Line>,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title.to_owned(), lines, vec![choice], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn ask_service(&mut self, ask: Ask, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        let Some(sharing) = self.sharing() else {
            return;
        };
        // What is published is what is on the disk.
        if self
            .files
            .iter()
            .any(|file| file.path == path && file.unsaved(cx))
        {
            self.say_of_file(&path, tr("Save the file first.").to_owned(), cx);
            return;
        }
        if std::mem::replace(&mut self.artifacts.busy, true) {
            return;
        }
        cx.notify();
        let file = path.clone();
        let asked = cx.background_spawn(async move {
            match ask {
                Ask::Publish => sharing.publish(&file).map(|change| match change {
                    Change::Created => tr("Artifact shared").to_owned(),
                    Change::Updated => tr("Artifact updated").to_owned(),
                }),
                Ask::Unshare => sharing
                    .unshare(&file)
                    .map(|()| tr("Artifact unshared").to_owned()),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let answered = asked.await;
            let _ = this.update(cx, |this, cx| {
                this.artifacts.busy = false;
                this.read_artifact_links();
                let said =
                    answered.unwrap_or_else(|error| trf("Could not share artifact: {}", &[&error]));
                this.say_of_file(&path, said, cx);
            });
        })
        .detach();
    }
}
