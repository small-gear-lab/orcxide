// The settings of the members of a project follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/renderer/src/components/settings/repository/project/ProjectMembersSection.tsx
//   src/renderer/src/components/settings/repository/project/ProjectMembersAddMenu.tsx
//   src/renderer/src/components/settings/repository/project/ProjectMemberCard.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Repositories & folders" in the settings of a project.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Folder, Project, ProjectMember, scan_folder};

use super::super::Workbench;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// What is shown of a member besides its settings, and the fields of a repository.
struct Card {
    /// The remote and the base branch.
    fields: Option<[Entity<InputState>; 2]>,
    /// The host and the path of its `origin`.
    origin: Option<(String, String)>,
    _typed: Vec<Subscription>,
}

/// The cards of the project that is edited.
#[derive(Default)]
pub(in crate::workbench) struct MemberCards {
    cards: BTreeMap<PathBuf, Card>,
    /// What the last addition did.
    notice: Option<SharedString>,
}

/// The members as they are listed: the project itself first, which anchors it.
pub(in crate::workbench) fn listed_members(project: &Project) -> Vec<ProjectMember> {
    let repository = &project.repository;
    let members = &repository.settings.members;
    let own = members.iter().find(|m| m.path == repository.path);
    let anchor = own.cloned().unwrap_or_else(|| ProjectMember {
        path: repository.path.clone(),
        name: repository.name.clone(),
        folder: repository.folder,
        ..ProjectMember::default()
    });
    let others = members.iter().filter(|m| m.path != repository.path);
    std::iter::once(anchor).chain(others.cloned()).collect()
}

/// What is to be kept of `members`: the project itself needs no entry that says nothing.
fn kept(anchor: &Path, mut members: Vec<ProjectMember>) -> Vec<ProjectMember> {
    members.retain(|m| m.path != anchor || m.remote.is_some() || m.base.is_some());
    members
}

/// The host of a remote as Orca names it, the repository, and the page of it.
fn recognized((host, path): &(String, String)) -> (String, String, Option<String>) {
    let host = host.to_lowercase();
    let slug = path.trim_matches('/').trim_end_matches(".git").to_owned();
    let url = host.contains('.').then(|| format!("https://{host}/{slug}"));
    let provider = if host == "github.com" || host.ends_with(".github.com") {
        "GitHub"
    } else if host.contains("gitlab") {
        "GitLab"
    } else if host.contains("bitbucket") {
        "Bitbucket"
    } else if host == "dev.azure.com" || host.ends_with(".visualstudio.com") {
        tr("Azure DevOps")
    } else if host == "codeberg.org" {
        "Codeberg"
    } else if host == "git.sr.ht" {
        "SourceHut"
    } else {
        &host
    };
    (provider.to_owned(), slug, url)
}

