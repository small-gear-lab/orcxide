// The list, its search and filter, the details and the words of a deletion follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/skills/SkillsPage.tsx
//   src/renderer/src/components/skills/catalog/SkillDetailDialog.tsx
//   src/renderer/src/components/skills/catalog/SkillRow.tsx
//   src/renderer/src/components/skills/catalog/SkillsFilterToolbar.tsx
//   src/renderer/src/components/skills/catalog/SkillsSourcesPopover.tsx
//   src/renderer/src/components/skills/catalog/skill-agent-filter.ts
//   src/renderer/src/components/skills/catalog/skills-filter.ts
//   src/renderer/src/components/skills/catalog/skills-page-states.tsx
//   src/renderer/src/components/skills/deletion/skill-delete-copy.ts
// and the deletion of several that are picked, at commit 482c3f763:
//   src/renderer/src/components/skills/catalog/SkillsSelectionHeader.tsx
//   src/renderer/src/components/skills/catalog/skill-selection.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The skills of the agents.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::confirm::{Choice, Confirmation, Line};
use super::page::nothing;
use crate::cli::bundled::{self, Action, BUNDLED, Bundled, Place};
use crate::i18n::{tr, trf};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    Deletion, SHARED_OWNER, Skill, SourceKind, remove_skill, skill_deletion, skills, sources,
};

use super::{Overlay, Workbench};

/// The list that is shown.
#[derive(Default)]
pub(super) struct Skills {
    /// The skills of orcxide that are out of date.
    pub(super) freshness: super::skill_freshness::Freshness,
    /// How each installed skill of orcxide is, by its directory.
    states: BTreeMap<PathBuf, (&'static str, Action)>,
    pub(super) found: Vec<Skill>,
    /// What is typed to find one.
    pub(super) search: Option<(Entity<InputState>, Subscription)>,
    /// Only those in the folders of this agent.
    agent: Option<&'static str>,
    /// Only those from here.
    kind: Option<SourceKind>,
    /// The list of the folders that are looked in is open.
    folders: bool,
    /// The one whose details are shown, by its directory.
    opened: Option<PathBuf>,
    /// Those that are picked to be deleted together, by their directory.
    picked: BTreeSet<PathBuf>,
    said: Option<SharedString>,
}

/// Whether it has every word of `sought`, is in a folder of `agent` and comes from `kind`.
fn shown(skill: &Skill, sought: &str, agent: Option<&str>, kind: Option<SourceKind>) -> bool {
    let text = format!(
        "{}\n{}\n{}\n{}\n{}",
        skill.name,
        skill.description,
        skill.source,
        skill.path.display(),
        skill.reader.name()
    )
    .to_lowercase();
    agent.is_none_or(|agent| skill.agents.contains(&agent))
        && kind.is_none_or(|kind| skill.kind == kind)
        && sought
            .to_lowercase()
            .split_whitespace()
            .all(|word| text.contains(word))
}

const fn kind_name(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Home => "Home",
        SourceKind::Repo => "Workspace",
        SourceKind::Bundled => "Bundled",
        SourceKind::Plugin => "Plugin",
    }
}

/// What the agent with this id is called: as in the list of agents, else as it calls itself.
fn owner_name(agent: &str) -> &str {
    if agent == SHARED_OWNER {
        return tr("Shared (.agents)");
    }
    if let Some(known) = orcxide_core::AGENTS.iter().find(|one| one.id == agent) {
        return known.name;
    }
    match agent {
        "continue" => "Continue",
        "trae" => "Trae",
        "aug" => "Augment",
        "zcode" => "ZCode",
        "codebuddy" => "CodeBuddy",
        "kiro" => "Kiro",
        "openclaude" => "OpenClaude",
        "hermes" => "Hermes",
        other => other,
    }
}

