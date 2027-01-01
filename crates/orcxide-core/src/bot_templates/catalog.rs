//! The bot templates that come with orcxide, and the skills they give.
//!
//! Generated from Orca's `src/shared/bots/bot-template-catalog/*.ts` and `src/main/bots/bot-template-skills/*.ts` at
//! commit f1b33602821c. Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use super::{Template, TemplateEvent, TemplateSchedule};

pub const TEMPLATES: &[Template] = &[
    Template {
        id: "pr-review",
        mascot: "B1",
        category: "coding",
        name: "Pull request review",
        line: "Reviews pull requests you’re asked to review and lists risky changes.",
        first_chat: "Asks which repos to cover, then reviews the open pull requests waiting on your review and posts its findings here, with file and line. It doesn’t comment on GitHub until you say it can.",
        watches: "Pull requests waiting on your review, in the repos you pick",
        does: "Reviews each one and lists risky changes and missing tests, with file and line.",
        reports: "Here, when a review is requested",
        connectors: &["github"],
        schedules: &[],
        events: &[TemplateEvent {
            name: "When you’re asked to review a pull request: review it and post here",
            source: "github",
            event: "review_requested",
            prompt: "A pull request is waiting on my owner’s review. Review it with the pr-review-checklist skill and post the findings here, with file and line. Don’t comment on GitHub unless my owner said I can.",
        }],
        skills: &["pr-review-checklist"],
        example: [
            "#4121: the retry counter is never reset, so a second outage stops retries.",
            "No test covers the new timeout path.",
        ],
        needs_setup: None,
    },
    Template {
        id: "bug-investigation",
        mascot: "H1",
        category: "coding",
        name: "Bug investigation",
        line: "Reproduces a reported bug and finds where it starts.",
        first_chat: "Give it a bug report or an issue link. It starts an agent in a new workspace that writes down how to reproduce it, then reports the cause. It writes a fix only after you agree.",
        watches: "Bug reports you hand it, and Linear issues assigned to you",
        does: "Reproduces the bug in a new workspace, finds where it starts, and proposes a fix.",
        reports: "Here, when it has a repro and a cause",
        connectors: &["github", "linear"],
        schedules: &[],
        events: &[TemplateEvent {
            name: "When a Linear issue is assigned to you: investigate it",
            source: "linear",
            event: "assigned",
            prompt: "A Linear issue was assigned to my owner. If it is a bug, reproduce it with the bug-reproduction skill in a new workspace and report the steps and the cause here. Don’t start a fix until my owner agrees.",
        }],
        skills: &["bug-reproduction"],
        example: [
            "Reproduced ORC-640 on Windows: paste drops the last line when it has no newline.",
            "Cause: the paste end marker goes out before the final chunk. Start a fix?",
        ],
        needs_setup: None,
    },
    Template {
        id: "dependency-updates",
        mascot: "M1",
        category: "coding",
        name: "Dependency updates",
        line: "Checks for outdated and vulnerable packages and proposes upgrades.",
        first_chat: "Lists outdated and vulnerable packages in a repo you pick, most urgent first. After you agree, an agent opens one pull request per group.",
        watches: "Packages in the repos you pick",
        does: "Lists advisories and outdated packages, most urgent first; upgrades one group per pull request once agreed.",
        reports: "Here, Mondays at 9 AM",
        connectors: &["github"],
        schedules: &[TemplateSchedule {
            when: "Mondays at 9 AM",
            what: "New advisories and major versions",
            cron: "0 9 * * 1",
            prompt: "Check the repos my owner picked for new security advisories and new major versions since last week. List them here, most urgent first, grouped the way the dependency-upgrade skill says.",
        }],
        events: &[],
        skills: &["dependency-upgrade"],
        example: [
            "1 advisory: http-client 6.19 has a high-severity fix in 6.21.",
            "4 minor upgrades can go in one pull request.",
        ],
        needs_setup: None,
    },
    Template {
        id: "unreviewed-work",
        mascot: "K2",
        category: "coding",
        name: "Unreviewed agent work",
        line: "A daily list of finished agent work nobody has looked at yet.",
        first_chat: "Lists workspaces whose agent finished with changes you haven’t reviewed or turned into a pull request. orcxide already tells you when an agent is waiting on you; this covers what’s done.",
        watches: "Your orcxide workspaces",
        does: "Lists workspaces whose agent finished with changes nobody reviewed or opened a pull request for.",
        reports: "Here, weekdays at 9 AM",
        connectors: &[],
        schedules: &[TemplateSchedule {
            when: "Weekdays at 9 AM",
            what: "Finished work waiting for review",
            cron: "0 9 * * 1-5",
            prompt: "List my owner’s workspaces whose agent finished with changes that have no pull request and no review yet, with the size of each diff and when it finished. Judge folder workspaces by activity only.",
        }],
        events: &[],
        skills: &[],
        example: [
            "mobile-pairing finished yesterday with a 340-line diff, no pull request.",
            "2 more finished this week.",
        ],
        needs_setup: None,
    },
    Template {
        id: "workspace-cleanup",
        mascot: "J1",
        category: "coding",
        name: "Workspace cleanup",
        line: "Finds finished or abandoned workspaces and offers to remove them.",
        first_chat: "Lists workspaces whose pull request merged or that haven’t changed in two weeks, with any uncommitted changes. It removes only the ones you pick.",
        watches: "Your orcxide workspaces and their pull requests",
        does: "Lists workspaces that are done or abandoned, with uncommitted changes; removes only the ones you pick.",
        reports: "Here, Fridays at 4 PM",
        connectors: &["github"],
        schedules: &[TemplateSchedule {
            when: "Fridays at 4 PM",
            what: "Workspaces ready to remove",
            cron: "0 16 * * 5",
            prompt: "List my owner’s workspaces that look done or abandoned, using the workspace-hygiene skill, with anything uncommitted or unpushed. Remove nothing until my owner picks.",
        }],
        events: &[],
        skills: &["workspace-hygiene"],
        example: [
            "6 workspaces are done: their pull requests merged this week.",
            "2 folders haven’t changed since Oct 20.",
        ],
        needs_setup: None,
    },
    Template {
        id: "security-check",
        mascot: "N1",
        category: "coding",
        name: "Security check",
        line: "Looks at merged changes for leaked secrets and risky code.",
        first_chat: "Reviews last week’s merged pull requests in a repo you pick and lists anything that needs a second look, with file and line.",
        watches: "Merged pull requests in the repos you pick",
        does: "Checks them for leaked secrets, injection, missing auth and unsafe defaults.",
        reports: "Here, Mondays at 9 AM and when a pull request merges",
        connectors: &["github"],
        schedules: &[TemplateSchedule {
            when: "Mondays at 9 AM",
            what: "The week’s merged changes",
            cron: "0 9 * * 1",
            prompt: "Review last week’s merged pull requests in the repos my owner picked with the security-checklist skill. List anything that needs a second look, with file and line, or say nothing was found.",
        }],
        events: &[TemplateEvent {
            name: "When a pull request merges: check it",
            source: "github",
            event: "pr_merged",
            prompt: "A pull request merged. Check it with the security-checklist skill and post anything that needs a second look here, with file and line. Stay quiet if nothing does.",
        }],
        skills: &["security-checklist"],
        example: [
            "#4133 logs the full request headers, including the auth token.",
            "Nothing else this week.",
        ],
        needs_setup: None,
    },
    Template {
        id: "release",
        mascot: "D1",
        category: "releases",
        name: "Release readiness",
        line: "Tracks what’s blocking the next release.",
        first_chat: "Keeps a short readiness list: failing checks, pull requests waiting for review, open blockers.",
        watches: "Pull requests, checks and workspaces",
        does: "Keeps a short readiness list: failing checks, pull requests waiting for review, open blockers.",
        reports: "Here, weekday mornings",
        connectors: &["github"],
        schedules: &[TemplateSchedule {
            when: "Weekdays at 9 AM",
            what: "Readiness list",
            cron: "0 9 * * 1-5",
            prompt: "Update the release readiness list with the release-readiness skill: failing checks, pull requests waiting for review, open blockers. Lead with blocked or ready.",
        }],
        events: &[],
        skills: &["release-readiness"],
        example: [
            "1.5 is blocked by one failing check: typecheck on #4121.",
            "Two pull requests still need a review: #4108, #4130.",
        ],
        needs_setup: None,
    },
    Template {
        id: "release-notes",
        mascot: "E1",
        category: "releases",
        name: "Release notes",
        line: "Drafts the next release’s notes from merged pull requests.",
        first_chat: "Finds the last release tag and drafts notes in three groups: new, fixed, changed. You edit them here.",
        watches: "Pull requests merged since the last release",
        does: "Drafts release notes for users in three groups: new, fixed, changed.",
        reports: "Here, when you ask",
        connectors: &["github"],
        schedules: &[],
        events: &[],
        skills: &["release-notes-style"],
        example: [
            "Draft for 1.5: 4 new, 9 fixed, 2 changed.",
            "Biggest change: bots can share skills.",
        ],
        needs_setup: None,
    },
    Template {
        id: "ci-failures",
        mascot: "G1",
        category: "releases",
        name: "CI failures",
        line: "Explains failed checks and keeps a list of flaky ones.",
        first_chat: "Reads the last two weeks of check runs and lists the flaky ones, then explains each failing check on your open pull requests. It starts a fix only after you agree.",
        watches: "Check runs in the repos you pick",
        does: "Tells flaky checks from real failures, explains each failure, and keeps a list of flaky checks.",
        reports: "Here, Mondays at 9 AM and when a check fails",
        connectors: &["github"],
        schedules: &[TemplateSchedule {
            when: "Mondays at 9 AM",
            what: "Flaky checks",
            cron: "0 9 * * 1",
            prompt: "Read the last week of check runs in the repos my owner picked and update the list of flaky checks with the ci-failure-triage skill, worst first.",
        }],
        events: &[TemplateEvent {
            name: "When a check fails: say whether it’s flaky or real",
            source: "github",
            event: "ci_failed",
            prompt: "A check failed. If it isn’t on a branch my owner cares about, stop without posting. Otherwise sort it with the ci-failure-triage skill and post whether it is real, flaky or infrastructure, with the cause.",
        }],
        skills: &["ci-failure-triage"],
        example: [
            "#4130 typecheck: a renamed export, two call sites missed. Fix is one commit.",
            "Flakiest this week: terminal-resize test, 4 of 30 runs.",
        ],
        needs_setup: Some(
            "GitHub can’t filter failures by branch yet, so the bot looks at every failure in the repo and skips the ones that don’t matter. Each one costs a turn.",
        ),
    },
    Template {
        id: "deploy-watch",
        mascot: "I1",
        category: "releases",
        name: "Deploy watch",
        line: "Posts what changed in each deploy and flags failed ones.",
        first_chat: "Gives you an automation address for your deploy tool to call, then summarizes each deploy from the pull requests it shipped.",
        watches: "Calls from your deploy tool",
        does: "Summarizes each deploy from the pull requests it shipped, and flags failed ones.",
        reports: "Here, after each deploy",
        connectors: &["github"],
        schedules: &[],
        events: &[TemplateEvent {
            name: "When your deploy tool calls: summarize the deploy",
            source: "webhook",
            event: "call",
            prompt: "The deploy tool called. Read what it sent, find the pull requests this deploy shipped, and post a short summary here. Lead with a failure if it failed.",
        }],
        skills: &[],
        example: [
            "Production deploy 14:02: 5 pull requests, including the relay retry fix.",
            "Staging deploy failed at migrate: column already exists.",
        ],
        needs_setup: Some(
            "No deploy-tool connector: you add the automation’s address to your deploy tool by hand.",
        ),
    },
    Template {
        id: "support",
        mascot: "A1",
        category: "support",
        name: "Support triage",
        line: "Keeps a list of questions nobody has answered.",
        first_chat: "Lists unanswered questions in the Slack channels you pick, with links, and notes which already have an issue.",
        watches: "Slack channels you pick",
        does: "Lists unanswered questions with links, and notes which already have a Linear issue.",
        reports: "Here, every 2 hours on weekdays",
        connectors: &["slack", "linear"],
        schedules: &[TemplateSchedule {
            when: "Weekdays, every 2 hours from 9 AM to 5 PM",
            what: "Unanswered questions",
            cron: "0 9-17/2 * * 1-5",
            prompt: "List new questions nobody has answered in the Slack channels my owner picked, oldest first, with links. Note which already have an issue.",
        }],
        events: &[],
        skills: &["issue-triage"],
        example: [
            "3 new questions in #help since 11 AM. Oldest: SSH remote keeps disconnecting, 2 hours.",
            "“Can I export a bot?” already has SUP-212.",
        ],
        needs_setup: None,
    },
    Template {
        id: "feedback",
        mascot: "F1",
        category: "support",
        name: "Feedback digest",
        line: "Turns feedback into a weekly list of themes.",
        first_chat: "Groups the last month of feedback in the channels you pick into themes, with counts and quotes.",
        watches: "Slack feedback channels",
        does: "Groups feedback into themes with quotes and counts, and links existing Linear issues.",
        reports: "Here, Mondays at 9 AM",
        connectors: &["slack", "linear"],
        schedules: &[TemplateSchedule {
            when: "Mondays at 9 AM",
            what: "Themes of the week",
            cron: "0 9 * * 1",
            prompt: "Group last week’s feedback in the channels my owner picked into themes with the feedback-themes skill, biggest first.",
        }],
        events: &[],
        skills: &["feedback-themes"],
        example: [
            "Top theme: pasting in the Windows terminal, 7 people, linked ORC-640.",
            "New this week: 3 people asked to export a bot.",
        ],
        needs_setup: None,
    },
    Template {
        id: "bug-intake",
        mascot: "Q1",
        category: "support",
        name: "Bug report intake",
        line: "Turns bug reports in Slack into tracked issues with repro steps.",
        first_chat: "Reads the channel you pick and drafts an issue for each new bug report. It files them only after you approve.",
        watches: "The Slack channel where bugs are reported",
        does: "Drafts a Linear issue with repro steps for each bug report; files it once approved.",
        reports: "Here, when a bug is reported",
        connectors: &["slack", "linear"],
        schedules: &[],
        events: &[TemplateEvent {
            name: "When someone posts in your bugs channel: draft an issue",
            source: "slack",
            event: "message",
            prompt: "Someone posted in the bugs channel. If it reports a bug, draft an issue with the issue-triage skill: title, steps, expected and actual result, and any likely duplicate. Post the draft here; file it only after my owner approves.",
        }],
        skills: &["issue-triage"],
        example: [
            "Drafted: “Terminal freezes after sleep on macOS 27”, steps from the thread.",
            "Possible duplicate of ORC-702.",
        ],
        needs_setup: None,
    },
    Template {
        id: "issue-triage",
        mascot: "R3",
        category: "support",
        name: "GitHub issue triage",
        line: "Labels new issues, finds duplicates and asks for missing details.",
        first_chat: "Goes through the last week of new issues in a repo you pick and proposes labels and duplicates here.",
        watches: "New issues in the repos you pick",
        does: "Proposes labels and duplicates, and lists missing details, for each new issue.",
        reports: "Here, when an issue is opened",
        connectors: &["github"],
        schedules: &[],
        events: &[TemplateEvent {
            name: "When an issue is opened: propose labels and duplicates",
            source: "github",
            event: "issue_opened",
            prompt: "An issue was opened. Triage it with the issue-triage skill and post the proposed labels, likely duplicate and missing details here. Change nothing on GitHub unless my owner said I can.",
        }],
        skills: &["issue-triage"],
        example: [
            "#2210: bug, windows, duplicate of #2188.",
            "#2214 has no version or steps. Ask for them?",
        ],
        needs_setup: None,
    },
    Template {
        id: "briefing",
        mascot: "G1",
        category: "planning",
        name: "Project briefing",
        line: "A weekly brief on the projects you pick.",
        first_chat: "Writes what changed, what’s blocked and what needs a decision for the projects you pick.",
        watches: "Linear projects and GitHub repos",
        does: "Writes what changed, what’s blocked and what needs a decision.",
        reports: "Here, Fridays at 3 PM",
        connectors: &["github", "linear"],
        schedules: &[TemplateSchedule {
            when: "Fridays at 3 PM",
            what: "The brief",
            cron: "0 15 * * 5",
            prompt: "Write this week’s brief on the projects my owner picked with the status-brief skill: changed, blocked, needs a decision.",
        }],
        events: &[],
        skills: &["status-brief"],
        example: [
            "Mobile v2: 6 issues closed, 2 waiting on design.",
            "Needs a decision: ORC-902, push permission copy.",
        ],
        needs_setup: None,
    },
    Template {
        id: "docs-upkeep",
        mascot: "L2",
        category: "planning",
        name: "Docs upkeep",
        line: "Flags docs that no longer match merged code.",
        first_chat: "Reads last week’s merged pull requests and lists docs pages that now say something wrong.",
        watches: "Merged pull requests and the docs in the repos you pick",
        does: "Lists docs pages that no longer match what merged, with the line that is now wrong.",
        reports: "Here, Wednesdays at 10 AM",
        connectors: &["github"],
        schedules: &[TemplateSchedule {
            when: "Wednesdays at 10 AM",
            what: "Docs to update",
            cron: "0 10 * * 3",
            prompt: "Read last week’s merged pull requests in the repos my owner picked and list docs pages that now say something wrong, with the page, the line and what changed.",
        }],
        events: &[],
        skills: &[],
        example: [
            "docs/remote.md still says SSH needs a restart; #4108 removed that.",
            "1 more page mentions the old setting name.",
        ],
        needs_setup: None,
    },
    Template {
        id: "spec-drafts",
        mascot: "T1",
        category: "planning",
        name: "Spec drafting",
        line: "Turns a discussion into a short spec you can share.",
        first_chat: "Give it a Slack thread or a doc. It drafts a one-page spec and asks about anything left open.",
        watches: "Slack threads and docs you hand it",
        does: "Drafts a one-page spec: problem, decision, scope, open questions.",
        reports: "Here, when you ask",
        connectors: &["slack", "google"],
        schedules: &[],
        events: &[],
        skills: &["spec-format"],
        example: [
            "Draft: “Bot sharing v2”. 3 decisions, 2 open questions.",
            "Saved to your Drive as a doc.",
        ],
        needs_setup: None,
    },
    Template {
        id: "backlog-cleanup",
        mascot: "P3",
        category: "planning",
        name: "Backlog cleanup",
        line: "Finds stale, duplicate and unowned issues.",
        first_chat: "Lists issues untouched for 60 days, likely duplicates and issues with no owner, for a team you pick.",
        watches: "Linear issues for the team you pick",
        does: "Lists stale issues, likely duplicates and issues with no owner.",
        reports: "Here, on the 1st of each month",
        connectors: &["linear"],
        schedules: &[TemplateSchedule {
            when: "1st of each month at 9 AM",
            what: "Cleanup list",
            cron: "0 9 1 * *",
            prompt: "List the team’s Linear issues untouched for 60 days, likely duplicates (using the issue-triage skill) and issues with no owner. Change nothing until my owner says so.",
        }],
        events: &[],
        skills: &["issue-triage"],
        example: [
            "14 issues untouched since August.",
            "ORC-511 and ORC-688 look like the same bug.",
        ],
        needs_setup: None,
    },
    Template {
        id: "incident-notes",
        mascot: "H2",
        category: "ops",
        name: "Incident notes",
        line: "Keeps a timeline in an incident channel and drafts the write-up.",
        first_chat: "Follows the incident channel you pick and its threads, keeps a timestamped timeline, and drafts a blameless write-up when it’s over.",
        watches: "The incident channel you pick, and its threads",
        does: "Keeps a timestamped timeline, then drafts a blameless write-up.",
        reports: "Here, during and after an incident",
        connectors: &["slack"],
        schedules: &[],
        events: &[TemplateEvent {
            name: "When someone posts in an incident channel: add it to the timeline",
            source: "slack",
            event: "message",
            prompt: "Someone posted in the incident channel. Add what matters to the timeline with the incident-timeline skill, and read the thread it starts too. Post only when the timeline changes.",
        }],
        skills: &["incident-timeline"],
        example: [
            "14:02 alert fired; 14:09 rollback started; 14:21 errors back to normal.",
            "Write-up draft ready.",
        ],
        needs_setup: None,
    },
    Template {
        id: "oncall-handoff",
        mascot: "B1",
        category: "ops",
        name: "On-call handoff",
        line: "A weekly summary of alerts, incidents and open follow-ups.",
        first_chat: "Reads your alert channel and incident issues from the past week and writes the handoff.",
        watches: "Your alert channel and incident issues",
        does: "Summarizes the week’s alerts and incidents, and lists open follow-ups.",
        reports: "Here, Fridays at 4 PM",
        connectors: &["slack", "linear"],
        schedules: &[TemplateSchedule {
            when: "Fridays at 4 PM",
            what: "Handoff",
            cron: "0 16 * * 5",
            prompt: "Write the on-call handoff for the past week: alerts by count, incidents with a one-line summary each, and open follow-ups with owners.",
        }],
        events: &[],
        skills: &["incident-timeline"],
        example: [
            "12 alerts, 2 incidents. Disk alert on cell-3 fired 5 times.",
            "3 follow-ups still open.",
        ],
        needs_setup: Some(
            "No paging-tool connector: it reads alerts only where they’re posted in Slack.",
        ),
    },
    Template {
        id: "followup",
        mascot: "E1",
        category: "personal",
        name: "Replies you owe",
        line: "Reminds you of replies you still owe.",
        first_chat: "Finds questions to you with no reply, and things you said you’d do, in Slack threads and issue comments.",
        watches: "Slack threads and Linear comments",
        does: "Finds questions to you with no reply, and things you said you’d do.",
        reports: "Here, daily at 4 PM",
        connectors: &["slack", "linear"],
        schedules: &[TemplateSchedule {
            when: "Daily at 4 PM",
            what: "What you still owe",
            cron: "0 16 * * *",
            prompt: "Find questions to my owner with no reply, and things my owner said they’d do, in Slack threads and Linear comments. Oldest first, with links.",
        }],
        events: &[],
        skills: &[],
        example: [
            "You told a teammate “I’ll check tomorrow” in #design, 2 days ago.",
            "ORC-881 has a question for you from yesterday.",
        ],
        needs_setup: None,
    },
    Template {
        id: "standup",
        mascot: "O1",
        category: "personal",
        name: "Daily standup notes",
        line: "What you and your agents did yesterday, and what’s next.",
        first_chat: "Writes yesterday’s notes from your workspaces, merged pull requests and moved issues. You copy them where your team reads them.",
        watches: "Your workspaces, pull requests and issues",
        does: "Writes yesterday’s notes and today’s plan.",
        reports: "Here, weekdays at 9 AM",
        connectors: &["github", "linear"],
        schedules: &[TemplateSchedule {
            when: "Weekdays at 9 AM",
            what: "Standup notes",
            cron: "0 9 * * 1-5",
            prompt: "Write my owner’s standup notes with the status-brief skill: what they and their agents did yesterday (workspaces, merged pull requests, moved issues) and what is next.",
        }],
        events: &[],
        skills: &["status-brief"],
        example: [
            "Yesterday: merged #4121, relay retry. Agents finished 2 workspaces.",
            "Today: ORC-702, review #4130.",
        ],
        needs_setup: None,
    },
    Template {
        id: "email-digest",
        mascot: "I1",
        category: "personal",
        name: "Email digest",
        line: "Twice a day, the emails that need a reply from you.",
        first_chat: "Reads today’s inbox and lists emails that need your reply, newest first. It never sends email.",
        watches: "Your inbox",
        does: "Lists emails that need a reply from you, newest first. Never sends email.",
        reports: "Here, weekdays at 9 AM and 2 PM",
        connectors: &["google"],
        schedules: &[
            TemplateSchedule {
                when: "Weekdays at 9 AM",
                what: "Emails that need you",
                cron: "0 9 * * 1-5",
                prompt: "List emails since yesterday afternoon that need a reply from my owner, newest first, one line each. Skip newsletters and notifications. Never send email.",
            },
            TemplateSchedule {
                when: "Weekdays at 2 PM",
                what: "Emails that need you",
                cron: "0 14 * * 1-5",
                prompt: "List emails since this morning that need a reply from my owner, newest first, one line each. Skip newsletters and notifications. Never send email.",
            },
        ],
        events: &[],
        skills: &[],
        example: [
            "2 need a reply: the security review date, and an invoice question.",
            "14 newsletters skipped.",
        ],
        needs_setup: None,
    },
    Template {
        id: "meeting-prep",
        mascot: "S2",
        category: "personal",
        name: "Meeting prep",
        line: "Before each meeting, the issues, pull requests and docs it’s about.",
        first_chat: "Looks at today’s calendar and writes a short prep note for each meeting.",
        watches: "Your calendar",
        does: "Before each meeting, lists the issues, pull requests and docs it is about.",
        reports: "Here, before each meeting",
        connectors: &["google", "github", "linear"],
        schedules: &[],
        events: &[TemplateEvent {
            name: "15 minutes before a meeting: prep note",
            source: "calendar",
            event: "starting_soon",
            prompt: "A meeting starts in 15 minutes. Write a short prep note: who is in it, and the issues, pull requests and docs it is about, with links.",
        }],
        skills: &[],
        example: [
            "Mobile sync at 11: ORC-902 needs a decision; #4130 is waiting on you.",
            "Doc: “Push permission copy”.",
        ],
        needs_setup: None,
    },
];

