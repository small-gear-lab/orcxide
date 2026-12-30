// The list, its search and filter, the details and the words of a deletion follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/skills/SkillsPage.tsx
//   src/renderer/src/components/skills/catalog/SkillDetailDialog.tsx
//   src/renderer/src/components/skills/catalog/SkillRow.tsx
//   src/renderer/src/components/skills/catalog/SkillsFilterToolbar.tsx
//   src/renderer/src/components/skills/catalog/skills-page-states.tsx
//   src/renderer/src/components/skills/deletion/skill-delete-copy.ts
// and the deletion of several that are picked, at commit 482c3f763:
//   src/renderer/src/components/skills/catalog/SkillsSelectionHeader.tsx
//   src/renderer/src/components/skills/catalog/skill-selection.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The skills of the agents.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::confirm::{Choice, Confirmation, Line};
use super::page::nothing;
use crate::cli::bundled::{self, Action, BUNDLED, Bundled, Place};
use crate::i18n::{tr, trf};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Deletion, Reader, Skill, remove_skill, skill_deletion, skills};

use super::{Overlay, Workbench};

/// The list that is shown.
#[derive(Default)]
pub(super) struct Skills {
    pub(super) found: Vec<Skill>,
    /// What is typed to find one.
    pub(super) search: Option<(Entity<InputState>, Subscription)>,
    /// Only those that this one reads.
    reader: Option<Reader>,
    /// The one whose details are shown, by its directory.
    opened: Option<PathBuf>,
    /// Those that are picked to be deleted together, by their directory.
    picked: BTreeSet<PathBuf>,
    said: Option<SharedString>,
}

/// Whether it has every word of `sought` and is read by `reader`.
fn shown(skill: &Skill, sought: &str, reader: Option<Reader>) -> bool {
    let text = format!("{}\n{}", skill.name, skill.description).to_lowercase();
    reader.is_none_or(|reader| skill.reader == reader)
        && sought
            .to_lowercase()
            .split_whitespace()
            .all(|word| text.contains(word))
}

fn whose(skill: &Skill) -> String {
    let whose = if skill.of_project {
        tr("of this repository")
    } else {
        tr("yours")
    };
    format!("{} · {whose}", skill.reader.name())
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
        let lines = vec![Line::Text(skill.path.display().to_string()), loss(&lost)];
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
            .filter(|skill| shown(skill, &sought, self.skills.reader))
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
        let chosen = self.skills.reader;
        let readers = std::iter::once(None).chain(Reader::ALL.map(Some));
        let filters = readers.enumerate().map(|(at, reader)| {
            let said = reader.map_or_else(|| tr("All agents"), Reader::name);
            div()
                .id(("skill-reader", at))
                .debug_selector(move || format!("skill-reader-{at}"))
                .px_2()
                .py_0p5()
                .rounded_md()
                .cursor_pointer()
                .when(reader == chosen, |chip| {
                    chip.bg(cx.theme().secondary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .child(said)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.skills.reader = reader;
                    cx.notify();
                }))
        });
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
            .children(filters)
            .children(self.picked_actions(cx))
            .child(
                div().flex_1().flex().justify_end().child(
                    text_button("skills-bundled", 0, "Install orcxide skills").on_click(
                        cx.listener(|this, _, window, cx| this.install_bundled(window, cx)),
                    ),
                ),
            )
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
        let (changed, others): (Vec<Place>, Vec<Place>) = places
            .into_iter()
            .partition(|place| place.action == Action::Modified);
        self.write_bundled(&others, cx);
        if changed.is_empty() {
            return;
        }
        let mut lines = vec![Line::Text(
            tr("These skills were changed by hand. Replacing them loses the changes.").into(),
        )];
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

    fn write_bundled(&mut self, places: &[Place], cx: &mut Context<Self>) {
        let failed = places
            .iter()
            .filter(|place| place.action != Action::Current)
            .find_map(|place| bundled::write(place).err());
        self.skills.said = Some(failed.map_or_else(
            || tr("The orcxide skills are installed.").into(),
            |error| error.to_string().into(),
        ));
        self.read_skills();
        self.look_for_skills();
        cx.notify();
    }

    /// One skill, with its details under it while they are open.
    fn skill_row(&self, at: usize, skill: &Skill, cx: &Context<Self>) -> Div {
        let opened = self.skills.opened.as_ref() == Some(&skill.path);
        let path = skill.path.clone();
        let picked = self.skills.picked.contains(&skill.path);
        let chosen = skill.path.clone();
        // What a repository holds is changed with git, so it cannot be picked.
        let pick = div()
            .id(("skill-pick", at))
            .debug_selector(move || format!("skill-pick-{at}"))
            .w_4()
            .when(!skill.of_project, |pick| {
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
        div()
            .py_1()
            .child(line)
            .children(opened.then(|| Self::skill_details(at, skill, cx)))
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
                        text_button("skill-copy", at, "Copy path").on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        }),
                    )
                    // What a repository holds is changed with git.
                    .children((!skill.of_project).then(|| {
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
    use super::{Reader, Skill, shown};

    #[test]
    fn every_word_and_the_reader_must_fit() {
        let skill = Skill {
            name: "Review".to_owned(),
            description: "Look at a change".to_owned(),
            path: "/s/review".into(),
            reader: Reader::Claude,
            of_project: false,
        };
        assert!(shown(&skill, "", None));
        assert!(shown(&skill, "change REVIEW", Some(Reader::Claude)));
        assert!(!shown(&skill, "review deploy", None));
        assert!(!shown(&skill, "", Some(Reader::Codex)));
    }
}
