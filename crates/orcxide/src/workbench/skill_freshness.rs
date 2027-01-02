// When an installed skill is older than this program, follows Orca (https://github.com/stablyai/orca), commit
// 219953a35e:
//   src/renderer/src/components/skills/freshness/SkillFreshnessNudge.tsx
//   src/renderer/src/components/skills/freshness/skill-freshness-auto-update.ts
//   src/shared/skills/bundled/bundled-skill-summary.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The skills of orcxide that are installed, looked at when a window opens: a copy that nobody changed is brought up
//! to date without asking, and one that differs otherwise is named on a card.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use crate::cli::bundled::{self, Action, BUNDLED, Bundled, Place};
use crate::i18n::{tr, trf};

/// What is outdated and was not brought up to date.
#[derive(Default)]
pub(super) struct Freshness {
    /// The skills that differ from what this program brings, and where they are.
    outdated: Vec<(&'static Bundled, PathBuf)>,
    /// Where it is kept that the card was closed.
    closed: Option<PathBuf>,
}

/// What the card of these says, as one line that changes with the copies and with what is offered.
fn fingerprint(outdated: &[(&'static Bundled, PathBuf)]) -> String {
    let mut lines: Vec<String> = outdated
        .iter()
        .map(|(skill, directory)| {
            format!(
                "{} {} {}",
                skill.name,
                directory.display(),
                bundled::offered(skill)
            )
        })
        .collect();
    lines.sort();
    lines.join("\n")
}

/// The names, each once, in order.
fn names(outdated: &[(&'static Bundled, PathBuf)]) -> Vec<&'static str> {
    let mut names: Vec<&str> = outdated.iter().map(|(skill, _)| skill.name).collect();
    names.sort_unstable();
    names.dedup();
    names
}

impl Workbench {
    /// Bring the installed skills that nobody changed up to date, and name the others. Closing the card is kept in
    /// `closed`.
    pub fn look_at_skill_freshness(&mut self, closed: PathBuf, cx: &Context<Self>) {
        self.skills.freshness.closed = Some(closed);
        let Some(roots) = &self.skill_roots else {
            return;
        };
        let directories = [roots.shared.clone(), roots.claude.clone()];
        let backups = bundled::backups(roots);
        let looking = cx.background_spawn(async move {
            let all: Vec<_> = BUNDLED.iter().collect();
            let mut outdated = Vec::new();
            for place in bundled::plan(&all, &directories) {
                match place.action {
                    Action::Update => {
                        // Nobody changed it, so nothing is to be kept.
                        if let Err(error) = bundled::write(&place, &backups) {
                            eprintln!("orcxide: skill {}: {error}", place.name);
                        }
                    }
                    Action::Modified => outdated.push(place),
                    Action::Install | Action::Current | Action::Linked => {}
                }
            }
            outdated
        });
        cx.spawn(async move |this, cx| {
            let outdated = looking.await;
            let _ = this.update(cx, |this, cx| this.take_outdated_skills(&outdated, cx));
        })
        .detach();
    }

    fn take_outdated_skills(&mut self, outdated: &[Place], cx: &mut Context<Self>) {
        let outdated: Vec<(&'static Bundled, PathBuf)> = outdated
            .iter()
            .filter_map(|place| {
                let skill = BUNDLED.iter().find(|skill| skill.name == place.name)?;
                Some((skill, place.directory.clone()))
            })
            .collect();
        let closed = self.skills.freshness.closed.as_deref().map(read);
        if closed.as_deref() != Some(&fingerprint(&outdated)) {
            self.skills.freshness.outdated = outdated;
        }
        cx.notify();
    }

    fn close_skill_card(&mut self, cx: &mut Context<Self>) {
        let outdated = std::mem::take(&mut self.skills.freshness.outdated);
        if let Some(file) = &self.skills.freshness.closed
            && let Err(error) = std::fs::write(file, fingerprint(&outdated))
        {
            eprintln!("orcxide: {}: {error}", file.display());
        }
        cx.notify();
    }

    /// Replace the named copies, which asks first and names each file that is written over.
    fn update_outdated_skills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let skills: Vec<&'static Bundled> = BUNDLED
            .iter()
            .filter(|skill| names(&self.skills.freshness.outdated).contains(&skill.name))
            .collect();
        self.skills.freshness.outdated.clear();
        self.install_skills(&skills, window, cx);
    }

    /// Show each place of the skill `name` with how its copy is, and offer to update those that are not current.
    // As `SkillFreshnessUpdateDialog.tsx` of Orca (https://github.com/stablyai/orca), commit 219953a35e.
    // Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
    pub(super) fn ask_about_skill_places(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(roots) = &self.skill_roots else {
            return;
        };
        let Some(skill) = BUNDLED.iter().find(|skill| skill.name == name) else {
            return;
        };
        let places = bundled::plan(&[skill], &[roots.shared.clone(), roots.claude.clone()]);
        let backups = bundled::backups(roots).display().to_string();
        let mut lines = Vec::new();
        let mut outdated = Vec::new();
        for place in places {
            if place.action == Action::Install {
                continue;
            }
            let line = format!(
                "{} · {}",
                tr(super::skills::state_name(place.action)),
                place.directory.join("SKILL.md").display()
            );
            match place.action {
                Action::Modified => lines.push(Line::Warning(line)),
                _ => lines.push(Line::Text(line)),
            }
            if matches!(place.action, Action::Update | Action::Modified) {
                outdated.push(place);
            }
        }
        if outdated
            .iter()
            .any(|place| place.action == Action::Modified)
        {
            lines.push(Line::Text(trf(
                "These skills were changed by hand. The changed copies are moved to {} before they are replaced.",
                &[&backups],
            )));
        }
        let mut choices = Vec::new();
        if outdated.is_empty() {
            lines.push(Line::Text(trf("{} is up to date.", &[skill.name])));
        } else {
            choices.push(Choice::new(
                "confirm-update-skill",
                "Update skill",
                true,
                move |this, _, cx| this.write_bundled(&outdated, cx),
            ));
        }
        let title = tr("Update skills").to_owned();
        let asked = Confirmation::new(title, lines, choices, 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    pub(super) fn skill_card(&self, above: usize, cx: &Context<Self>) -> Option<Div> {
        let names = names(&self.skills.freshness.outdated);
        if names.is_empty() {
            return None;
        }
        let one = names.len() == 1;
        let title = if one {
            tr("An installed orcxide skill is out of date").to_owned()
        } else {
            trf(
                "{} installed orcxide skills are out of date",
                &[&names.len().to_string()],
            )
        };
        let description = trf(
            "Update {} so agents follow the current instructions for this version of orcxide.",
            &[&names.join(", ")],
        );
        let button = |id: &'static str, label: &'static str| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .small()
                .label(tr(label))
        };
        let close = button("skill-card-close", "Close")
            .ghost()
            .on_click(cx.listener(|this, _, _, cx| this.close_skill_card(cx)));
        let update = button(
            "skill-card-update",
            if one { "Update skill" } else { "Update skills" },
        )
        .primary()
        .on_click(cx.listener(|this, _, window, cx| this.update_outdated_skills(window, cx)));
        Some(
            div()
                .debug_selector(|| "skill-card".to_owned())
                .absolute()
                .right_4()
                .bottom(px([40., 200., 360., 520.][above.min(3)]))
                .w(px(384.))
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .text_sm()
                .shadow_md()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(description)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(close)
                        .child(update),
                ),
        )
    }
}

fn read(file: &Path) -> String {
    std::fs::read_to_string(file).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::TestAppContext;

    use crate::cli::bundled;
    use crate::workbench::tests::{click_selector, workbench};

    #[gpui_kit::test]
    fn the_places_of_a_skill_are_shown_and_a_changed_copy_is_kept_when_updated(
        cx: &mut TestAppContext,
    ) {
        let root = std::env::temp_dir().join(format!("orcxide-places-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let changed = root.join("claude/linear-tickets/SKILL.md");
        fs::create_dir_all(changed.parent().expect("parent")).expect("directories");
        fs::write(&changed, "mine").expect("write");
        let roots = orcxide_core::SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: Vec::new(),
        };
        let (view, cx) = workbench(cx);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.skill_roots = Some(roots.clone());
                this.ask_about_skill_places("linear-tickets", window, cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(&changed).unwrap(), "mine");
        click_selector("confirm-update-skill", cx);
        cx.run_until_parked();
        assert_ne!(fs::read_to_string(&changed).unwrap(), "mine");
        let mut kept = fs::read_dir(bundled::backups(&roots)).expect("backups");
        let kept = kept.next().expect("one").expect("entry").path();
        assert_eq!(fs::read_to_string(kept.join("SKILL.md")).unwrap(), "mine");
        let _ = fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn an_untouched_skill_is_updated_and_a_changed_one_is_named_and_asked_about(
        cx: &mut TestAppContext,
    ) {
        let root = std::env::temp_dir().join(format!("orcxide-freshness-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        // One as an older version wrote it, and one that was changed by hand.
        let old = root.join("claude/jira-tickets");
        fs::create_dir_all(&old).expect("directories");
        fs::write(old.join("SKILL.md"), "older").expect("write");
        fs::write(old.join(bundled::RECORD), bundled::hash("older")).expect("record");
        let changed = root.join("claude/linear-tickets/SKILL.md");
        fs::create_dir_all(changed.parent().expect("parent")).expect("directories");
        fs::write(&changed, "mine").expect("write");
        let closed = root.join("closed");
        let (view, cx) = workbench(cx);
        view.update(cx, |this, cx| {
            this.skill_roots = Some(orcxide_core::SkillRoots {
                claude: root.join("claude"),
                codex: root.join("codex"),
                shared: root.join("shared"),
                others: Vec::new(),
            });
            this.look_at_skill_freshness(closed.clone(), cx);
        });
        cx.run_until_parked();
        assert_ne!(fs::read_to_string(old.join("SKILL.md")).unwrap(), "older");
        // Nothing is installed that was not there.
        assert!(!root.join("shared").exists());
        assert_eq!(fs::read_to_string(&changed).unwrap(), "mine");
        assert!(cx.debug_bounds("skill-card").is_some());
        // Updating names the file first.
        click_selector("skill-card-update", cx);
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(&changed).unwrap(), "mine");
        click_selector("confirm-replace-skills", cx);
        cx.run_until_parked();
        assert_ne!(fs::read_to_string(&changed).unwrap(), "mine");
        let mut kept = fs::read_dir(bundled::backups(&orcxide_core::SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: Vec::new(),
        }))
        .expect("backups");
        let kept = kept.next().expect("one").expect("entry").path();
        assert_eq!(fs::read_to_string(kept.join("SKILL.md")).unwrap(), "mine");

        // Closed, the card does not come back for the same copies.
        fs::write(&changed, "mine again").expect("write");
        view.update(cx, |this, cx| {
            this.look_at_skill_freshness(closed.clone(), cx);
        });
        cx.run_until_parked();
        click_selector("skill-card-close", cx);
        cx.run_until_parked();
        view.update(cx, |this, cx| {
            this.look_at_skill_freshness(closed.clone(), cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("skill-card").is_none());
        let _ = fs::remove_dir_all(&root);
    }
}
