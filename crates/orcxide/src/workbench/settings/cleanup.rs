// The page of the automatic cleanup, its words and the questions before a change that removes more follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/settings/workspace-cleanup/WorkspaceCleanupSettingsPane.tsx
//   src/renderer/src/components/settings/workspace-cleanup/workspace-cleanup-automatic-section.tsx
//   src/renderer/src/components/settings/workspace-cleanup/workspace-cleanup-rule-change-dialog.tsx
//   src/renderer/src/components/settings/workspace-cleanup/workspace-cleanup-protection-section.tsx
//   src/renderer/src/components/settings/workspace-cleanup/workspace-cleanup-activity-list.tsx
//   src/renderer/src/components/settings/repository/workspace-cleanup/RepositoryWorkspaceCleanupSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The state of the automatic cleanup, its changes and what its runs did.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::Input;
use gpui_kit::*;
use toml_edit::DocumentMut;

use super::super::Workbench;
use super::super::cleanup::Record;
use super::super::confirm::{Choice, Confirmation, Line};
use super::super::dialog::button;
use super::{SettingsFiles, place, read_document, save_document, switch};
use crate::cleanup_rules::Rules;
use crate::config::{CleanupConfig, Config};
use crate::i18n::{tr, trf};

/// A change of the file of the settings.
type Edit = Rc<dyn Fn(&mut DocumentMut) -> Result<(), String>>;

/// How many of the workspaces that stayed are named.
const NAMED: usize = 10;

/// The answer that takes the protection of ignored files away.
const PROTECTION_OFF: &str = "Turn off protection";

/// The switches of the rules of a project.
const RULES: [(&str, &str); 6] = [
    ("bot_workspaces", "Delete finished bot workspaces"),
    ("merged", "Delete merged workspaces"),
    ("unchanged", "Delete unchanged workspaces"),
    ("enabled", "Delete inactive workspaces"),
    ("automation_runs", "Delete finished automation workspaces"),
    ("orchestration_workers", "Delete released worker workspaces"),
];

/// Whether a project follows the rules of all, has none, or has its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Policy {
    Off,
    Global,
    Custom,
}

fn policy(rules: &CleanupConfig, repository: &Path) -> Policy {
    let Some(own) = rules.repositories.get(repository).copied() else {
        return Policy::Global;
    };
    let switches = [
        own.bot_workspaces,
        own.merged,
        own.unchanged,
        own.enabled,
        own.automation_runs,
        own.orchestration_workers,
    ];
    if switches.iter().all(|&on| on == Some(false)) {
        Policy::Off
    } else if own == crate::config::RepositoryCleanup::default() {
        Policy::Global
    } else {
        Policy::Custom
    }
}