/// The agents that hold a skill and how many each, the one with most first.
fn owners(found: &[Skill]) -> Vec<(&'static str, usize)> {
    let mut counts: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::default();
    for agent in found.iter().flat_map(|skill| &skill.agents) {
        *counts.entry(agent).or_default() += 1;
    }
    let mut counts: Vec<(&'static str, usize)> = counts.into_iter().collect();
    counts.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| owner_name(a.0).cmp(owner_name(b.0)))
    });
    counts
}

fn whose(skill: &Skill) -> String {
    format!("{} · {}", skill.reader.name(), skill.source)
}

/// What deleting takes away, as a line of the question.
fn loss(lost: &Deletion) -> Line {
    match lost {
        Deletion::Link(target) => Line::Text(trf(
            "Removes the link. The skill itself stays at {}.",
            &[&target.display().to_string()],
        )),
        Deletion::Folder(files) => Line::Warning(trf(
            "Removes the folder and its {} files for good.",
            &[&files.to_string()],
        )),
    }
}

/// The links to the folder that is deleted stay, and lead nowhere then.
fn left_behind(skill: &Skill, lost: &Deletion) -> Option<Line> {
    let linked: Vec<String> = skill
        .linked
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    (matches!(lost, Deletion::Folder(_)) && !linked.is_empty()).then(|| {
        Line::Warning(trf(
            "Links to it stay and lead nowhere: {}",
            &[&linked.join(", ")],
        ))
    })
}

/// What the pill says of a copy.
pub(super) const fn state_name(action: Action) -> &'static str {
    match action {
        Action::Update => "Update available",
        Action::Modified => "Review skill",
        Action::Current => "Up to date",
        Action::Install => "Not installed",
        Action::Linked => "Installed",
    }
}

fn text_button(id: &'static str, at: usize, label: &'static str) -> Stateful<Div> {
    div()
        .id((id, at))
        .debug_selector(move || format!("{id}-{at}"))
        .px_2()
        .cursor_pointer()
        .child(tr(label))
}

