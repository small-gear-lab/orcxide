//! What orcxide knows besides its terminals: the repositories of the user and their worktrees.

pub mod agent_stats;
mod agents;
mod agy_accounts;
mod ask;
mod base_fetch;
mod bot_cards;
mod bot_chats;
mod bot_folders;
mod bot_github;
mod bot_groups;
mod bot_handed;
mod bot_history;
mod bot_home_chat;
mod bot_import;
mod bot_items;
mod bot_look;
mod bot_look_policy;
mod bot_look_run;
mod bot_memory;
mod bot_mentions;
mod bot_offer;
mod bot_picture;
mod bot_quiet;
mod bot_results;
mod bot_skills;
mod bot_take_over;
mod bot_templates;
mod bot_text_scan;
mod bot_tidy;
mod bots;
mod branch_prefix;
mod branch_switch;
mod chat_visuals;
pub mod checkpoints;
mod compare_base;
mod composer;
mod config;
mod conflict;
pub mod conflict_markers;
mod creation;
mod custom_commands;
mod detached;
mod details;
mod dictation_cleanup;
mod diff;
mod discard;
mod disk;
pub mod doc_links;
mod env_vars;
mod files;
mod filler_words;
pub mod find_text;
mod first_work;
mod folder_workspaces;
mod fork_sync;
mod git;
mod graph;
mod handoff;
mod history;
mod hooks;
mod huge;
mod kept;
mod kept_branch;
mod large_diff;
mod limits;
mod lineage;
mod local_base;
mod localhost_labels;
mod mascots;
pub mod merge_preview;
mod model_classes;
#[cfg(test)]
#[path = "../../orcxide/src/stand_in.rs"]
mod stand_in_program;
pub use agy_accounts::{Agy, AgyAccount, AgyState};
pub use model_classes::{Fold, Listed, family as model_family, folds as model_folds};
mod models;
mod navigation;
mod nested;
pub mod notebook;
pub mod operations;
mod project_icon;
mod projects;
mod prompt;
mod quick_commands;
mod rank;
pub mod rate_limits;
pub mod recipes;
mod redaction;
mod references;
mod registry;
mod remote_url;
mod repack;
mod reply;
mod repository;
mod review_notes;
mod search;
mod secrets;
mod sessions;
mod setup_imports;
pub use setup_imports::without_comments;
mod plugin_skills;
mod shared_links;
pub mod side_by_side;
mod skills;
mod source;
pub mod source_ai;
mod sparse;
mod ssh;
mod state;
pub mod statuses;
mod submodule;
mod symbols;
mod sync;
mod task_folder;
pub mod templates;
pub mod text_encoding;
mod threads;
pub mod transfer;
mod usage;
pub mod usage_history;
mod visibility;
mod vocabulary;
pub mod words;
mod worktree;