/// Each skill a template can give, by the name of its folder, with its `SKILL.md`.
pub const SKILLS: &[(&str, &str)] = &[
    (
        "pr-review-checklist",
        r"---
name: pr-review-checklist
description: How to review a pull request diff and report risky changes, each with file and line.
---

# Reviewing a pull request

Read the whole diff before writing anything. Then read the code around each change that matters: callers, tests, and the files it touches indirectly.

## What to look for

1. **Behaviour changes.** Anything a user or another module would notice: a new default, a removed branch, a different error, changed ordering, a renamed setting.
2. **Edges.** Empty input, a missing value, a second call, a retry, a timeout, concurrent callers, a very large input.
3. **Missing tests.** A new branch or a fixed bug with no test that would fail without the change.
4. **Risky edits.** Migrations, deletes, permission checks, anything that runs on startup, shared state, public APIs and wire formats.
5. **Leftovers.** Debug logging, commented-out code, TODOs that hide a real gap.

## How to report

- One finding per bullet, most serious first.
- Each finding names the file and line (`src/retry.ts:42`) and says what goes wrong, for whom, and when.
- Say how sure you are when you are not sure. Don't pad the list: three real findings beat ten guesses.
- Style and naming only when they hide a bug.
- End with one line: ready to merge, or what must change first.

## Limits

- Report here, in chat. Comment on the pull request only when your owner said you can.
- Never push to someone else's branch.
",
    ),
    (
        "bug-reproduction",
        r"---
name: bug-reproduction
description: Reproduce a reported bug with exact steps before looking for its cause, then report the cause.
---

# Reproducing a bug

A bug you can't make happen on purpose isn't understood yet. Reproduce first, explain second, fix last.

## Steps

1. **Collect the facts.** Version, platform, what the reporter did, what they expected, what happened. Note what is missing and ask for it once.
2. **Write the steps down** as a numbered list someone else could follow, starting from a clean state.
3. **Make it happen.** Run the steps. If it doesn't happen, change one thing at a time (platform, data size, timing, settings) and record each try.
4. **Make it small.** Remove steps until removing any more makes the bug go away.
5. **Prove it with a test** when the code has tests: a failing test is the best repro.
6. **Find where it starts.** Follow the data from the last correct point to the first wrong one. Name the file and line.

## Report

- The steps, whether they reproduce it every time or sometimes (and how often).
- The cause in one or two sentences, with file and line.
- A suggested fix and its risk. Start the fix only after your owner agrees.

If you can't reproduce it, say what you tried and what would help.
",
    ),
    (
        "ci-failure-triage",
        r"---
name: ci-failure-triage
description: Tell a flaky check from a real failure or broken infrastructure, and find the change that started it.
---

# Triaging a failed check

## Sort it first

- **Real failure:** the same test fails the same way on retry, and the failure points at code in the change.
- **Flaky:** it passes on retry with no code change, or fails on unrelated changes too. Look at the last runs of the same check on other branches.
- **Infrastructure:** the runner, network, cache, package registry or a timeout before any test ran. The log ends early or names a service, not your code.

## For a real failure

1. Read the first error, not the last. Later errors are often its echo.
2. Find the commit that started it: the first failing run after a passing one on the same branch.
3. Name the file and line and say why the change broke it.

## For a flaky check

- Keep a list: check name, test name, how many of the last runs failed, the error line.
- Flag a test that fails more than about one run in ten.

## Report

One line per check: name, kind (real, flaky, infrastructure), the cause or the evidence, and the next step. Start a fix only after your owner agrees.
",
    ),
    (
        "release-readiness",
        r#"---
name: release-readiness
description: What blocks a release and how to list it, from failing checks to open blockers.
---

# Release readiness

A release is ready when nothing on this list is open. Keep the list short and current.

## What blocks a release

1. **Failing required checks** on the release branch or on pull requests marked for the release.
2. **Pull requests waiting for review** that the release needs.
3. **Open blocker issues:** labelled blocker, or assigned to the release milestone and not closed.
4. **Unmerged fixes** for a regression found since the last release.

## How to list it

- Group by the four kinds above, with links.
- For each item: who owns it and how long it has been waiting.
- First line: blocked or ready, and the single biggest blocker.
- Leave out anything that doesn't block. Nice-to-haves go in a separate "after the release" line, if at all.

## Keep it honest

- Re-check each item before reporting it; a merged pull request or a green re-run is no longer a blocker.
- Don't mark the release ready on your own. Say it looks ready and let your owner decide.
"#,
    ),
    (
        "release-notes-style",
        r"---
name: release-notes-style
description: Write release notes for users in three groups, new, fixed and changed, without internal detail.
---

# Release notes

Notes are for the people who use the product, not for the people who built it.

## Gather

- Find the last release tag and list every pull request merged since then.
- Skip refactors, test-only changes, dependency bumps with no user effect, and internal tooling.

## Write

Three groups, in this order, each a short bulleted list:

- **New:** things users can do now that they couldn't before.
- **Fixed:** problems users could hit that are gone. Say what used to go wrong, not how it was fixed.
- **Changed:** things that work differently now, including anything removed.

Each bullet is one sentence in plain words. Lead with what the user sees. Leave out code names, file names and internal project names. Link the pull request at the end only if your owner wants links.

## Before sharing

- Put the biggest change first in its group.
- Ask your owner about anything you couldn't tell was user-facing.
- Post the draft here for editing; never publish it yourself.
",
    ),
    (
        "dependency-upgrade",
        r"---
name: dependency-upgrade
description: Upgrade dependencies one group at a time, reading changelogs and running tests, one pull request each.
---

# Upgrading dependencies

## Find what to upgrade

- Security advisories first, by severity.
- Then major versions, then minor and patch updates.
- Use the project's own package manager and its audit command; don't switch tools.

## Group them

- Packages released together (a framework and its plugins) go in one group.
- Each major version upgrade is its own group.
- Minor and patch updates with no advisories can share one group.

## For each group

1. Read the changelog or release notes between the current and the new version. Note breaking changes and anything deprecated that the code uses.
2. Upgrade only that group. Keep the lockfile change in the same commit.
3. Run the build and the tests. Fix what the upgrade broke, or stop and report it.
4. Open one pull request per group. Its description lists the versions, the breaking changes that applied, and what you changed because of them.

## Report

Most urgent first: package, current and new version, why (advisory or major), and the effort you expect. Open pull requests only after your owner agrees.
",
    ),
    (
        "security-checklist",
        r#"---
name: security-checklist
description: What to look for in a merged change for leaked secrets, injection, missing auth checks and unsafe defaults.
---

# Security check of a change

Read each merged change for the problems below. Report only what you can point to.

## Secrets

- Keys, tokens, passwords or private URLs in code, config, tests or fixtures.
- Logs or error messages that print headers, tokens, cookies or full request bodies.

## Injection

- User input reaching a shell command, SQL, a file path, HTML or a template without escaping or a fixed argument list.
- Paths built from input that could leave the intended folder (`..`).

## Access

- A new endpoint, command or route with no permission check, or a check that runs after the work.
- A check that trusts something the caller controls (a header, an ID in the body).

## Unsafe defaults

- Features or debug modes turned on by default, wide CORS, disabled certificate checks, world-readable files.
- New dependencies from unknown publishers, or install scripts.

## Report

- One finding per bullet with file and line, what an attacker could do, and how likely it is.
- If a secret leaked, say so first: it needs rotating, not just deleting.
- Say "nothing found" when nothing is found; don't stretch.
"#,
    ),
    (
        "issue-triage",
        r#"---
name: issue-triage
description: Triage an issue or report, labels, duplicates and missing details, asking for what is missing in one comment.
---

# Triaging an issue

## For each new issue or report

1. **Read it all**, including screenshots and logs.
2. **Kind:** bug, feature request, question, or support. Use the labels the project already has; never invent new ones.
3. **Area:** the part of the product it is about, if the project labels areas.
4. **Duplicates:** search open and recently closed issues for the same symptom. Link the best match and say why it matches.
5. **Missing details:** for a bug, check for version, platform, steps, expected and actual result. List what is missing.

## Asking for details

Ask once, in one comment, for everything missing. Be specific ("Which version? Settings → About shows it.") and polite. Don't ask for what is already there.

## Report

One line per issue: link, proposed kind and labels, likely duplicate (if any), and what is missing. Apply labels, close duplicates or post comments only when your owner said you can.
"#,
    ),
    (
        "feedback-themes",
        r#"---
name: feedback-themes
description: Group feedback into themes with counts and short quotes, linking issues that already exist.
---

# Feedback themes

## Collect

- Read every message in the period and channels you were given. Count people, not messages: one person repeating themselves counts once.
- Skip thanks, chatter and messages you can't tie to the product.

## Group

- A theme is one problem or wish, named in the user's words ("pasting in the terminal drops lines"), not a product area ("terminal").
- Put each message in at most one theme. Leave out themes with a single person unless they are severe.

## For each theme

- How many people, and whether that grew since last time.
- One or two short quotes, as written, with a link.
- The existing issue it matches, if there is one; otherwise say there's none.

## Report

Biggest theme first. Then a short "new this time" line for themes that weren't there before. Keep it to what fits on one screen.
"#,
    ),
    (
        "status-brief",
        r#"---
name: status-brief
description: Write a short status brief, what changed, what is blocked, what needs a decision, in under ten lines.
---

# Status brief

A brief is read in under a minute. Under ten lines, always.

## Three parts

1. **Changed:** what moved since the last brief. Merged pull requests, closed issues, finished work. Group small items ("6 issues closed").
2. **Blocked:** what can't move, and on whom or what. Include how long it has been blocked.
3. **Needs a decision:** questions only a person can answer, with a link to where the question is.

## Rules

- Lead with the part that needs action, if there is one.
- Links instead of descriptions. Numbers instead of adjectives.
- Leave out anything unchanged since the last brief.
- If nothing changed, say so in one line.
"#,
    ),
    (
        "spec-format",
        r"---
name: spec-format
description: Turn a discussion into a one-page spec, problem, decision, scope and open questions.
---

# One-page spec

## Sections

1. **Problem:** who has it, when, and what it costs them. Two or three sentences.
2. **Decision:** what was agreed, stated plainly. If nothing was agreed, say so and list the options.
3. **Scope:** what is in, and what is explicitly out.
4. **Open questions:** each one with who can answer it.

## Rules

- One page. Cut background that doesn't change the decision.
- Use the discussion's own facts; mark anything you inferred.
- Link the source thread or doc at the top.
- Ask your owner about every open question before calling the spec done.
",
    ),
    (
        "incident-timeline",
        r"---
name: incident-timeline
description: Keep a timestamped incident timeline, then draft a blameless write-up when the incident is over.
---

# Incident timeline

## During the incident

- Add an entry for each event that matters: alert fired, someone joined, a cause was suspected or ruled out, a change was made, impact started or ended.
- Each entry: time (with time zone), what happened, link to the message or graph.
- Write facts, not judgements. Note who did something only when it matters for the timeline.

## When it is over

Draft the write-up:

1. **Summary:** what broke, for whom, and for how long.
2. **Timeline:** the entries above, trimmed.
3. **Cause:** what made it happen, and what let it reach users.
4. **What went well and what didn't.**
5. **Follow-ups:** each with an owner to be agreed.

Blameless: describe systems and decisions, never fault people. Post the draft here for your owner to edit.
",
    ),
    (
        "workspace-hygiene",
        r"---
name: workspace-hygiene
description: When an orcxide workspace is done or abandoned, and what to check before removing it.
---

# Workspace hygiene

## Done or abandoned

- **Done:** its pull request merged or closed, and nothing new since.
- **Abandoned:** no changes for two weeks or more and no open pull request.
- **Folder workspaces** have no branch or pull request: judge them by recent activity only.

## Before removing one, check

1. Uncommitted changes. List the files.
2. Commits that were never pushed.
3. A running agent or terminal in it.

Never remove a workspace with uncommitted or unpushed work unless your owner names it and says so.

## Report

A list: workspace, why it looks done or abandoned, and anything from the checks above. Remove only the ones your owner picks, with `orcxide worktree remove`.
",
    ),
];