fn shortened(path: &Path) -> String {
    let full = path.display().to_string();
    match path.strip_prefix("/home") {
        Ok(rest) => {
            let mut rest = rest.components();
            if rest.next().is_none() {
                return full;
            }
            let rest = rest.as_path().display().to_string();
            if rest.is_empty() {
                "~".to_owned()
            } else {
                format!("~/{rest}")
            }
        }
        Err(_) => full,
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().map(|name| name.to_string_lossy());
    name.map_or_else(|| path.display().to_string(), std::borrow::Cow::into_owned)
}

impl Workbench {
    fn edited_project(&self) -> Option<&Project> {
        let repository = &self.project_form.as_ref()?.repository;
        let mut projects = self.sidebar.projects.iter();
        projects.find(|p| &p.repository.path == repository)
    }

    /// Make a card for each of `members` that has none, and read their remotes.
    pub(in crate::workbench) fn member_cards(
        &mut self,
        members: &[ProjectMember],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &mut self.project_form else {
            return;
        };
        let mut new = Vec::new();
        for member in members {
            if form.members.cards.contains_key(&member.path) {
                continue;
            }
            let mut typed = Vec::new();
            let fields = (!member.folder).then(|| {
                [
                    (member.remote.clone(), "origin"),
                    (member.base.clone(), "Default"),
                ]
                .map(|(value, placeholder)| {
                    let field = cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(tr(placeholder))
                            .default_value(value.unwrap_or_default())
                    });
                    typed.push(
                        cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                                this.commit_members(window, cx);
                            }
                        }),
                    );
                    field
                })
            });
            if !member.folder {
                new.push(member.path.clone());
            }
            let card = Card {
                fields,
                origin: None,
                _typed: typed,
            };
            form.members.cards.insert(member.path.clone(), card);
        }
        if new.is_empty() {
            return;
        }
        let reading = cx.background_spawn(async move {
            new.into_iter()
                .filter_map(|path| Some((orcxide_core::origin_remote(&path)?, path)))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = &mut this.project_form {
                    for (origin, path) in read {
                        if let Some(card) = form.members.cards.get_mut(&path) {
                            card.origin = Some(origin);
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `members` with the remote and the base that are typed.
    pub(in crate::workbench) fn typed_members(
        cards: &MemberCards,
        anchor: &Path,
        members: Vec<ProjectMember>,
        cx: &App,
    ) -> Vec<ProjectMember> {
        let typed = |field: &Entity<InputState>| {
            Some(field.read(cx).value().trim().to_owned()).filter(|value| !value.is_empty())
        };
        let members = members.into_iter().map(|mut member| {
            let card = cards.cards.get(&member.path);
            if let Some([remote, base]) = card.and_then(|card| card.fields.as_ref()) {
                member.remote = typed(remote);
                member.base = typed(base);
            }
            member
        });
        kept(anchor, members.collect())
    }

    /// The members are saved as they are changed, not with the rest of the form.
    fn save_members(
        &mut self,
        members: Vec<ProjectMember>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.edited_project() else {
            return;
        };
        if project.repository.settings.members == members {
            return;
        }
        let mut settings = project.repository.settings.clone();
        settings.members = members;
        let change = Change::Configure {
            repository: project.repository.path.clone(),
            name: project.repository.name.clone(),
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    /// The project that is edited, its path and its members as their cards have them.
    fn edited_members(&self, cx: &App) -> Option<(PathBuf, Vec<ProjectMember>)> {
        let cards = &self.project_form.as_ref()?.members;
        let project = self.edited_project()?;
        let anchor = project.repository.path.clone();
        let members = Self::typed_members(cards, &anchor, listed_members(project), cx);
        Some((anchor, members))
    }

    fn commit_members(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some((_, members)) = self.edited_members(cx) {
            self.save_members(members, window, cx);
        }
    }

    fn add_members(
        &mut self,
        added: Vec<ProjectMember>,
        notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((anchor, mut members)) = self.edited_members(cx) else {
            return;
        };
        for member in added {
            if member.path != anchor && !members.iter().any(|m| m.path == member.path) {
                members.push(member);
            }
        }
        self.member_cards(&members, window, cx);
        if let Some(form) = &mut self.project_form {
            form.members.notice = notice.map(SharedString::from);
        }
        self.save_members(members, window, cx);
        cx.notify();
    }

    pub(super) fn remove_member(&mut self, path: &Path, window: &Window, cx: &mut Context<Self>) {
        let Some((anchor, mut members)) = self.edited_members(cx) else {
            return;
        };
        if path == anchor {
            return;
        }
        members.retain(|member| member.path != path);
        if let Some(form) = &mut self.project_form {
            form.members.cards.remove(path);
        }
        self.save_members(members, window, cx);
    }

    /// The member that the directory at `path` is.
    pub(super) fn member_at(&self, path: PathBuf) -> ProjectMember {
        let mut projects = self.sidebar.projects.iter();
        let known = projects.find(|p| p.repository.path == path);
        ProjectMember {
            name: known.map_or_else(|| file_name(&path), |p| p.repository.name.clone()),
            folder: !path.join(".git").exists(),
            path,
            ..ProjectMember::default()
        }
    }

    /// Add a directory of the disk, whatever it holds.
    pub(super) fn add_member_from_disk(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let listed = self.edited_project().map_or_default(listed_members);
        if listed.iter().any(|member| member.path == path) {
            return;
        }
        let member = self.member_at(path);
        let notice = (!member.folder).then(|| {
            trf(
                "Detected a Git repository and added {} as Git",
                &[&member.name],
            )
        });
        self.add_members(vec![member], notice, window, cx);
    }

    fn browse_for_member(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(path) = paths.into_iter().next() {
                    this.add_member_from_disk(path, window, cx);
                }
            });
        })
        .detach();
    }

    /// "Scan folder for repositories…": those under the folder that are no member yet.
    pub(super) fn scan_for_members(&self, window: &Window, cx: &Context<Self>) {
        let Some(project) = self.edited_project() else {
            return;
        };
        let folder = project.repository.path.clone();
        let scanning = cx.background_spawn({
            let folder = folder.clone();
            async move { scan_folder(&folder, &AtomicBool::new(false)) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = scanning.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(project) = this
                    .edited_project()
                    .filter(|p| p.repository.path == folder)
                else {
                    return;
                };
                let listed = listed_members(project);
                let Folder::Plain { repositories, .. } = found else {
                    return;
                };
                let added: Vec<ProjectMember> = repositories
                    .into_iter()
                    .filter(|path| !listed.iter().any(|member| member.path == *path))
                    .map(|path| this.member_at(path))
                    .collect();
                let count = added.len();
                let notice = match count {
                    0 => tr("No new repositories found in folder").to_owned(),
                    1 => trf("Added {} repository from folder", &["1"]),
                    _ => trf("Added {} repositories from folder", &[&count.to_string()]),
                };
                this.add_members(added, Some(notice), window, cx);
            });
        })
        .detach();
    }

    /// The "Add" menu of the section.
    fn add_member_menu(&self, project: &Project, cx: &Context<Self>) -> impl IntoElement + use<> {
        let listed = listed_members(project);
        let available: Vec<(PathBuf, String, bool)> = self
            .sidebar
            .projects
            .iter()
            .map(|p| &p.repository)
            .filter(|r| !listed.iter().any(|member| member.path == r.path))
            .map(|r| (r.path.clone(), r.name.clone(), r.folder))
            .collect();
        let folder = project.repository.folder;
        let workbench = cx.weak_entity();
        Button::new("add-member")
            .debug_selector(|| "add-member".to_owned())
            .label(tr("Add"))
            .dropdown_caret(true)
            .small()
            .dropdown_menu(move |menu, window, cx| {
                let browse = workbench.clone();
                let mut menu = menu.item(
                    PopupMenuItem::new(tr("Add repository or folder from disk…"))
                        .icon(IconName::FolderPlus)
                        .on_click(move |_, window, cx| {
                            let _ = browse.update(cx, |_, cx| {
                                Self::browse_for_member(window, cx);
                            });
                        }),
                );
                if folder {
                    let scan = workbench.clone();
                    menu = menu.item(
                        PopupMenuItem::new(tr("Scan folder for repositories…")).on_click(
                            move |_, window, cx| {
                                let _ = scan.update(cx, |this, cx| {
                                    this.scan_for_members(window, cx);
                                });
                            },
                        ),
                    );
                }
                if available.is_empty() {
                    return menu;
                }
                let (available, workbench) = (available.clone(), workbench.clone());
                menu.separator().submenu(
                    tr("Link existing repository"),
                    window,
                    cx,
                    move |menu, _, _| {
                        available.iter().fold(menu, |menu, (path, name, folder)| {
                            let (link, path) = (workbench.clone(), path.clone());
                            let (name, folder) = (name.clone(), *folder);
                            let icon = if folder {
                                IconName::Folder
                            } else {
                                IconName::GitBranch
                            };
                            let item = PopupMenuItem::new(name.clone()).icon(icon);
                            menu.item(item.on_click(move |_, window, cx| {
                                let member = ProjectMember {
                                    path: path.clone(),
                                    name: name.clone(),
                                    folder,
                                    ..ProjectMember::default()
                                };
                                let _ = link.update(cx, |this, cx| {
                                    this.add_members(vec![member], None, window, cx);
                                });
                            }))
                        })
                    },
                )
            })
    }

    pub(in crate::workbench) fn members_section(
        &self,
        cards: &MemberCards,
        project: &Project,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let head = div()
            .flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Repositories & folders")),
                    )
                    .child(div().text_color(muted).child(tr(
                        "New workspaces include these members. Changes in linked folders are shared.",
                    ))),
            )
            .child(self.add_member_menu(project, cx));
        let members = listed_members(project);
        let alone = members.len() <= 1;
        let rows = members.iter().enumerate().map(|(at, member)| {
            let anchor = member.path == project.repository.path;
            let card = cards.cards.get(&member.path);
            Self::member_card(at, member, card, anchor, alone, cx)
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(head)
            .child(
                div()
                    .id("members")
                    .flex()
                    .flex_col()
                    .gap_2()
                    // Past five the cards scroll under the header.
                    .when(members.len() > 5, |d| d.max_h(px(544.)).overflow_y_scroll())
                    .children(rows),
            )
            .children(
                cards
                    .notice
                    .clone()
                    .map(|notice| div().text_color(muted).child(notice)),
            )
    }

    fn member_card(
        at: usize,
        member: &ProjectMember,
        card: Option<&Card>,
        anchor: bool,
        alone: bool,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let badge = |label: &'static str| {
            div()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .text_color(muted)
                .text_xs()
                .child(tr(label))
        };
        let origin = card
            .and_then(|card| card.origin.as_ref())
            .map(recognized)
            .map(|(provider, slug, url)| {
                let slug = div()
                    .id(("member-remote", at))
                    .truncate()
                    .child(format!("{provider} · {slug}"));
                match url {
                    Some(url) => slug
                        .cursor_pointer()
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .into_any_element(),
                    None => slug.into_any_element(),
                }
            });
        let origin = origin.or_else(|| {
            (!member.folder).then(|| {
                div()
                    .child(tr("Local Git repository (no remote)"))
                    .into_any_element()
            })
        });
        let fields = card.and_then(|card| card.fields.as_ref());
        let fields = fields.map(|fields| Self::member_defaults(fields, cx));
        let remove = Self::member_removal(at, &member.path, anchor, alone, cx);
        let icon = if member.folder {
            IconName::Folder
        } else {
            IconName::GitBranch
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .child(Icon::new(icon).size_4())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(member.name.clone())
                            .child(badge(if member.folder { "Folder" } else { "Git" }))
                            .children(anchor.then(|| badge("Initial"))),
                    )
                    .children(origin.map(|line| div().text_color(muted).text_xs().child(line)))
                    .child(
                        div()
                            .truncate()
                            .text_color(muted)
                            .text_xs()
                            .child(shortened(&member.path)),
                    )
                    .children(fields),
            )
            .child(remove)
    }

    /// The remote and the base branch of the new worktrees of a repository.
    fn member_defaults(fields: &[Entity<InputState>; 2], cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let [remote, base] = fields;
        let field = |label: &'static str, input: &Entity<InputState>, width: f32| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().text_color(muted).child(tr(label)))
                .child(div().w(px(width)).child(Input::new(input).xsmall()))
        };
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(field("Remote", remote, 96.))
            .child(field("Base branch", base, 128.))
    }

    /// The button that takes a member out, or why it cannot.
    fn member_removal(
        at: usize,
        path: &Path,
        anchor: bool,
        alone: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let reason = if anchor {
            Some("The initial repository anchors this project and cannot be removed.")
        } else if alone {
            Some("A project must include at least one repository or folder.")
        } else {
            None
        };
        let path = path.to_owned();
        let remove = div()
            .id(("remove-member", at))
            .debug_selector(move || format!("remove-member-{at}"))
            .flex_none()
            .child(Icon::new(IconName::Trash).size_3p5());
        match reason {
            Some(reason) => remove
                .text_color(muted.opacity(0.4))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tr(reason)).build(window, cx)
                }),
            None => remove
                .cursor_pointer()
                .text_color(muted)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.remove_member(&path, window, cx);
                })),
        }
    }
}