pub use agents::{AGENTS, AUTO_APPROVES, Agent, Permissions, agent_of, find_command};
pub use ask::{
    Answer, Question, Stroke, answer_message, claude_strokes, codex_questions_in, codex_strokes,
    is_answered, questions_of, quote_of,
};
pub use base_fetch::{BaseNotice, Cause, Retried, retry_base};
pub use bot_cards::{
    CardKind, ChatCard, ChatCards, Created, HIDDEN_VALUE, ImportDone, ImportPlan, MemorySnapshot,
    PlanItem,
};
pub use bot_chats::ChatNotes;
pub use bot_folders::{
    BotFolder, BotSort, FOLDER_ICON, FOLDER_NAME_MAX_LENGTH, FolderLayout, FolderPlace, FolderRow,
    Folders, HiddenBots, Pinned, WorkerPart,
};
pub use bot_github::{
    AskedIn, BotGitHub, GITHUB_ASK, GITHUB_ASKED, GITHUB_REPLY_MARK, GitHubAsk, GitHubRecords,
    asked_of, github_login, github_prompt, github_repository,
};
pub use bot_groups::{
    GROUP_MEMBERS, Group, GroupError, GroupMessage, Groups, Member, ReplyMode, THREAD_TITLE,
    Thread, Turn as GroupTurn, group_turn,
};
pub use bot_handed::Handed;
pub use bot_history::{MemoryAuthor, MemoryChange, MemoryHistory, MemoryLine, undo_memory_change};
pub use bot_home_chat::HomeChat;
pub use bot_import::{
    EXPORT_PROMPT, FROM_FILE, GUIDE_FILE, ImportApp, ImportCandidate, ImportedFrom, REPLY_MAX,
    filtered_for_import, import_read_refusal, import_sources, name_from_export, name_from_id,
    read_for_import, redact_import_text,
};
pub use bot_items::{
    Item, ItemAnswer, ItemChange, ItemEvent, ItemMark, ItemQuestion, ItemReply, ItemStatus, Items,
    Marking, STALE_CHOICES, STALE_DAYS, Waiting, link_dispatch, link_issue, link_pull,
    stale_reason,
};
pub use bot_look::{
    LOOK_FAILURES_TO_TURN_OFF, LOOK_FOCUS_MAX, Look, LookEnd, LookEvery, LookLimit, LookNews,
    LookRun, LookSetting, Looks, NewSuggestion, Suggestion, SuggestionSource, SuggestionStatus,
    look_now, suggestion_link_label, suggestion_source,
};
pub use bot_look_policy::{look_command_refusal, look_tool_refusal};
pub use bot_look_run::{CodexLook, LookStep, run_claude_look, run_codex_look};
pub use bot_memory::{
    Fact, MEMORY_LINES, add_memory_fact, edit_memory_fact, find_memory_fact, memory_fact_has_words,
    memory_facts, memory_line_count, memory_source_link, read_memory, replace_home_file,
    replace_memory,
};
pub use bot_mentions::{
    Addressed, ChatPick, Named, PickedChat, bot_chat_token, chat_picks, mention_context, mentions,
    with_context, without_context,
};
pub use bot_offer::{BotOffer, BotOffers, HANDED_WORKSPACES_MAX, OfferedWorktree};
pub use bot_picture::folder_picture;
pub use bot_quiet::{BOT_QUIET_MARKER, is_quiet_bot_reply};
pub use bot_results::{
    ChatResults, NoteSeen, Owed, OwedChat, RESULT_NOTE_MAX, ResultNote, result_preamble,
};
pub use bot_skills::{OWN_SKILLS, linked_projects, own_skills, project_skills, set_linked};
pub use bot_take_over::TakeOver;
pub use bot_templates::{
    TEMPLATE_CATEGORIES, TEMPLATES, Template, TemplateMatch, TemplateSchedule, connector_name,
    skill_line,
};
pub use bot_text_scan::{BotTextFlag, is_hidden_character, scan_bot_text};
pub use bot_tidy::{
    TIDY_CHATS, TIDY_FIRST_LOOKBACK, TIDY_UP_AT, Tidies, Tidy, TidyChat, TidyEvery, TidySummary,
    tidy_apply, tidy_offset, tidy_prompt,
};
pub use bots::BOT_PURPOSE_MAX_LENGTH;
pub use bots::{
    BOT_NAME_MAX_LENGTH, BOT_PREAMBLE, Bot, BotError, BotNotifications, BotSettings, Bots, OwnWork,
    UNNAMED_BOT_NAME, WorkChoices, bot_first_prompt, bot_folder_name, bot_instructions,
    bot_kickoff, bot_preamble, is_bot_opening, soul_description, starter_soul, work_change,
};
pub use branch_prefix::{BranchPrefix, branch_prefix_is_invalid, normalize_branch_prefix};
pub use branch_switch::{
    LocalBranch, PickerRow, RemoteBranch, SwitchFailure, SwitchTarget, changed_count,
    local_branches, picker_rows, remote_branches, switch_guarded, valid_branch_name,
};
pub use chat_visuals::{
    Height, HeightGovernor, LEAST_HEIGHT, Labels as VisualLabels, Shown as ShownVisual, TALLEST,
    VISUAL_BYTES, Visual, VisualDocument, VisualSaid, read_visual_message, split_visuals,
    visual_browser_arguments, visual_document, visual_theme_script,
};
pub use compare_base::{base_choices, choose_base, chosen_base, set_review_base};
pub use composer::{
    SlashCommand, Trigger, bare_command, is_image, is_typed_command, pasted_path, slash_commands,
    trigger,
};
pub use config::{
    CONFIG_LIMIT, DefaultTab, RepositoryConfig, TOP_LEVEL_KEYS, YamlProblem, carried,
};
pub use conflict::{
    Abort, Conflict, ConflictKind, Operation, Paused, Resolution, abort, abort_plan,
    conflict_prompt, paused, proceed, resolve, review_conflict_prompt,
};
pub use creation::{Job, Phase as MakingPhase, Step as MakingStep};
pub use custom_commands::{
    CustomCommand, command_description, command_name, custom_commands, plugins_in,
};
pub use detached::{Detached, detached_head, keep_detached_head, saved_branches, saved_prefix};
pub use details::{Details, Link, LinkSource, Naming, Origin};
pub use dictation_cleanup::{DEFAULT_CORRECTION_WORD, cleaned_dictation, cleanup_prompt};
pub use diff::{
    ChangedFile, DiffLine, LARGEST_PICTURE, LineKind, Scope, Version, changed_files,
    changed_files_with, comparison_base, file_diff, file_patches, file_patches_with, file_versions,
    old_text, patch_ends, patch_files, patch_lines, patch_of_text, patch_parts, texts_patch,
    top_of,
};
pub use discard::{Discard, discard, discard_plan, discard_unstaged_plan, restores_submodules};
pub use disk::disk_space;
pub use env_vars::{Dotenv, env_name_is_valid, parse_dotenv};
pub use files::{empty_directories, files, files_apart, follow_links};
pub use filler_words::remove_filler_words;
pub use first_work::{
    branch_name_request, branch_slug, creature_name, humanized, rename_along, rename_branch,
    renameable_branch,
};
pub use fork_sync::{ForkBlocked, ForkSync, ForkSyncMode, is_fork, sync_fork};
pub use git::{Error, Git, LARGEST_SHOWN, Local, as_text, compare_with};
pub use graph::{
    CURRENT_COLOR, CommitAction, GRAPH_PAGE, Graph, GraphFilter, GraphRef, LANE_COLORS, Lane, Node,
    Outcome, Ref, RefKind, Refusal, Row as GraphRow, UPSTREAM_COLOR, commit_action, graph,
    graph_refs, lanes,
};
pub use handoff::{Handoff, bounded_transcript};
pub use history::{Commit, CommitId, HISTORY_LIMIT, History, commit_message, history};
pub use hooks::{Hooks, Step, Trust, brought_setup, environment, run as run_script};
pub use huge::{CHANGES_LIMIT, cap, huge_folders, ignore_folder};
pub use kept_branch::{
    Refusal as BranchRefusal, commits_only_in, force_delete_branch, kept_branch,
    protection as branch_protection,
};
pub use large_diff::{LargeDiff, MAX_DIFF_CHARACTERS, MAX_DIFF_LINES, large_diff, patch_header};
pub use limits::{Limit, claude_limits, codex_limits};
pub use lineage::{can_nest, descendants, resolved_parents};
pub use local_base::{
    Ahead, Behind, NotMoved, behind as behind_local_base, sync_local_base, undo_local_base_sync,
};
pub use localhost_labels::{Proxy as LabelProxy, label_of};
pub use mascots::{
    MASCOT_COLORS, MASCOT_SKY, Worn, mascot_of, mascot_outfits, mascot_svg, outfitted_svg,
    pickable_mascots,
};
pub use models::{
    Model, effort_arguments, effort_name, efforts, model_arguments, models, names_a_model,
    names_an_effort,
};
pub use navigation::{Location, Signature, declares, definitions, name_at, references, signature};
pub use nested::{Folder, scan_folder};
pub use project_icon::{MAX_PICTURE_BYTES, ProjectIcon, favicon_url, github_avatar_url, monogram};
pub use projects::{BOUND_PROJECT_VARIABLE, Places, Project, Projects, SECRET_GRANTS_VARIABLE};
pub use prompt::{add_prompt, clean_prompt, prompt_is_argument};
pub use quick_commands::{
    COMMAND_LIMIT, LABEL_LIMIT, QuickAction, QuickCommand, search_quick_commands,
};
pub use rank::rank;
pub use redaction::redact_secrets;
pub use references::{ReferenceQuery, is_issue_key, parse_reference, reference_identity};
pub use registry::{
    AgentStart, CommandSource, FORMATTER_INCLUDE, Formatter, GithubAccount, JiraDefault,
    OutsideWorktrees, ProjectGroup, Registry, Repository, RepositorySettings, SetupRun,
};
pub use remote_url::{
    address_of as remote_address, commit_url, file_url, identity as remote_identity, origin_remote,
    parts as remote_parts,
};
pub use repack::{PACKS, PACKS_WHILE_BUSY, Repack, repack};
pub use reply::{Quoted, quoted_reply, reply_excerpt, with_reply};
pub use repository::{
    CloneProgress, Progress, clone_repository, clone_repository_asking, create_repository,
    folder_of_url,
};
pub use review_notes::{
    NotesByWorkspace, ReviewNote, ReviewNotes, format_review_notes, markdown_excerpt,
};
pub use search::{HITS, Hit, Query, search, search_with};
pub use secrets::{
    ProjectSecret, SecretCache, SecretSource, SecretTools, check_secrets, secret_environment,
    secret_name_is_allowed,
};
pub use sessions::{
    Aside, Background, CONVERSATION_HITS_MOST, CONVERSATION_HITS_PAGE, Call as ToolCall,
    Change as EditKind, ChatWithin, CodexRewindError, Context, ConversationHit, ConversationOrder,
    ConversationSought, Deleters, FileEdit, LimitCut, Line as EditLine, ListedSubagent, Message,
    Picture, Plan, PromptCache, Roots, Session, Shown, Subagent, SubagentState, Task, TaskStatus,
    Undeletable, Until, UsageLimit, add_resume_arguments, branch_conversation, chat_modified,
    chat_transcript, chat_window, chats_of_gone_workspaces, chats_within, claude_warning,
    codex_history_bytes, conversation, conversations, delete_chat, delete_session, limit_cut,
    listed_subagents, resume_arguments, rewind_codex, search_conversations, session_cache,
    session_file_of, sessions, sessions_where, undeletable,
};
pub use setup_imports::{SetupCandidate, setup_candidates};
pub use skills::{
    Deletion, Reader, SHARED_OWNER, Skill, SkillRoots, SkillSource, SourceKind, add_skill,
    front_matter, remove_skill, skill_deletion, skills, sources,
};
pub use source::{
    Source, branch_change, commit, fetch, push, source, stage, stage_all, stage_paths,
    staged_change, switch, unstage,
};
pub use sparse::{PresetProblem, SparsePreset, checked_out_folders, sparse_directories};
pub use ssh::ssh_hosts;
pub use state::{State, landed, state};
pub use statuses::Status;
pub use submodule::{Submodule, SubmoduleChanges, submodule_changes};
pub use symbols::{Symbol, symbols};
pub use sync::{
    Overwrite, Pulling, Rebase, amend_plan, fast_forward, force_push, overwrite_plan, pull,
    pull_plan, rebase, rebase_plan, sync,
};
pub use task_folder::{
    MANIFEST, MemberCheckout, ProjectMember, TaskFolder, TaskFolders,
    remove::losses as member_losses, remove::whole_loss,
};
pub use threads::{SavedThread, SeenThread, THREAD_DONE_AFTER, ThreadPlace, Threads};
pub use usage::{
    Entry as DiskEntry, Listener, Load, Refused, Running, Seen, TICKS_PER_SECOND, disk_breakdown,
    disk_use, listening, machine_memory, parent_of, process_load, running, scan, stop_listener,
    terminal_loads,
};
pub use visibility::{BUILT_IN_PLACES, added_place, is_place_shown, place_of};
pub use vocabulary::{LONGEST_TERM, MOST_TERMS, Term, spell_terms, terms_for};
pub use worktree::{
    Branch, Changes, Loss, NewWorktree, Removal, Removed, Worktree, base_ref, base_ref_with,
    branches, branches_with, choose_base_ref, chosen_base_ref, create, create_beside,
    create_beside_noting, list, list_with, loss, loss_with, remove, remove_with, slug,
};