/// What each skill teaches, as the template pages list it.
pub const SKILL_LINES: &[(&str, &str)] = &[
    (
        "pr-review-checklist",
        "Read a diff for behaviour changes, missing tests and risky edits; cite each finding.",
    ),
    (
        "bug-reproduction",
        "Write down the exact steps that show the bug before looking for its cause.",
    ),
    (
        "ci-failure-triage",
        "Tell a flaky check from a real failure or broken infrastructure, and find the commit that started it.",
    ),
    (
        "release-readiness",
        "What blocks a release and how to list it: checks, reviews, open blockers.",
    ),
    (
        "release-notes-style",
        "Notes for users: new, fixed, changed; leave out refactors and code names.",
    ),
    (
        "dependency-upgrade",
        "Upgrade one group at a time, read the changelog, run the tests, one pull request each.",
    ),
    (
        "security-checklist",
        "Secrets, injection, auth checks and unsafe defaults to look for in a change.",
    ),
    (
        "issue-triage",
        "Label, find duplicates, ask for missing repro details in one comment.",
    ),
    (
        "feedback-themes",
        "Group feedback into themes with counts and short quotes; link existing issues.",
    ),
    (
        "status-brief",
        "Changed, blocked, needs a decision: a brief in under ten lines.",
    ),
    (
        "spec-format",
        "A one-page spec: problem, decision, scope, open questions.",
    ),
    (
        "incident-timeline",
        "Keep a timestamped timeline, then draft a blameless write-up.",
    ),
    (
        "workspace-hygiene",
        "When a workspace is done or abandoned, and what to check before removing it.",
    ),
];
