//! Making a bot from a template, with its schedules turned off.
//!
//! Ported from Orca's `src/main/bots/bot-template-create.ts` and `bot-package-apply.ts` at commit f1b33602821c.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::fs;

use orcxide_core::{Bot, BotSettings, Bots, Template};

use crate::automations::{Automation, ListenedIn, ResultsTo, RunsIn, Store};
use crate::i18n::{tr, trf};

/// Make a bot named `name` from `template`, for `purpose`, without the skills of `skills_off`. A half-made one does
/// not stay.
pub fn make(
    bots: &Bots,
    automations: Option<&Store>,
    name: &str,
    settings: BotSettings,
    purpose: &str,
    template: &Template,
    skills_off: &[&str],
) -> Result<Bot, String> {
    let bot = bots
        .create_with(name, settings, |name| template.soul(name, purpose))
        .map_err(|error| error.to_string())?;
    let furnished = furnish(&bot, automations, template, skills_off);
    if let Err(error) = furnished {
        // It was made just now and holds nothing of the user's.
        drop(bots.remove(&bot.folder));
        drop(fs::remove_dir_all(&bot.home));
        return Err(error);
    }
    // The picture is no reason to lose the bot.
    Ok(bots
        .set_mascot(&bot.folder, template.mascot, orcxide_core::MASCOT_SKY, None)
        .unwrap_or(bot))
}

fn furnish(
    bot: &Bot,
    automations: Option<&Store>,
    template: &Template,
    skills_off: &[&str],
) -> Result<(), String> {
    let named = |what: &str| format!("{}: {what}", bot.name);
    let off: Vec<String> = template.schedules.iter().map(|s| named(s.what)).collect();
    template
        .furnish(&bot.home, &off, skills_off)
        .map_err(|error| error.to_string())?;
    if template.schedules.is_empty() {
        return Ok(());
    }
    let store = automations.ok_or_else(|| tr("there is no place for the automations"))?;
    let now = jiff::Timestamp::now().as_second();
    store.change(|all| {
        for schedule in template.schedules {
            let name = named(schedule.what);
            if all.iter().any(|one| one.name == name) {
                return Err(trf("there is already an automation named {}", &[&name]));
            }
            all.push(Automation {
                runs_in: RunsIn::New,
                results_to: ResultsTo::Chat,
                options: crate::automations::RunOptions::default(),
                send_to: None,
                name,
                schedule: schedule.cron.to_owned(),
                agent: bot.settings.agent.clone(),
                directory: bot.home.clone(),
                prompt: schedule.prompt.to_owned(),
                precheck: None,
                grace_minutes: 60,
                reuse: false,
                paused: true,
                on: None,
                anyone: false,
                from: Vec::new(),
                except_from: Vec::new(),
                token: None,
                filters: Vec::new(),
                signature: None,
                old_key: None,
                once: None,
                subject: None,
                places: ListenedIn::default(),
                contains: None,
                label: None,
                since: now,
            });
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use orcxide_core::TEMPLATES;

    use super::*;
    use crate::automations::Schedule;

    #[test]
    fn a_bot_from_a_template_has_its_soul_skills_and_schedules_turned_off() {
        let root = std::env::temp_dir().join(format!("orcxide-template-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("automations")).expect("directory");
        let bots = Bots::new(root.join("bots"));
        let store = Store::new(root.join("automations"));
        let settings = BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        for schedule in TEMPLATES.iter().flat_map(|t| t.schedules) {
            Schedule::parse(schedule.cron).expect(schedule.cron);
        }
        let template = Template::with_id("dependency-updates").expect("there");
        let make = |name| {
            make(
                &bots,
                Some(&store),
                name,
                settings.clone(),
                "",
                template,
                &[],
            )
        };
        let bot = make("Deps").expect("made");
        let picture = bot.picture.as_deref().and_then(orcxide_core::mascot_of);
        assert_eq!(picture.map(|worn| worn.id), Some("M1"));
        // It keeps that one, as a new bot is given one only when it has none.
        let kept = bots.give_a_mascot(&bot.folder).expect("kept");
        assert_eq!(kept.picture, bot.picture);
        assert!(
            bot.home
                .join("skills/dependency-upgrade/SKILL.md")
                .is_file()
        );
        let soul = fs::read_to_string(bot.home.join("SOUL.md")).expect("soul");
        assert!(soul.contains("Started from the Dependency updates template."));
        let note = fs::read_to_string(bot.home.join("import/shared-setup.json")).expect("note");
        assert!(note.contains("Deps: New advisories"), "{note}");
        let automations = store.automations().expect("read");
        assert_eq!(automations.len(), 1);
        assert!(automations[0].paused);
        assert_eq!(automations[0].directory, bot.home);

        // A schedule of that name is there: nothing half made stays.
        bots.remove(&bot.folder).expect("removed");
        assert!(make("Deps").is_err());
        assert_eq!(bots.list(), []);
        assert_eq!(store.automations().expect("read").len(), 1);
        let _ = fs::remove_dir_all(&root);
    }
}
