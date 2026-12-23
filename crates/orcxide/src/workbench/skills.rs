//! The skills of the agents.

use super::page::nothing;
use crate::i18n::tr;
use gpui_kit::*;
use orcxide_core::{Skill, remove_skill, skills};

use super::{Overlay, Workbench};

/// The list that is shown.
#[derive(Default)]
pub(super) struct Skills {
    pub(super) found: Vec<Skill>,
    /// The one that is removed when its button is pressed once more.
    pub(super) doomed: Option<usize>,
    said: Option<SharedString>,
}

impl Workbench {
    pub(super) fn toggle_skills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Skills);
        self.cleanup = None;
        if self.overlay == Some(Overlay::Skills) {
            self.read_skills();
        }
        self.focus_active(window, cx);
    }

    /// A few small files: read where they are asked for.
    fn read_skills(&mut self) {
        let Some(roots) = &self.skill_roots else {
            return;
        };
        let project = self.workspace().path.clone();
        self.skills = Skills {
            found: skills(roots, project.as_deref()),
            ..Skills::default()
        };
    }

    /// The first press asks again, the second one deletes.
    pub(super) fn remove_shown_skill(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.skills.doomed == Some(index) {
            if let Some(skill) = self.skills.found.get(index) {
                let removed = remove_skill(skill);
                self.read_skills();
                if let Err(error) = removed {
                    self.skills.said = Some(error.to_string().into());
                }
            }
        } else {
            self.skills.doomed = Some(index);
        }
        cx.notify();
    }

    pub(super) fn skills_view(&self, cx: &Context<Self>) -> AnyElement {
        let button = |id: (&'static str, usize), label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || format!("{}-{}", id.0, id.1))
                .px_2()
                .cursor_pointer()
                .child(label)
        };
        let rows = self.skills.found.iter().enumerate().map(|(index, skill)| {
            let file = skill.path.join("SKILL.md");
            let whose = if skill.of_project {
                tr("of this repository")
            } else {
                tr("yours")
            };
            let remove = if self.skills.doomed == Some(index) {
                tr("Remove for good?")
            } else {
                tr("Remove")
            };
            div()
                .flex()
                .gap_3()
                .whitespace_nowrap()
                .child(skill.name.clone())
                .child(
                    div()
                        .opacity(0.6)
                        .child(format!("{} · {whose}", skill.reader.name())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(skill.description.clone()),
                )
                .child(button(("skill-open", index), tr("Open")).on_click(
                    cx.listener(move |this, _, window, cx| this.open_file(&file, None, window, cx)),
                ))
                // What a repository holds is changed with git.
                .children((!skill.of_project).then(|| {
                    button(("skill-remove", index), remove).on_click(
                        cx.listener(move |this, _, _, cx| this.remove_shown_skill(index, cx)),
                    )
                }))
        });
        div()
            .id("skills")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_1()
            .text_sm()
            .child(Self::page_heading(
                tr("Skills"),
                self.skills.found.len(),
                cx,
            ))
            .children(self.skills.said.clone())
            .children(
                self.skills
                    .found
                    .is_empty()
                    .then(|| nothing(tr("No skills. `orcxide skill add DIRECTORY` adds one."), cx)),
            )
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
}