/// The rules of a project as they stand, to be written as its own.
fn own_values(rules: Rules, days: (u32, u32)) -> [(&'static str, toml_edit::Value); 9] {
    [
        ("bot_workspaces", rules.bot_workspaces.into()),
        ("merged", rules.merged.into()),
        ("unchanged", rules.unchanged.is_some().into()),
        ("unchanged_days", i64::from(days.0).into()),
        ("enabled", rules.inactive.is_some().into()),
        ("idle_days", i64::from(days.1).into()),
        ("automation_runs", rules.automation_runs.into()),
        ("orchestration_workers", rules.orchestration_workers.into()),
        ("delete_ignored", rules.delete_ignored.into()),
    ]
}

/// What the question before a change says, when it can remove more than before.
struct Widened {
    title: String,
    said: &'static str,
    choice: &'static str,
}

/// Whether `new` can remove more than `old` in any project, and how to ask about it.
fn widened(
    old: &CleanupConfig,
    new: &CleanupConfig,
    projects: &[PathBuf],
    rule: &str,
) -> Option<Widened> {
    let mut all: BTreeSet<&Path> = projects.iter().map(PathBuf::as_path).collect();
    all.extend(old.repositories.keys().map(PathBuf::as_path));
    all.extend(new.repositories.keys().map(PathBuf::as_path));
    // No project is at the empty path: the rules of all.
    all.insert(Path::new(""));
    let pairs: Vec<(Rules, Rules)> = all
        .iter()
        .map(|repository| (old.rules(repository), new.rules(repository)))
        .collect();
    if !pairs.iter().any(|&(old, new)| new.widens(old)) {
        return None;
    }
    if pairs
        .iter()
        .any(|(old, new)| new.delete_ignored && !old.delete_ignored)
    {
        return Some(Widened {
            title: tr("Turn off ignored-file protection?").to_owned(),
            said: "For projects using these cleanup rules, ignored files will no longer prevent automatic cleanup. Files such as .env and local config may be deleted and cannot be recovered.",
            choice: PROTECTION_OFF,
        });
    }
    let switched = pairs.iter().any(|&(old, new)| new.switches_on(old));
    Some(if switched {
        Widened {
            title: trf("Turn on {}?", &[rule]),
            said: "The workspaces below match right now. They are deleted when you turn this on.",
            choice: "Turn on",
        }
    } else {
        Widened {
            title: trf("Change {}?", &[rule]),
            said: "This change makes the workspaces below match right now. They are deleted when you apply it.",
            choice: "Apply",
        }
    })
}

/// How long ago, or how long until, in the words of the page.
fn when(seconds: u64) -> String {
    match seconds {
        0..60 => tr("under a minute").to_owned(),
        60..3600 => trf("{} min", &[&(seconds / 60).to_string()]),
        3600..86_400 => trf("{} h", &[&(seconds / 3600).to_string()]),
        _ => trf("{} d", &[&(seconds / 86_400).to_string()]),
    }
}

fn last_run(record: &Record, now: u64) -> String {
    let ago = trf("{} ago", &[&when(now.saturating_sub(record.at))]);
    match record.removed.len() {
        0 => trf("Last run {} removed nothing.", &[&ago]),
        1 => trf("Last run {} removed 1 workspace.", &[&ago]),
        many => trf(
            "Last run {} removed {} workspaces.",
            &[&ago, &many.to_string()],
        ),
    }
}

impl Workbench {
    /// The change of one key of the rules, as the page or the file of values gives it.
    pub(super) fn change_cleanup_key(
        &mut self,
        key: &str,
        new: Option<toml_edit::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parts: Vec<String> = key.split('.').map(str::to_owned).collect();
        let rule = super::SETTINGS
            .iter()
            .find(|s| s.key == key)
            .map_or_else(|| key.to_owned(), |s| tr(s.title).to_owned());
        let edit: Edit = Rc::new(move |document| {
            let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            place(document, &parts, new.clone())
        });
        self.change_cleanup(&rule, edit, window, cx);
    }

    /// Give a project the rules of all, none, or its own, seeded with those it has now.
    pub(in super::super) fn set_cleanup_policy(
        &mut self,
        repository: &Path,
        wanted: Policy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.cleanup_rules();
        if policy(now, repository) == wanted {
            return;
        }
        let mut rules = now.rules(repository);
        if wanted == Policy::Off {
            rules = Rules {
                delete_ignored: rules.delete_ignored,
                ..Rules::default()
            };
        }
        let own = now.repositories.get(repository).copied();
        let days = (
            own.and_then(|o| o.unchanged_days)
                .unwrap_or(now.unchanged_days),
            now.of(repository).1,
        );
        let path = repository.display().to_string();
        let edit: Edit = Rc::new(move |document| {
            if wanted == Policy::Global {
                return place(document, &["cleanup", "repositories", &path], None);
            }
            own_values(rules, days)
                .into_iter()
                .try_for_each(|(key, value)| {
                    place(
                        document,
                        &["cleanup", "repositories", &path, key],
                        Some(value),
                    )
                })
        });
        self.change_cleanup(tr("cleanup rules of the project"), edit, window, cx);
    }

    /// Set one of the project's own rules.
    fn set_project_rule(
        &mut self,
        repository: &Path,
        key: &'static str,
        new: toml_edit::Value,
        rule: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = repository.display().to_string();
        let edit: Edit = Rc::new(move |document| {
            place(
                document,
                &["cleanup", "repositories", &path, key],
                Some(new.clone()),
            )
        });
        self.change_cleanup(rule, edit, window, cx);
    }

    /// The rules of the file before and after `edit`.
    fn judged(
        files: &SettingsFiles,
        edit: &Edit,
    ) -> Result<(CleanupConfig, CleanupConfig), String> {
        let old = Config::load_from(Some(&files.user), &files.managed)?;
        let mut document = read_document(&files.user)?;
        edit(&mut document)?;
        let text = document.to_string();
        let new = Config::load_with(Some(&files.user), Some(&text), &files.managed)?;
        Ok((old.cleanup, new.cleanup))
    }

    fn save_cleanup(&mut self, edit: &Edit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.settings_files() else {
            return;
        };
        let changed = read_document(&files.user).and_then(|mut document| {
            edit(&mut document)?;
            save_document(&files.user, &document)?;
            Config::load_from(Some(&files.user), &files.managed)
        });
        self.follow_settings(changed, window, cx);
    }

    /// Write a change of the rules; one that can remove more is asked about first, with what it removes.
    fn change_cleanup(
        &mut self,
        rule: &str,
        edit: Edit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.settings_files() else {
            return;
        };
        let (old, new) = match Self::judged(&files, &edit) {
            Ok(rules) => rules,
            Err(error) => {
                self.settings.said = Some(error.into());
                cx.notify();
                return;
            }
        };
        let projects: Vec<PathBuf> = self
            .sidebar
            .projects
            .iter()
            .map(|p| p.repository.path.clone())
            .collect();
        let Some(asked) = widened(&old, &new, &projects, rule) else {
            self.save_cleanup(&edit, window, cx);
            return;
        };
        // The fields say what is in use until it is agreed to.
        if let Ok(config) = Config::load_from(Some(&files.user), &files.managed) {
            self.refresh_numbers(&config, window, cx);
        }
        let ticket = self.next_id();
        let lines = vec![Line::Text(tr("Checking for changes…").to_owned())];
        let mut confirmation =
            Confirmation::new(asked.title.clone(), lines, Vec::new(), ticket, cx);
        confirmation.waiting = true;
        self.ask_confirmation(confirmation, window, cx);
        self.read_candidates(window, cx, move |this, candidates, _, cx| {
            let matching: Vec<_> = candidates
                .into_iter()
                .filter(|c| {
                    this.judge(c, new.rules(&c.repository), cx).is_ok()
                        && this.judge(c, old.rules(&c.repository), cx).is_err()
                })
                .collect();
            let mut lines = Vec::new();
            // What protection does is said also when nothing goes now.
            if !matching.is_empty() || asked.choice == PROTECTION_OFF {
                lines.push(Line::Text(tr(asked.said).to_owned()));
            }
            if matching.is_empty() {
                lines.push(Line::Text(
                    tr("No additional workspaces match right now. This setting affects future cleanup.")
                        .to_owned(),
                ));
            }
            lines.extend(this.lines_of(&matching, cx));
            let matching = Rc::new(matching);
            let choice = Choice::new("cleanup-agree", asked.choice, true, move |this, window, cx| {
                this.save_cleanup(&edit, window, cx);
                if !matching.is_empty() {
                    this.remove_by_rules(&matching, Record::default(), window, cx);
                }
            });
            if let Some(open) = this.confirmation.as_mut().filter(|c| c.ticket == ticket) {
                open.answerable(lines, vec![choice]);
                cx.notify();
            }
        });
    }

    /// Say what a run of the rules would remove, and run them when that is agreed to.
    pub(in super::super) fn ask_to_run_rules(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.any_rule() {
            return;
        }
        let ticket = self.next_id();
        let title = tr("Run rules now").to_owned();
        let lines = vec![Line::Text(tr("Checking for changes…").to_owned())];
        let mut confirmation = Confirmation::new(title, lines, Vec::new(), ticket, cx);
        confirmation.waiting = true;
        self.ask_confirmation(confirmation, window, cx);
        self.read_candidates(window, cx, move |this, candidates, _, cx| {
            let (matching, record) = this.sorted_out(candidates, cx);
            let said = if matching.is_empty() {
                "No workspace matches your rules right now."
            } else {
                "Deletes these workspaces from disk. Merged branches are deleted too."
            };
            let mut lines = vec![Line::Text(tr(said).to_owned())];
            lines.extend(this.lines_of(&matching, cx));
            let matching = Rc::new(matching);
            let choice = Choice::new(
                "cleanup-run",
                "Run rules now",
                true,
                move |this, window, cx| {
                    this.remove_by_rules(&matching, record.clone(), window, cx);
                },
            );
            if let Some(open) = this.confirmation.as_mut().filter(|c| c.ticket == ticket) {
                open.answerable(lines, vec![choice]);
                cx.notify();
            }
        });
    }

    /// Whether the rules are on, the last and the next run, and the button.
    pub(super) fn cleanup_status(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let on = self.any_rule();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let next = self.rounds.next.filter(|_| on).map(|next| {
            let left = next.duration_since(SystemTime::now()).unwrap_or_default();
            trf("Next run in {}.", &[&when(left.as_secs())])
        });
        let off =
            (!on).then(|| tr("Turn on a rule to remove workspaces on a schedule.").to_owned());
        let run = on.then(|| {
            let label = if self.rounds.running {
                "Running…"
            } else {
                "Run rules now"
            };
            button("cleanup-run-now", tr(label), false, cx)
                .debug_selector(|| "cleanup-run-now".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.ask_to_run_rules(window, cx)))
        });
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(tr(if on { "On" } else { "Off" }))
            .children(
                [
                    self.rounds.last.as_ref().map(|r| last_run(r, now)),
                    next,
                    off,
                ]
                .into_iter()
                .flatten()
                .map(|line| div().text_xs().text_color(muted).child(line)),
            )
            .children(run)
    }

    /// What is always kept, and what the last runs removed and kept.
    pub(super) fn cleanup_activity(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let titled = |title: &'static str| {
            div()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
        };
        let always = titled("Always kept").child(div().text_color(muted).child(tr(
            "Pinned workspaces, running agents or terminals, unsaved editor changes, review notes, uncommitted changes, and unmerged commits. Merged branches are deleted with their workspace.",
        )));
        let mut activity = titled("Activity");
        let record = self.rounds.last.clone().unwrap_or_default();
        let lines = record
            .removed
            .iter()
            .map(|path| trf("Removed {}", &[path]))
            .chain(
                record
                    .kept
                    .iter()
                    .take(NAMED)
                    .map(|(name, why)| trf("Kept {}: {}", &[name, why])),
            )
            .chain(
                (record.kept.len() > NAMED)
                    .then(|| trf("and {} more", &[&(record.kept.len() - NAMED).to_string()])),
            )
            .chain(record.failed.iter().cloned());
        activity = activity.children(lines.map(|line| div().child(line)));
        activity = activity.children(
            (record == Record::default()).then(|| div().text_color(muted).child(tr("No run yet."))),
        );
        let preview = self.cleanup_preview(titled("Matching now"), cx);
        vec![
            always.into_any_element(),
            preview.into_any_element(),
            activity.into_any_element(),
        ]
    }

    /// What each rule would take now, on or off, once "Preview" asked; each can be pinned and so kept.
    fn cleanup_preview(&self, titled: Div, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let preview = self.rounds.preview.as_ref();
        let checking = preview.is_some_and(|preview| preview.checking);
        let said = match preview {
            Some(preview) if preview.checking => Some("Checking which workspaces match…"),
            Some(preview) if preview.rules.is_empty() => Some("No workspaces match right now."),
            _ => None,
        };
        let ask = (!checking).then(|| {
            button("cleanup-preview", tr("Preview"), false, cx)
                .debug_selector(|| "cleanup-preview".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.preview_rules(window, cx)))
        });
        let mut at = 0_usize;
        let rules = preview.map_or_default(|preview| preview.rules.as_slice());
        let rules = rules.iter().map(|(title, taken)| {
            let count = trf("{} matching now", &[&taken.len().to_string()]);
            let rows = taken.iter().map(|(path, name)| {
                let path = path.clone();
                let row = at;
                at += 1;
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pl_3()
                    .child(div().min_w_0().truncate().child(name.clone()))
                    .child(
                        button(("cleanup-keep", row), tr("Pin & keep"), false, cx)
                            .flex_none()
                            .text_xs()
                            .debug_selector(move || format!("cleanup-keep-{row}"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pin_and_keep(&path, window, cx);
                            })),
                    )
            });
            let heading = format!("{} · {count}", tr(title));
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(heading)
                .children(rows.collect::<Vec<_>>())
        });
        titled
            .children(said.map(|said| div().text_color(muted).child(tr(said))))
            .children(rules.collect::<Vec<_>>())
            .children(ask.map(|ask| div().flex().child(ask)))
    }

    /// The rules of one project, in its settings.
    pub(in super::super) fn project_cleanup(
        &self,
        repository: &Path,
        days: &[(
            &'static str,
            &Entity<gpui_kit::component::input::InputState>,
        ); 2],
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let rules = self.cleanup_rules();
        let chosen = policy(rules, repository);
        let choices = [
            ("cleanup-off", "Off", Policy::Off),
            ("cleanup-global", "Use global", Policy::Global),
            ("cleanup-custom", "Custom", Policy::Custom),
        ]
        .map(|(id, label, wanted)| {
            let repository = repository.to_path_buf();
            button(id, tr(label), wanted == chosen, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_cleanup_policy(&repository, wanted, window, cx);
                }))
        });
        let said = match chosen {
            Policy::Off => "Automatic cleanup is paused for this project.",
            Policy::Global => "Use global follows Settings / Workspace Cleanup.",
            Policy::Custom => "Rules for this project only.",
        };
        let now = rules.rules(repository);
        let on = [
            now.bot_workspaces,
            now.merged,
            now.unchanged.is_some(),
            now.inactive.is_some(),
            now.automation_runs,
            now.orchestration_workers,
        ];
        let row = |id: &'static str, label: &'static str, on: bool, new: bool| {
            let repository = repository.to_path_buf();
            div()
                .id(id)
                .debug_selector(move || format!("project-rule-{id}"))
                .flex()
                .gap_3()
                .cursor_pointer()
                .child(div().flex_1().child(tr(label)))
                .child(switch(on, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_project_rule(&repository, id, new.into(), tr(label), window, cx);
                }))
        };
        let custom = (chosen == Policy::Custom).then(|| {
            let switches = RULES
                .iter()
                .zip(on)
                .map(|(&(key, label), on)| row(key, label, on, !on));
            // The key says the opposite of the switch.
            let kept = !now.delete_ignored;
            let protection = row(
                "delete_ignored",
                "Keep workspaces with ignored files",
                kept,
                kept,
            );
            let fields = days.iter().map(|&(label, input)| {
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().child(tr(label)))
                    .child(div().w_20().child(Input::new(input)))
            });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(switches)
                .children(fields)
                .child(protection)
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Workspace cleanup")),
            )
            .child(div().flex().gap_2().children(choices))
            .child(div().text_color(muted).child(tr(said)))
            .children(custom)
    }

    /// Take the days typed for a project.
    pub(in super::super) fn enter_project_days(
        &mut self,
        repository: &Path,
        key: &'static str,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(days) = typed.trim().parse::<u32>() else {
            return;
        };
        let days = days.clamp(1, crate::cleanup_rules::MAX_DAYS);
        let rules = self.cleanup_rules().rules(repository);
        let (now, label) = if key == "idle_days" {
            (self.cleanup_rules().of(repository).1, "Inactive for")
        } else {
            let own = self.cleanup_rules().repositories.get(repository);
            let own = own.and_then(|o| o.unchanged_days);
            let global = self.cleanup_rules().unchanged_days;
            (rules.unchanged.or(own).unwrap_or(global), "Unchanged for")
        };
        if policy(self.cleanup_rules(), repository) == Policy::Custom && days != now {
            self.set_project_rule(
                repository,
                key,
                i64::from(days).into(),
                tr(label),
                window,
                cx,
            );
        }
    }
}