impl Workbench {
    pub(super) fn toggle_skills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Skills);
        self.cleanup = None;
        if self.overlay == Some(Overlay::Skills) {
            self.skills = super::skills::Skills::default();
            self.read_skills();
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search skills")));
            let typed = cx.subscribe(&input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.skills.search = Some((input, typed));
        }
        self.focus_active(window, cx);
    }

    /// A few small files: read where they are asked for.
    fn read_skills(&mut self) {
        let Some(roots) = &self.skill_roots else {
            return;
        };
        let project = self.workspace().path.clone();
        self.skills.found = skills(roots, project.as_deref());
        let all: Vec<_> = BUNDLED.iter().collect();
        self.skills.states = bundled::plan(&all, &[roots.shared.clone(), roots.claude.clone()])
            .into_iter()
            .filter(|place| place.action != Action::Install)
            .map(|place| (place.directory, (place.name, place.action)))
            .collect();
    }

    fn skill_at(&self, path: &std::path::Path) -> Option<&Skill> {
        self.skills.found.iter().find(|skill| skill.path == path)
    }

    /// Ask before a skill is deleted, naming what that takes away.
    pub(super) fn ask_to_delete_skill(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(skill) = self.skill_at(path) else {
            return;
        };
        let lost = match skill_deletion(skill) {
            Ok(lost) => lost,
            Err(error) => {
                self.skills.said = Some(error.to_string().into());
                cx.notify();
                return;
            }
        };
        let skill = skill.clone();
        let mut lines = vec![Line::Text(skill.path.display().to_string()), loss(&lost)];
        lines.extend(left_behind(&skill, &lost));
        let title = trf("Delete {}?", &[&skill.name]);
        let delete = Choice::new(
            "confirm-delete-skill",
            "Delete",
            true,
            move |this, _, cx| this.delete_skills(std::slice::from_ref(&skill), cx),
        );
        let asked = Confirmation::new(title, lines, vec![delete], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Ask once before the picked skills are deleted, naming each and what goes with it.
    fn ask_to_delete_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.skills.found.iter();
        let picked: Vec<Skill> = picked
            .filter(|skill| self.skills.picked.contains(&skill.path))
            .cloned()
            .collect();
        let mut lines = Vec::new();
        let mut deleted = Vec::new();
        for skill in picked {
            match skill_deletion(&skill) {
                Ok(lost) => {
                    lines.push(Line::Item(skill.path.display().to_string()));
                    lines.push(loss(&lost));
                    lines.extend(left_behind(&skill, &lost));
                    deleted.push(skill);
                }
                Err(error) => lines.push(Line::Text(error.to_string())),
            }
        }
        if deleted.is_empty() {
            return;
        }
        let title = trf("Delete {} skills?", &[&deleted.len().to_string()]);
        let delete = Choice::new(
            "confirm-delete-skills",
            "Delete",
            true,
            move |this, _, cx| {
                this.delete_skills(&deleted, cx);
            },
        );
        let asked = Confirmation::new(title, lines, vec![delete], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn delete_skills(&mut self, asked: &[Skill], cx: &mut Context<Self>) {
        let mut said = None;
        for skill in asked {
            // What was looked at, and nothing that took its place since.
            self.read_skills();
            if self.skill_at(&skill.path) == Some(skill) {
                if let Err(error) = remove_skill(skill) {
                    said = Some(error.to_string().into());
                }
            } else {
                said = Some(
                    tr("This skill changed since the list was loaded — refresh and try again")
                        .into(),
                );
            }
            self.skills.picked.remove(&skill.path);
        }
        self.skills.said = said;
        self.read_skills();
        cx.notify();
    }

    pub(super) fn skills_view(&self, cx: &Context<Self>) -> AnyElement {
        let sought = self
            .skills
            .search
            .as_ref()
            .map_or_else(String::new, |(input, _)| input.read(cx).value().to_string());
        let listed: Vec<&Skill> = self
            .skills
            .found
            .iter()
            .filter(|skill| shown(skill, &sought, self.skills.agent, self.skills.kind))
            .collect();
        let empty = if self.skills.found.is_empty() {
            Some(tr("No skills. `orcxide skill add DIRECTORY` adds one."))
        } else if listed.is_empty() {
            Some(tr("No skill matches the current search and filters."))
        } else {
            None
        };
        let rows = listed
            .iter()
            .enumerate()
            .map(|(at, skill)| self.skill_row(at, skill, cx));
        div()
            .id("skills")
            .map(|page| Self::searched_page(page, cx))
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_sm()
            .child(Self::page_heading(tr("Skills"), listed.len(), cx))
            .child(self.skill_toolbar(cx))
            .child(self.skill_filters(cx))
            .children(self.skills.folders.then(|| self.skill_folders(cx)))
            .children(self.skills.said.clone())
            .children(empty.map(|said| nothing(said, cx)))
            .child(
                div()
                    .id("skill-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    fn skill_toolbar(&self, cx: &Context<Self>) -> Div {
        let looked = self
            .skill_sources()
            .iter()
            .filter(|s| s.path.is_dir())
            .count();
        let said = if looked == 1 {
            "{} source"
        } else {
            "{} sources"
        };
        let folders = div()
            .id("skill-folders")
            .debug_selector(|| "skill-folders".to_owned())
            .px_2()
            .cursor_pointer()
            .child(trf(said, &[&looked.to_string()]))
            .on_click(cx.listener(|this, _, _, cx| {
                this.skills.folders = !this.skills.folders;
                cx.notify();
            }));
        let refresh =
            text_button("skills-refresh", 0, "Refresh").on_click(cx.listener(|this, _, _, cx| {
                this.read_skills();
                cx.notify();
            }));
        div()
            .flex()
            .items_center()
            .gap_2()
            .children(
                self.skills
                    .search
                    .as_ref()
                    .map(|(input, _)| div().w_64().child(Input::new(input))),
            )
            .child(folders)
            .child(refresh)
            .children(self.picked_actions(cx))
            .child(
                div().flex_1().flex().justify_end().child(
                    text_button("skills-bundled", 0, "Install orcxide skills").on_click(
                        cx.listener(|this, _, window, cx| this.install_bundled(window, cx)),
                    ),
                ),
            )
    }

    /// The chips that narrow the list: where a skill comes from, and whose folder it is in.
    fn skill_filters(&self, cx: &Context<Self>) -> Div {
        let found = &self.skills.found;
        let chip = |id: &'static str, at: usize, said: String, on: bool| {
            div()
                .id((id, at))
                .debug_selector(move || format!("{id}-{at}"))
                .px_2()
                .py_0p5()
                .rounded_md()
                .cursor_pointer()
                .when(on, |chip| {
                    chip.bg(cx.theme().secondary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .child(said)
        };
        let kinds = [
            None,
            Some(SourceKind::Home),
            Some(SourceKind::Repo),
            Some(SourceKind::Bundled),
            Some(SourceKind::Plugin),
        ];
        let kinds = kinds.into_iter().enumerate().map(|(at, kind)| {
            let count = found.iter().filter(|s| kind.is_none_or(|k| s.kind == k));
            let name = tr(kind.map_or("All", kind_name));
            let said = format!("{name} {}", count.count());
            chip("skill-kind", at, said, kind == self.skills.kind).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.skills.kind = kind;
                    cx.notify();
                },
            ))
        });
        let all = std::iter::once((None, tr("All agents").to_owned()));
        let owners = owners(found)
            .into_iter()
            .map(|(agent, count)| (Some(agent), format!("{} {count}", owner_name(agent))));
        let agents = all.chain(owners).enumerate().map(|(at, (agent, said))| {
            chip("skill-reader", at, said, agent == self.skills.agent).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.skills.agent = agent;
                    cx.notify();
                },
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().flex_wrap().gap_1().children(kinds))
            .child(div().flex().flex_wrap().gap_1().children(agents))
    }

    fn skill_sources(&self) -> Vec<orcxide_core::SkillSource> {
        let project = self.workspace().path.as_deref();
        self.skill_roots
            .as_ref()
            .map_or_else(Vec::new, |roots| sources(roots, project))
    }

    /// Every folder that is looked in, with how many skills it holds.
    fn skill_folders(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut all = self.skill_sources();
        all.sort_by_key(|source| source.label.to_lowercase());
        let rows = all.into_iter().map(|source| {
            let status = if source.path.is_dir() {
                let held = self.skills.found.iter();
                held.filter(|skill| skill.path.starts_with(&source.path))
                    .count()
                    .to_string()
            } else {
                tr("Folder not found").to_owned()
            };
            div()
                .py_0p5()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().truncate().child(source.label))
                        .child(div().text_color(muted).child(status)),
                )
                .child(
                    div()
                        .truncate()
                        .text_color(muted)
                        .child(source.path.display().to_string()),
                )
        });
        div()
            .id("skill-folder-list")
            .max_h(px(240.))
            .overflow_y_scroll()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Skill folders")),
            )
            .children(rows)
    }

    /// What can be done with the picked skills.
    fn picked_actions(&self, cx: &Context<Self>) -> Option<Div> {
        let count = self.skills.picked.len();
        (count > 0).then(|| {
            let delete = div()
                .id("skills-delete-picked")
                .debug_selector(|| "skills-delete-picked".to_owned())
                .px_2()
                .cursor_pointer()
                .text_color(cx.theme().danger)
                .child(trf("Delete {} skills", &[&count.to_string()]))
                .on_click(cx.listener(|this, _, window, cx| this.ask_to_delete_picked(window, cx)));
            let clear = text_button("skills-clear", 0, "Clear selection").on_click(cx.listener(
                |this, _, _, cx| {
                    this.skills.picked.clear();
                    cx.notify();
                },
            ));
            div().flex().gap_2().child(delete).child(clear)
        })
    }

    /// Install the skills that orcxide brings; those changed by hand only when that is confirmed.
    pub(super) fn install_bundled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.install_skills(&BUNDLED.iter().collect::<Vec<_>>(), window, cx);
    }

    /// The same for the skills of `all`.
    pub(super) fn install_skills(
        &mut self,
        all: &[&'static Bundled],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(roots) = &self.skill_roots else {
            return;
        };
        let places = bundled::plan(all, &[roots.shared.clone(), roots.claude.clone()]);
        let backups = bundled::backups(roots).display().to_string();
        let (changed, others): (Vec<Place>, Vec<Place>) = places
            .into_iter()
            .partition(|place| place.action == Action::Modified);
        self.write_bundled(&others, cx);
        if changed.is_empty() {
            return;
        }
        let mut lines = vec![Line::Text(trf(
            "These skills were changed by hand. The changed copies are moved to {} before they are replaced.",
            &[&backups],
        ))];
        lines.extend(
            changed
                .iter()
                .map(|place| Line::Warning(place.directory.join("SKILL.md").display().to_string())),
        );
        let replace = Choice::new(
            "confirm-replace-skills",
            "Replace",
            true,
            move |this, _, cx| this.write_bundled(&changed, cx),
        );
        let title = tr("Replace the changed skills?").to_owned();
        let asked = Confirmation::new(title, lines, vec![replace], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    pub(super) fn write_bundled(&mut self, places: &[Place], cx: &mut Context<Self>) {
        let Some(roots) = &self.skill_roots else {
            return;
        };
        let backups = bundled::backups(roots);
        let mut moved = Vec::new();
        let failed = places
            .iter()
            .filter(|place| place.action != Action::Current)
            .find_map(|place| match bundled::write(place, &backups) {
                Ok(kept) => {
                    moved.extend(kept);
                    None
                }
                Err(error) => Some(error),
            })
            .or_else(|| bundled::link(roots, places).err());
        let mut said = failed.map_or_else(
            || tr("The orcxide skills are installed.").to_owned(),
            |error| error.to_string(),
        );
        for path in moved {
            said.push('\n');
            said.push_str(&trf(
                "Old copy moved to: {}",
                &[&path.display().to_string()],
            ));
        }
        self.skills.said = Some(said.into());
        self.read_skills();
        self.look_for_skills();
        cx.notify();
    }

    /// The status pill of a skill of orcxide, with what leads to its places.
    fn skill_state(&self, at: usize, skill: &Skill, cx: &Context<Self>) -> Option<Div> {
        let (name, action) = std::iter::once(&skill.path)
            .chain(&skill.linked)
            .find_map(|path| self.skills.states.get(path))
            .copied()?;
        let details =
            (action != Action::Linked).then(|| {
                text_button("skill-state", at, "Details").on_click(cx.listener(
                    move |this, _, window, cx| this.ask_about_skill_places(name, window, cx),
                ))
            });
        let color = match action {
            Action::Update | Action::Modified => cx.theme().warning,
            Action::Install | Action::Current | Action::Linked => cx.theme().success,
        };
        Some(
            div()
                .flex()
                .flex_none()
                .gap_2()
                .child(
                    div()
                        .px_1()
                        .rounded_md()
                        .border_1()
                        .border_color(color)
                        .text_color(color)
                        .child(tr(state_name(action))),
                )
                .children(details),
        )
    }

    /// One skill, with its details under it while they are open.
    fn skill_row(&self, at: usize, skill: &Skill, cx: &Context<Self>) -> AnyElement {
        let opened = self.skills.opened.as_ref() == Some(&skill.path);
        let path = skill.path.clone();
        let picked = self.skills.picked.contains(&skill.path);
        let chosen = skill.path.clone();
        // What a repository, a plugin or an agent brings is not the user's to delete.
        let pick = div()
            .id(("skill-pick", at))
            .debug_selector(move || format!("skill-pick-{at}"))
            .w_4()
            .when(skill.deletable(), |pick| {
                pick.cursor_pointer()
                    .child(if picked { "☑" } else { "☐" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.skills.picked.remove(&chosen) {
                            this.skills.picked.insert(chosen.clone());
                        }
                        cx.notify();
                    }))
            });
        let line = div()
            .flex()
            .gap_3()
            .whitespace_nowrap()
            .child(pick)
            .child(skill.name.clone())
            .child(div().opacity(0.6).child(whose(skill)))
            .children(self.skill_state(at, skill, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(skill.description.clone()),
            )
            .child(
                text_button("skill-details", at, "View details").on_click(cx.listener(
                    move |this, _, _, cx| {
                        let open = this.skills.opened.as_ref() != Some(&path);
                        this.skills.opened = open.then(|| path.clone());
                        cx.notify();
                    },
                )),
            );
        let workbench = cx.entity().downgrade();
        let (menu_path, deletable) = (skill.path.clone(), skill.deletable());
        div()
            .id(("skill-row", at))
            .py_1()
            .child(line)
            .children(opened.then(|| Self::skill_details(at, skill, cx)))
            .context_menu(move |menu, _, _| {
                let (details, deleted) = (menu_path.clone(), menu_path.clone());
                let (opened, asked) = (workbench.clone(), workbench.clone());
                let (file, path) = (menu_path.join("SKILL.md"), menu_path.display().to_string());
                let menu = menu
                    .item(
                        PopupMenuItem::new(tr("View details")).on_click(move |_, _, cx| {
                            let _ = opened.update(cx, |this, cx| {
                                this.skills.opened = Some(details.clone());
                                cx.notify();
                            });
                        }),
                    )
                    .item(
                        PopupMenuItem::new(tr("Reveal file"))
                            .on_click(move |_, _, cx| cx.reveal_path(&file)),
                    )
                    .item(
                        PopupMenuItem::new(tr("Copy path")).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                        }),
                    );
                if !deletable {
                    return menu;
                }
                menu.separator()
                    .item(
                        PopupMenuItem::new(tr("Delete…")).on_click(move |_, window, cx| {
                            let _ = asked.update(cx, |this, cx| {
                                this.ask_to_delete_skill(&deleted, window, cx);
                            });
                        }),
                    )
            })
            .into_any_element()
    }

    fn skill_details(at: usize, skill: &Skill, cx: &Context<Self>) -> Div {
        let description = if skill.description.is_empty() {
            tr("No description found.").to_owned()
        } else {
            skill.description.clone()
        };
        let file = skill.path.join("SKILL.md");
        let path = skill.path.display().to_string();
        let (copied, deleted) = (path.clone(), skill.path.clone());
        let revealed = file.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .m_1()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .child(description)
            .child(div().text_color(cx.theme().muted_foreground).child(path))
            .child(
                div()
                    .flex()
                    .child(text_button("skill-open", at, "Open").on_click(cx.listener(
                        move |this, _, window, cx| this.open_file(&file, None, window, cx),
                    )))
                    .child(
                        text_button("skill-reveal", at, "Reveal file")
                            .on_click(move |_, _, cx| cx.reveal_path(&revealed)),
                    )
                    .child(
                        text_button("skill-copy", at, "Copy path").on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        }),
                    )
                    .children(skill.deletable().then(|| {
                        text_button("skill-remove", at, "Delete…").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.ask_to_delete_skill(&deleted, window, cx);
                            },
                        ))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Skill, SourceKind, shown};
    use orcxide_core::Reader;

    #[test]
    fn every_word_the_agent_and_the_kind_must_fit() {
        let skill = Skill {
            name: "Review".to_owned(),
            description: "Look at a change".to_owned(),
            path: "/s/review".into(),
            reader: Reader::Claude,
            of_project: false,
            kind: SourceKind::Home,
            source: "Claude Code home".to_owned(),
            agents: vec!["claude"],
            linked: Vec::new(),
        };
        assert!(shown(&skill, "", None, None));
        assert!(shown(
            &skill,
            "change REVIEW",
            Some("claude"),
            Some(SourceKind::Home)
        ));
        // The folder it is in and its path are looked through too.
        assert!(shown(&skill, "home /s/", None, None));
        assert!(!shown(&skill, "review deploy", None, None));
        assert!(!shown(&skill, "", Some("codex"), None));
        assert!(!shown(&skill, "", None, Some(SourceKind::Plugin)));
    }
}
