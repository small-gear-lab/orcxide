//! The field of the chat: several lines, names of files, commands and skills to complete, and files to attach.

use crate::workbench::agent_input::{Kept, MESSAGE_NOT_SENT};
use crate::workbench::chat::idle::Then;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use crate::spelling;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::SpellChecker;
use gpui_kit::component::input::{
    Backspace, Enter, Escape, IndentInline, InputEvent, MoveDown, MoveLeft, MoveRight, MoveUp,
    Textarea, TextareaState,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    Reader, bare_command, files, follow_links, is_image, is_typed_command, models, pasted_path,
    rank, skills, slash_commands, trigger, with_reply,
};

use super::Workbench;
use super::mention_chats::{Drill, Level};
use super::side::Side;
use crate::config::{EscapeStop, SendShortcut};
use crate::hidden_characters::{self, Around, Removal};
use crate::i18n::{tr, trf};
use crate::pictures;
use crate::pictures::convert::Refused;
use crate::workbench::chat::commands::{self, Held, Typed};
use crate::workbench::chat::host::{commands_there, files_there, skills_there};
use crate::workbench::chat::pasted_text;
use crate::workbench::chat::rows::Ready;
use crate::workbench::chat::{
    Chat, DecreaseReasoningEffort, EFFORTS, IncreaseReasoningEffort, Reply,
};

/// A file, and the JPEG copy of it, or why it has none.
pub(super) type Converted = (PathBuf, Result<Vec<u8>, Refused>);

/// The JPEG copies of the pictures at `paths`, which takes a while: for the background.
pub(super) fn converted_pictures(paths: Vec<PathBuf>) -> Vec<Converted> {
    paths
        .into_iter()
        .map(|path| {
            let jpeg = pictures::convert::jpeg_of_file(&path);
            (path, jpeg)
        })
        .collect()
}

/// What Enter does in the field, where that is not what the field does by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entered {
    Send,
    /// Send the other way than the follow-up setting says.
    Other,
    Line,
}

/// Orca's `nativeChatEnterAction`: src/shared/native-chat/input/composer/native-chat-send-shortcut.ts at commit
/// 482c3f7633df, Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
const fn enter_means(shortcut: SendShortcut, control: bool, shift: bool) -> Option<Entered> {
    match shortcut {
        SendShortcut::Enter => {
            if control {
                Some(Entered::Other)
            } else {
                None
            }
        }
        SendShortcut::ModEnter => {
            if control {
                Some(Entered::Send)
            } else if shift {
                None
            } else {
                Some(Entered::Line)
            }
        }
        SendShortcut::ShiftEnter => {
            if control {
                Some(Entered::Other)
            } else if shift {
                Some(Entered::Send)
            } else {
                Some(Entered::Line)
            }
        }
    }
}

/// How many names are offered at once.
const OFFERED: usize = 8;
/// A terminal agent takes a return that comes with a paste as part of it, so it is written this much later.
pub(super) const AFTER_PASTE: Duration = Duration::from_millis(500);
/// Between the keys of a command that is typed.
pub(super) const BETWEEN_KEYS: Duration = Duration::from_millis(16);

/// What is written into the terminal of an agent.
pub(super) enum Written {
    Paste(String),
    Keys(Vec<u8>),
}

/// Add to `writes` the pictures that are pasted by themselves, and give the message with the other files named in it,
/// with the wait before it.
fn as_pasted(
    text: &str,
    attached: &[PathBuf],
    writes: &mut Vec<(Duration, Written)>,
) -> (Duration, String) {
    let mut text = text.to_owned();
    let mut wait = Duration::ZERO;
    // A pasted path of a picture attaches the picture itself; other files are named in the message.
    for path in attached {
        let Some(pasted) = pasted_path(path) else {
            continue;
        };
        if is_image(path) {
            writes.push((wait, Written::Paste(pasted)));
            wait = AFTER_PASTE;
            continue;
        }
        let plain = path.to_str() == Some(pasted.as_str());
        if !text.is_empty() {
            text.push('\n');
        }
        if plain {
            text.push('@');
        }
        text.push_str(&pasted);
    }
    (wait, text)
}

/// Whether the chat is one that orcxide drives over the protocol of Claude Code or Codex.
fn is_structured(chat: &Chat) -> bool {
    matches!(chat.kind(), "claude" | "codex")
        && crate::structured::marker(&chat.status_file).exists()
}

/// Add what the CLI of a structured chat listed beside the other names, such as the prompts of MCP servers.
fn add_listed_commands(names: &mut Vec<(String, SharedString)>, status_file: &std::path::Path) {
    let live = crate::structured::Live::read(status_file);
    for (name, about) in live.map_or_default(|live| live.commands) {
        if !names.iter().any(|(had, _)| *had == name) {
            names.push((name, about.into()));
        }
    }
}

/// The commands that the menu of a chat of `agent` offers, with what each is for.
fn offered_commands(agent: &str, structured: bool) -> Vec<(&'static str, &'static str)> {
    if structured {
        return commands::menu(agent);
    }
    slash_commands(agent)
        .iter()
        .map(|c| (c.name, c.description))
        .collect()
}

/// What is said beside an offered model or level of effort.
fn tr_choice(name: &str) -> SharedString {
    let level = EFFORTS.iter().find(|&&(_, level)| level == name);
    level.map_or_else(|| name.to_owned().into(), |&(_, level)| tr(level).into())
}

/// A name that completes what is typed.
pub(super) struct Offer {
    /// Where the word it replaces starts.
    pub(super) start: usize,
    pub(super) insert: String,
    /// What the row says, when that is not what is inserted.
    pub(super) label: Option<SharedString>,
    pub(super) about: SharedString,
    /// The folder of the bot that the row names.
    pub(super) bot: Option<String>,
}

/// What the buttons of the message box follow, of what is not the box's own.
#[derive(Clone, Copy)]
pub(super) struct Controls {
    pub(super) send_shortcut: SendShortcut,
    pub(super) queues: bool,
    /// Whether it is heard now; absent without voice dictation.
    pub(super) dictation: Option<bool>,
    /// Dictation records while its button is held.
    pub(super) holds: bool,
}

/// How long the first Escape waits for the second, as in Orca.
const ESCAPE_CONFIRM: Duration = Duration::from_secs(2);

/// The field of the chat and what goes with it.
pub(super) struct Composer {
    pub(super) input: Entity<TextareaState>,
    pub(super) offered: Vec<Offer>,
    pub(super) selected: usize,
    /// The chats of a bot that are open under `@`.
    pub(super) drill: Option<Drill>,
    /// What was sent before that the field holds.
    pub(super) recall: Option<crate::workbench::chat::recall::Position>,
    /// The start of the word whose list was closed.
    dismissed: Option<usize>,
    /// The directory of the agent, whose files and skills are offered.
    pub(super) directory: Option<PathBuf>,
    files: Vec<String>,
    /// The files were asked for, for the word that is typed now.
    listing: bool,
    pub(super) attached: Vec<PathBuf>,
    /// How many sets of files are being copied to the host of the agent.
    pub(super) copying: usize,
    /// How many sets of pictures are being made into JPEG ones.
    pub(super) converting: usize,
    pub(super) reply: Option<Reply>,
    /// Set by a first Escape that asks for a second one, until that wait is over.
    pub(super) escape_armed: Option<Task<()>>,
    /// Ctrl is held, so that the button says what Enter would do with it.
    control_held: bool,
    /// Why what was written last was not sent.
    pub(super) not_sent: Option<(&'static str, String)>,
    /// What could be written next; it stands in the empty field.
    pub(super) suggestion: Option<String>,
    /// The hidden characters that were taken out of what was put into the field, until that is read.
    hidden: Option<Removal>,
    /// What the field held, so that only what an edit put in is cleaned.
    held: String,
    _events: Subscription,
}

impl Composer {
    pub(super) fn check_spelling(&self, on: bool, cx: &mut Context<Workbench>) {
        let checker = on.then(|| Rc::new(spelling::System) as Rc<dyn SpellChecker>);
        self.input
            .update(cx, |input, cx| input.set_spell_checker(checker, cx));
    }

    /// Put `words` into the box, after what is typed there, unsent.
    pub(super) fn draft(&mut self, words: &str, window: &mut Window, cx: &mut App) {
        let (words, removed) = hidden_characters::strip(words, Around::default());
        self.report_hidden(removed);
        let words = words.as_str();
        self.input.update(cx, |input, cx| {
            let typed = input.value();
            let words = if typed.trim().is_empty() {
                words.to_owned()
            } else {
                format!("{typed}\n{words}")
            };
            input.set_value(words, window, cx);
            input.focus(window, cx);
        });
    }

    pub(super) fn report_hidden(&mut self, removed: Option<Removal>) {
        match (&mut self.hidden, removed) {
            (Some(said), Some(removed)) => said.merge(removed),
            (None, removed) => self.hidden = removed,
            (Some(_), None) => {}
        }
    }

    /// Take the hidden characters out of what was just pasted, dropped or typed, as Orca does.
    fn clean(&mut self, window: &mut Window, cx: &mut App) {
        let value = self.input.read(cx).value();
        if let Some(edit) = hidden_characters::strip_edit(&self.held, &value) {
            let kept = edit.kept;
            self.report_hidden(Some(edit.removed));
            self.input.update(cx, |input, cx| {
                input.set_selected_range(edit.start..edit.until, cx);
                input.replace(kept, window, cx);
            });
        }
        let value = self.input.read(cx).value();
        // A draft that held words and is empty now was sent or cleared.
        if value.is_empty() && !self.held.is_empty() {
            self.hidden = None;
        }
        self.held = value.to_string();
    }

    /// The directory of the agent.
    pub(super) fn directory(&self) -> Option<&std::path::Path> {
        self.directory.as_deref()
    }

    pub(super) fn new(
        directory: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(tr("Message the agent"))
                .auto_grow(1, 8)
                .submit_on_enter(true)
        });
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => {
                // It is said until the words change: the Enter that was refused is told as a change too.
                if let Some(composer) = this.composer_mut() {
                    composer.clean(window, cx);
                    let value = composer.input.read(cx).value();
                    composer
                        .not_sent
                        .take_if(|(_, of)| value.trim_end_matches('\n') != of);
                }
                this.answered_chat(cx);
                this.suggest(window, cx);
            }
            InputEvent::PressEnter { shift: false, .. } => this.say(false, window, cx),
            _ => {}
        });
        Self {
            input,
            offered: Vec::new(),
            drill: None,
            selected: 0,
            recall: None,
            dismissed: None,
            directory,
            files: Vec::new(),
            listing: false,
            attached: Vec::new(),
            copying: 0,
            converting: 0,
            reply: None,
            escape_armed: None,
            control_held: false,
            not_sent: None,
            suggestion: None,
            hidden: None,
            held: String::new(),
            _events: events,
        }
    }
}

impl Workbench {
    pub(super) fn composer_mut(&mut self) -> Option<&mut Composer> {
        self.chat.as_mut().map(|chat| &mut chat.composer)
    }

    /// The commands of the user and of the agent that come after those of the menu.
    fn add_more_commands(
        &self,
        names: &mut Vec<(String, SharedString)>,
        agent: &str,
        structured: bool,
    ) {
        let custom = self.command_names(agent);
        let new: Vec<_> = custom
            .into_iter()
            .filter(|(name, _)| !names.iter().any(|(had, _)| had == name))
            .collect();
        names.extend(new);
        if let Some(chat) = self.chat.as_ref().filter(|_| structured) {
            add_listed_commands(names, &chat.status_file);
        }
        if let Some(chat) = &self.chat {
            for (name, about) in crate::acp::commands(&chat.status_file) {
                if !names.iter().any(|(had, _)| *had == name) {
                    names.push((name, about.into()));
                }
            }
        }
    }

    /// Offer what completes the word before the cursor.
    pub(super) fn suggest(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        let agent = chat.kind().to_owned();
        let structured = is_structured(chat);
        let input = chat.composer.input.read(cx);
        let (value, cursor) = (input.value(), input.cursor());
        if structured && self.suggest_argument(&value, cursor, cx) {
            return;
        }
        let end = match self.mention_level(&value, cursor) {
            Level::Chats => return self.offer_chats(cx),
            // Back at the bots: they are found by what stood there when their chats were opened.
            Level::Bots(at) => at.unwrap_or(cursor),
        };
        let Some(chat) = &self.chat else {
            return;
        };
        let typed = value.get(..end).and_then(|before| trigger(before, &agent));
        let typed = typed.filter(|t| chat.composer.dismissed != Some(t.start));
        let Some(typed) = typed else {
            if let Some(composer) = self.composer_mut() {
                composer.offered.clear();
                composer.listing = false;
                composer.dismissed = composer.dismissed.filter(|&start| start < cursor);
            }
            cx.notify();
            return;
        };
        let (sigil, start, query) = (typed.sigil, typed.start, typed.query.to_owned());
        if sigil != '@' {
            self.ask_host_skills(window, cx);
        }
        let Some(chat) = &self.chat else {
            return;
        };
        let mut names: Vec<(String, SharedString)> = Vec::new();
        // The first of the names are bots, by their folders.
        let mut folders = Vec::new();
        if sigil == '@' {
            if !chat.composer.listing {
                self.list_files(window, cx);
            }
            for (folder, name, about) in self.bot_names(&agent) {
                folders.push(folder);
                names.push((name, about));
            }
            if let Some(chat) = &self.chat {
                names.extend(
                    chat.composer
                        .files
                        .iter()
                        .map(|file| (file.clone(), SharedString::default())),
                );
            }
        } else {
            // A command starts the message; a skill can be named anywhere.
            if sigil == '/' && start == 0 {
                names.extend(
                    offered_commands(&agent, structured)
                        .into_iter()
                        .map(|(name, about)| (name.to_owned(), tr(about).into())),
                );
            }
            names.extend(self.skill_names(&agent));
            if sigil == '/' && start == 0 {
                self.add_more_commands(&mut names, &agent, structured);
            }
        }
        let labels: Vec<String> = names.iter().map(|(name, _)| name.clone()).collect();
        let offered = rank(&query, &labels)
            .into_iter()
            // The whole menu of a structured chat is short enough to be shown.
            .take(if structured && sigil == '/' {
                OFFERED * 2
            } else {
                OFFERED
            })
            .map(|at| {
                let (name, about) = names[at].clone();
                let mut listed = offered_commands(&agent, structured).into_iter();
                let command = listed.any(|(listed, _)| listed == name);
                let insert = match sigil {
                    // A bot is named as it is called: the whole name is looked for after the `@`.
                    '@' if at < folders.len() => format!("@{name}"),
                    '@' if name.contains(' ') => format!("@\"{name}\""),
                    '@' => format!("@{name}"),
                    // Codex calls its skills with `$`.
                    _ if agent == "codex" && !command => format!("${name}"),
                    _ => format!("/{name}"),
                };
                Offer {
                    start,
                    insert,
                    label: None,
                    about,
                    bot: folders.get(at).cloned(),
                }
            })
            .collect();
        if let Some(composer) = self.composer_mut() {
            composer.offered = offered;
            composer.selected = 0;
        }
        cx.notify();
    }

    /// The models or the levels of effort of a structured chat, by their values and names.
    fn choices(chat: &Chat, command: &str) -> Vec<(String, String)> {
        let live = crate::structured::Live::read(&chat.status_file).unwrap_or_default();
        let claude = chat.kind() == "claude";
        let owned = |(value, name): (&str, &str)| (value.to_owned(), name.to_owned());
        if command == "model" {
            if claude && live.models.is_empty() {
                return models("claude")
                    .iter()
                    .map(|m| owned((m.id, m.name)))
                    .collect();
            }
            return live.models.into_iter().map(|m| (m.id, m.name)).collect();
        }
        let current = live.model.unwrap_or_default();
        let named = live.models.into_iter().find(|model| model.id == current);
        let efforts = named.map(|model| model.efforts);
        let efforts = efforts.filter(|efforts| !efforts.is_empty());
        efforts.map_or_else(
            || EFFORTS.iter().map(|&level| owned(level)).collect(),
            |efforts| efforts.into_iter().map(|e| (e.clone(), e)).collect(),
        )
    }

    /// Offer the choices of `/model` or `/effort` of a structured chat while its argument is typed; false when that
    /// is not what is typed.
    fn suggest_argument(&mut self, value: &str, cursor: usize, cx: &mut Context<Self>) -> bool {
        let Some(chat) = &self.chat else {
            return false;
        };
        let Some(before) = value.get(..cursor).filter(|before| !before.contains('\n')) else {
            return false;
        };
        let Some((command, query)) = ["model", "effort"].into_iter().find_map(|command| {
            let rest = before.strip_prefix('/')?.strip_prefix(command)?;
            Some((command, rest.strip_prefix(' ')?))
        }) else {
            return false;
        };
        let start = cursor - query.len();
        if chat.composer.dismissed == Some(start) {
            return false;
        }
        let choices = Self::choices(chat, command);
        let labels: Vec<String> = choices
            .iter()
            .map(|(value, name)| format!("{value} {name}"))
            .collect();
        let offered = rank(query, &labels)
            .into_iter()
            .map(|at| {
                let (value, name) = choices[at].clone();
                Offer {
                    start,
                    insert: value,
                    about: tr_choice(&name),
                    label: None,
                    bot: None,
                }
            })
            .collect();
        if let Some(composer) = self.composer_mut() {
            composer.offered = offered;
            composer.selected = 0;
        }
        cx.notify();
        true
    }

    /// Do what a structured chat does with a command that is not for its agent; false when the words are.
    fn chat_command(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(chat) = self.chat.as_ref().filter(|chat| is_structured(chat)) else {
            return false;
        };
        let (pane, agent) = (chat.pane, chat.kind().to_owned());
        let attached = !chat.composer.attached.is_empty();
        let name = text.strip_prefix('/').unwrap_or_default();
        let name = name.split_whitespace().next().unwrap_or_default();
        let choices = Self::choices(chat, name);
        let held = Held {
            working: Self::works(chat),
            asked: Self::holds_input(chat),
        };
        let custom = self.command_names(&agent);
        let skills = self.skill_names(&agent);
        let own = |name: &str| custom.iter().chain(&skills).any(|(had, _)| had == name);
        let done = commands::typed(&agent, text, &choices, held, own);
        if done == Typed::Message {
            return false;
        }
        // What is not sent stays in the field, without the line that its Enter left.
        let kept = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.fill(text, window, cx);
            this.dismiss_offers(cx);
        };
        if attached {
            kept(self, window, cx);
            let why = tr("Remove attachments before using a chat-session command.");
            self.sidebar.report(why.to_owned());
            cx.notify();
            return true;
        }
        match done {
            Typed::Message => {}
            Typed::Refused(why) => {
                kept(self, window, cx);
                self.sidebar.report(why);
                cx.notify();
            }
            Typed::Choose(command) => self.fill(&format!("/{command} "), window, cx),
            Typed::Run(line) => {
                self.fill("", window, cx);
                let writes = vec![
                    (Duration::ZERO, Written::Paste(line)),
                    (AFTER_PASTE, Written::Keys(b"\r".to_vec())),
                ];
                self.write_to(pane, &agent, writes, Kept::Nothing, cx);
            }
            Typed::Servers => {
                self.fill("", window, cx);
                self.open_mcp_tray(window, cx);
            }
            Typed::Sessions(query) => {
                self.fill("", window, cx);
                if self.shown_side() != Some(Side::Sessions) {
                    self.toggle_side(Side::Sessions, window, cx);
                }
                if let Some(filter) = self.past.as_ref().map(|past| past.filter.clone()) {
                    filter.update(cx, |input, cx| input.set_value(query, window, cx));
                    self.search_past(cx);
                }
            }
        }
        true
    }

    /// Put `words` in place of what is in the field.
    fn fill(&mut self, words: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composer) = self.composer_mut() else {
            return;
        };
        composer.offered.clear();
        composer.drill = None;
        composer.dismissed = None;
        let input = composer.input.clone();
        input.update(cx, |input, cx| {
            input.set_value(words.to_owned(), window, cx);
            input.set_selected_range(words.len()..words.len(), cx);
            input.focus(window, cx);
        });
        self.suggest(window, cx);
    }

    /// The bots that a message can name, with what each is for. Only the agents whose hooks read what orcxide adds
    /// can be told how to ask one, and a bot of this computer cannot be asked from a host.
    fn bot_names(&self, agent: &str) -> Vec<(String, String, SharedString)> {
        let Some(chat) = self.chat.as_ref().filter(|chat| chat.host.is_none()) else {
            return Vec::new();
        };
        if !matches!(agent, "claude" | "codex") {
            return Vec::new();
        }
        let here = chat.composer.directory.as_deref();
        // The chat's own bot comes first: its other chats are under it.
        let own = |bot: &&orcxide_core::Bot| here == Some(bot.home.as_path());
        let mine = self.bots.list.iter().filter(own);
        let mine = mine.filter(|bot| !bot.settings.paused);
        mine.chain(self.bots.list.iter().filter(|bot| !own(bot)))
            .map(|bot| {
                let about = if bot.settings.paused {
                    Some(tr("Paused").to_owned())
                } else {
                    crate::bot_hook::purpose(bot)
                };
                let about = about.unwrap_or_default().into();
                (bot.folder.clone(), bot.name.clone(), about)
            })
            .collect()
    }

    /// The skills `agent` reads, with what each is for.
    fn skill_names(&self, agent: &str) -> Vec<(String, SharedString)> {
        // The skills of this machine are not those of an agent on a host, which reads those of the host.
        let on_host = self.chat.as_ref().and_then(|c| c.host.as_ref());
        let read = if let Some(host) = on_host {
            host.skills.clone().unwrap_or_default()
        } else {
            let Some(roots) = self.skill_roots.as_ref() else {
                return Vec::new();
            };
            let directory = self
                .chat
                .as_ref()
                .and_then(|c| c.composer.directory.as_deref());
            skills(roots, directory)
        };
        let mut found: Vec<(String, SharedString)> = read
            .into_iter()
            .filter(|skill| (skill.reader == Reader::Claude) == (agent == "claude"))
            .map(|skill| (skill.name, skill.description.into()))
            .collect();
        found.dedup_by(|a, b| a.0 == b.0);
        found
    }

    /// Ask the host of the chat for its skills, once.
    fn ask_host_skills(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(chat) = self.chat.as_mut() else {
            return;
        };
        let pane = chat.pane;
        let Some(host) = chat.host.as_mut().filter(|host| host.skills.is_none()) else {
            return;
        };
        host.skills = Some(Vec::new());
        let files = host.files.clone();
        let asking =
            cx.background_spawn(async move { (skills_there(&files), commands_there(&files)) });
        cx.spawn_in(window, async move |this, cx| {
            let (found, commands) = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.with_chat(pane, |this| {
                    if let Some(host) = this.chat.as_mut().and_then(|c| c.host.as_mut()) {
                        host.skills = Some(found);
                        host.commands = commands;
                    }
                    this.suggest(window, cx);
                });
            });
        })
        .detach();
    }

    /// Read the files of the directory of the agent, to complete one.
    fn list_files(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(chat) = self.chat.as_mut() else {
            return;
        };
        let on_host = chat.host.as_ref().map(|host| host.files.clone());
        let (pane, composer) = (chat.pane, &mut chat.composer);
        composer.listing = true;
        let directory = composer.directory.clone();
        if directory.is_none() && on_host.is_none() {
            return;
        }
        let follow = self.prefs.follow_symlinks;
        let listing = cx.background_spawn(async move {
            if let Some(there) = on_host {
                return files_there(&there);
            }
            let directory = directory.unwrap_or_default();
            let mut found = files(&directory);
            if follow {
                follow_links(&directory, &mut found);
            }
            found
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = listing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.with_chat(pane, |this| {
                    if let Some(composer) = this.composer_mut() {
                        composer.files = found;
                    }
                    this.suggest(window, cx);
                });
            });
        })
        .detach();
    }

    /// Shift and an arrow select in the field where the effort can not be stepped.
    fn on_effort_keys(composer: Div, cx: &Context<Self>) -> Div {
        composer
            .on_action(cx.listener(|this, _: &IncreaseReasoningEffort, _, cx| {
                if !this.step_effort(true, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &DecreaseReasoningEffort, _, cx| {
                if !this.step_effort(false, cx) {
                    cx.propagate();
                }
            }))
    }

    /// Move the choice in the list of names; false when there is no list.
    fn step_offer(&mut self, step: isize, cx: &mut Context<Self>) -> bool {
        let Some(composer) = self.composer_mut().filter(|c| !c.offered.is_empty()) else {
            return false;
        };
        composer.selected = super::around(composer.selected, step, composer.offered.len());
        cx.notify();
        true
    }

    /// Put the chosen name in place of the word that is typed; false when there is nothing to put.
    fn accept_offer(
        &mut self,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(composer) = self.composer_mut() else {
            return false;
        };
        let Some(offer) = composer.offered.get(at.unwrap_or(composer.selected)) else {
            return false;
        };
        let (start, insert) = (offer.start, offer.insert.clone());
        let folder = offer.bot.clone();
        let here = composer.directory.clone();
        // The chat's own bot named alone would be this chat's own bot: its row opens its chats.
        let own =
            self.bots.list.iter().any(|bot| {
                folder.as_ref() == Some(&bot.folder) && here.as_ref() == Some(&bot.home)
            });
        if own {
            return self.open_mention_chats(at, cx);
        }
        let Some(composer) = self.composer_mut() else {
            return false;
        };
        let input = composer.input.clone();
        composer.offered.clear();
        composer.drill = None;
        composer.listing = false;
        let typed = {
            let input = input.read(cx);
            input.value().get(start..input.cursor()).map(str::to_owned)
        };
        // A name that is typed whole is sent by Enter, not completed again.
        if at.is_none() && typed.as_deref() == Some(insert.as_str()) {
            cx.notify();
            return false;
        }
        input.update(cx, |input, cx| {
            let cursor = input.cursor();
            input.set_selected_range(start..cursor, cx);
            input.replace(format!("{insert} "), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
        true
    }

    fn dismiss_offers(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(composer) = self.composer_mut() else {
            return false;
        };
        let Some(start) = composer.offered.first().map(|offer| offer.start) else {
            return false;
        };
        composer.dismissed = Some(start);
        composer.drill = None;
        composer.offered.clear();
        cx.notify();
        true
    }

    /// Attach these files to the next message. A picture that the agents cannot read goes as a JPEG copy of it.
    pub(super) fn attach(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let (converted, plain): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .iter()
            .cloned()
            .partition(|path| pictures::convert::convertible(path));
        self.attach_as_they_are(&plain, cx);
        if converted.is_empty() {
            return;
        }
        let Some(chat) = &mut self.chat else {
            return;
        };
        let pane = chat.pane;
        // A full picture takes a while to decode: what is sent meanwhile would leave it behind.
        chat.composer.converting += 1;
        let converting = cx.background_spawn(async move { converted_pictures(converted) });
        cx.spawn(async move |this, cx| {
            let converted = converting.await;
            let _ = this.update(cx, |this, cx| {
                let mut chats = this.chat.iter_mut().chain(&mut this.care.beside);
                let Some(chat) = chats.find(|chat| chat.pane == pane) else {
                    return;
                };
                chat.composer.converting = chat.composer.converting.saturating_sub(1);
                this.with_chat(pane, |this| {
                    let paths = this.keep_converted(converted, cx);
                    this.attach_as_they_are(&paths, cx);
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn attach_as_they_are(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let host = self.chat.as_ref().and_then(|chat| chat.host.as_ref());
        if let Some(files) = host.map(|host| host.files.clone()) {
            self.attach_on_host(files, paths.to_vec(), cx);
            return;
        }
        for path in paths {
            if pasted_path(path).is_none() {
                self.sidebar.report(trf(
                    "{} cannot be attached",
                    &[&format!("{:?}", path.display().to_string())],
                ));
            } else if let Some(composer) = self.composer_mut()
                && !composer.attached.contains(path)
            {
                composer.attached.push(path.clone());
            }
        }
        cx.notify();
    }

    /// Keep the JPEG copies, and say which files could not be made into one; those go as they are.
    pub(super) fn keep_converted(&mut self, converted: Vec<Converted>, cx: &App) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let (mut pages, mut failed) = (Vec::new(), Vec::new());
        for (path, jpeg) in converted {
            match jpeg {
                Ok(jpeg) => {
                    let image = Image::from_bytes(ImageFormat::Jpeg, jpeg);
                    paths.push(self.keep_image(&image, cx).unwrap_or(path));
                }
                Err(refused) => {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    let named = name.to_string_lossy().into_owned();
                    match refused {
                        Refused::Pages => pages.push(named),
                        Refused::Failed => failed.push(named),
                    }
                    paths.push(path);
                }
            }
        }
        let mut notice = Vec::new();
        if !pages.is_empty() {
            notice.push(trf(
                "{} has several pages, so it attached as a file instead of one JPEG.",
                &[&pages.join(", ")],
            ));
        }
        if !failed.is_empty() {
            notice.push(trf(
                "Couldn't convert {} to JPEG, so it attached as a file. The image may be damaged.",
                &[&failed.join(", ")],
            ));
        }
        if !notice.is_empty() {
            self.sidebar.report(notice.join(" "));
        }
        paths
    }

    /// Ask the desktop for files to attach.
    fn browse_attachments(&self, window: &Window, cx: &Context<Self>) {
        let Some(pane) = self.chat.as_ref().map(|chat| chat.pane) else {
            return;
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("Attach").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    this.with_chat(pane, |this| this.attach(&paths, cx));
                }
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    this.sidebar.report(error.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Keep a pasted picture in a file of its own, which the agent can read.
    fn keep_image(&mut self, image: &Image, cx: &App) -> Option<PathBuf> {
        // Without a place for the data of the user, it goes with what else is kept while the computer runs.
        let directory = pictures::chat_folder(cx).or_else(|| {
            let status = self.status_directory.as_ref()?;
            Some(status.parent()?.join("attachments"))
        })?;
        match pictures::save(&directory, image, true) {
            Ok(file) => Some(file),
            Err(error) => {
                self.sidebar
                    .report(format!("{}: {error}", directory.display()));
                None
            }
        }
    }

    /// The files of the clipboard, and those that its pictures are kept in.
    pub(super) fn clipboard_files(&mut self, item: &ClipboardItem, cx: &App) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let jpeg = (image.format == ImageFormat::Tiff)
                        .then(|| pictures::convert::jpeg_of(&image.bytes).ok())
                        .flatten()
                        .map(|jpeg| Image::from_bytes(ImageFormat::Jpeg, jpeg));
                    paths.extend(self.keep_image(jpeg.as_ref().unwrap_or(image), cx));
                }
                ClipboardEntry::ExternalPaths(copied) => {
                    paths.extend_from_slice(copied.paths());
                }
                ClipboardEntry::String(_) => {}
            }
        }
        paths
    }

    /// Attach the pictures and files of the clipboard; false when it holds none, so that its text is pasted.
    pub(super) fn paste_attachments(
        &mut self,
        item: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> bool {
        let paths = self.clipboard_files(item, cx);
        if paths.is_empty() {
            return self.paste_long_text(item, cx);
        }
        self.attach(&paths, cx);
        true
    }

    /// Attach a long paste into a structured chat as a file; false leaves it to be pasted into the field.
    fn paste_long_text(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let Some(chat) = self.chat.as_ref().filter(|chat| is_structured(chat)) else {
            return false;
        };
        let Some(text) = item.text() else {
            return false;
        };
        let held = chat.composer.input.read(cx).value().len();
        if text.len() < pasted_text::LONG_PASTE && held + text.len() <= pasted_text::MESSAGE_LIMIT {
            return false;
        }
        let (text, removed) = hidden_characters::strip(&text, Around::default());
        let directory = pictures::chat_folder(cx).or_else(|| {
            let status = self.status_directory.as_ref()?;
            Some(status.parent()?.join("attachments"))
        });
        let Some(directory) = directory else {
            return false;
        };
        match pictures::save_text(&directory, &text) {
            Ok(file) => {
                if let Some(composer) = self.composer_mut() {
                    composer.report_hidden(removed);
                }
                self.attach(&[file], cx);
                true
            }
            Err(error) => {
                // The words are not lost: they go into the field.
                self.sidebar
                    .report(format!("{}: {error}", directory.display()));
                false
            }
        }
    }

    /// Write these into the terminal of `pane`, one after the other, each after its wait. What was asked to be
    /// written before goes first.
    /// Nothing more is written once the agent `kind` does not read the terminal, and `kept` is given back.
    pub(super) fn write_to(
        &mut self,
        pane: super::Id,
        kind: &str,
        writes: Vec<(Duration, Written)>,
        kept: Kept,
        cx: &Context<Self>,
    ) {
        let kind = kind.to_owned();
        let before = self.writing.take();
        self.writing = Some(cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let mut kept = Some(kept);
            for (wait, written) in writes {
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
                let told = this.update(cx, |this, cx| {
                    let reader = this.reader(Some(&kind));
                    // A pane that was closed takes its field with it.
                    let Some(held) = this.panes.get(&pane) else {
                        return false;
                    };
                    let view = held.view.read(cx);
                    let written = match written {
                        Written::Paste(text) => view.paste_to(&reader, &text),
                        Written::Keys(keys) => view.type_to(&reader, keys),
                    };
                    if !written && let Some(kept) = kept.take() {
                        this.keep_unsent(pane, &kind, kept, cx);
                    }
                    written
                });
                if !matches!(told, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Whether the conversation of the chat is being taken back, which is said: nothing is sent to it meanwhile.
    fn held_by_rewind(&mut self, cx: &mut Context<Self>) -> bool {
        let pane = self.chat.as_ref().map(|chat| chat.pane);
        let held = pane.is_some() && self.care.rewinding == pane;
        if held {
            let why = tr("Wait for the conversation to go back to the earlier message.");
            self.sidebar.report(why.to_owned());
            cx.notify();
        }
        held
    }

    /// `/usage` in the field opens the account of the chat in place of being sent. A chat of a host types it: its
    /// account is over there.
    fn show_chat_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(chat) = self.chat.as_ref().filter(|chat| chat.host.is_none()) else {
            return false;
        };
        let (agent, input) = (chat.agent.clone(), chat.composer.input.clone());
        if !self.open_chat_usage(&agent, window, cx) {
            return false;
        }
        input.update(cx, |input, cx| input.set_value("", window, cx));
        true
    }

    /// Leave `value` in the field, without the line that its Enter left, and say that it was not sent.
    fn leave_unsent(
        &mut self,
        pane: super::Id,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat.as_ref() else {
            return;
        };
        let typed = value.trim_end_matches('\n').to_owned();
        let end = typed.len();
        chat.composer.input.clone().update(cx, |input, cx| {
            input.set_value(typed, window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.say_not_sent(pane, MESSAGE_NOT_SENT, cx);
    }

    /// Take a command of the composer that the chat answers itself; false for words that go to the agent.
    fn own_command(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        command == "/usage" && self.show_chat_usage(window, cx)
            || self.fork_command(command, window, cx)
            || command == "/mcp" && self.open_mcp_tray(window, cx)
    }

    /// Send what is in the field, with what is attached, to the agent.
    pub(super) fn say(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.held_by_rewind(cx) {
            return;
        }
        // What is still being copied or converted would be left behind.
        let Some(chat) = self
            .chat
            .as_ref()
            .filter(|c| c.composer.copying == 0 && c.composer.converting == 0)
        else {
            return;
        };
        let value = chat.composer.input.read(cx).value();
        let mut text = value.trim_end_matches('\n').to_owned();
        let attached = chat.composer.attached.clone();
        if text.trim().is_empty() && attached.is_empty() {
            return;
        }
        let (pane, agent) = (chat.pane, chat.kind().to_owned());
        // A stopped agent is started again; what was to be sent goes once it takes input.
        if self.rests(pane) || self.care.rest.waking.contains(&pane) {
            let then = Then::Say {
                value: value.to_string(),
                reverse,
            };
            self.wake_chat(pane, then, window, cx);
            return;
        }
        // What is typed where the agent does not read would be run by the shell: it stays in the field.
        if !self.agent_reads(pane, Some(&agent), cx) {
            self.leave_unsent(pane, &value, window, cx);
            return;
        }
        if attached.is_empty() && self.own_command(text.trim(), window, cx)
            || self.chat_command(&text, window, cx)
        {
            return;
        }
        let Some(chat) = self.chat.as_ref() else {
            return;
        };
        // The client of a structured chat has no screens of its own, and takes a command as it is pasted.
        let structured = is_structured(chat);
        let typed = value.trim_end_matches('\n').to_owned();
        // A command goes as it is: the agent would not take it for one after a quote.
        if let Some(reply) = &chat.composer.reply
            && !text.trim().is_empty()
            && !text.starts_with(['/', '!'])
        {
            text = with_reply(&text, reply.agent.as_deref(), &reply.excerpt);
        }
        // A command and a file go at once; what is only words waits for the turn to end.
        let typed_out = !structured && is_typed_command(&agent, &text);
        let waits = attached.is_empty() && !typed_out;
        let queued = self.kept_for_later(pane, waits.then_some(text.as_str()), reverse, cx);
        let mut writes = Vec::new();
        let shows_terminal = !structured
            && attached.is_empty()
            && bare_command(&agent, &text).is_some_and(|c| c.opens_in_terminal);
        if queued {
            // It is kept; only the field is emptied below.
        } else if attached.is_empty() && typed_out {
            // Ctrl+U takes away what was left in its field.
            writes.push((Duration::ZERO, Written::Keys(vec![0x15])));
            writes.extend(
                text.trim_end()
                    .chars()
                    .map(|c| (BETWEEN_KEYS, Written::Keys(c.to_string().into_bytes()))),
            );
            writes.push((BETWEEN_KEYS, Written::Keys(b"\r".to_vec())));
        } else {
            let (wait, message) = as_pasted(&text, &attached, &mut writes);
            if !message.is_empty() {
                self.snapshot_before(pane, &agent, &message, cx);
                writes.push((wait, Written::Paste(message)));
            }
            writes.push((AFTER_PASTE, Written::Keys(b"\r".to_vec())));
        }
        if let Some(composer) = self.composer_mut() {
            composer.attached.clear();
            composer.offered.clear();
            composer.drill = None;
            composer.dismissed = None;
            composer.reply = None;
            composer.not_sent = None;
            let input = composer.input.clone();
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let kept = Kept::Message {
            text: typed,
            attached,
        };
        self.write_to(pane, &agent, writes, kept, cx);
        // Who sends is brought to the end, where it shows.
        if self.prefs.chat.scroll_to_latest_on_send {
            self.follow_chat();
        }
        // What the command shows is in the terminal.
        if shows_terminal {
            self.leave_chat(window, cx);
        }
        cx.notify();
    }

    /// The names that are offered, the chosen one marked.
    fn offered_view(
        composer: &Composer,
        bots: &[orcxide_core::Bot],
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let (header, why) = Self::mention_chats_lines(composer, bots, cx);
        let rows = composer.offered.iter().enumerate().map(|(at, offer)| {
            div()
                .id(("offer", at))
                .flex()
                .gap_3()
                .px_2()
                .py_0p5()
                .rounded_md()
                .cursor_pointer()
                .whitespace_nowrap()
                .overflow_hidden()
                .when(at == composer.selected, |row| row.bg(cx.theme().accent))
                .child(
                    offer
                        .label
                        .clone()
                        .unwrap_or_else(|| offer.insert.clone().into()),
                )
                .child(div().opacity(0.6).child(offer.about.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.accept_offer(Some(at), window, cx);
                }))
                .when(offer.bot.is_some(), |row| {
                    row.child(
                        div()
                            .id(("offer-chats", at))
                            .debug_selector(move || format!("offer-chats-{at}"))
                            .ml_auto()
                            .opacity(0.6)
                            .child(tr("Chats ›"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_mention_chats(Some(at), cx);
                            })),
                    )
                })
                .into_any_element()
        });
        header
            .map(IntoElement::into_any_element)
            .into_iter()
            .chain(rows)
            .chain(why.map(IntoElement::into_any_element))
            .collect()
    }

    /// The files to be sent with the message, each of which can be taken away.
    fn attached_view(composer: &Composer, cx: &Context<Self>) -> Vec<Div> {
        composer
            .attached
            .iter()
            .enumerate()
            .map(|(at, path)| {
                let name = path.file_name().unwrap_or(path.as_os_str());
                // A long paste is named by what it is, and is pressed to be read.
                let pasted = pasted_text::is_pasted_text(path).then(|| path.clone());
                // A picture shows itself, and is pressed to be seen large.
                let pictured = is_image(path);
                let thumbnail = pictured.then(|| {
                    let shown = path.clone();
                    div()
                        .id(("attached-picture", at))
                        .debug_selector(move || format!("attached-picture-{at}"))
                        .cursor_pointer()
                        .py_1()
                        .child(
                            img(shown.clone())
                                .size_10()
                                .rounded_sm()
                                .object_fit(ObjectFit::Cover),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.enlarge_alone(Ready::File(shown.clone()), window, cx);
                        }))
                });
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .children((!pictured).then(|| Icon::new(IconName::File).size_3()))
                    .children(thumbnail)
                    .map(|chip| match pasted {
                        Some(path) => chip.child(
                            div()
                                .id(("attached-text", at))
                                .debug_selector(move || format!("attached-text-{at}"))
                                .cursor_pointer()
                                .child(tr("Pasted text"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.preview_pasted(path.clone(), cx);
                                })),
                        ),
                        None => chip.child(name.to_string_lossy().into_owned()),
                    })
                    .child(
                        div()
                            .id(("detach", at))
                            .cursor_pointer()
                            .child(Icon::new(IconName::X).size_3())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(composer) = this.composer_mut() {
                                    composer.attached.remove(at);
                                    cx.notify();
                                }
                            })),
                    )
            })
            .collect()
    }

    fn escape_again_line(composer: &Composer, working: bool, cx: &Context<Self>) -> Option<Div> {
        (working && composer.escape_armed.is_some()).then(|| {
            div()
                .debug_selector(|| "escape-again".to_owned())
                .text_color(cx.theme().muted_foreground)
                .child(tr("Press Esc again to stop"))
        })
    }

    /// Escape in the message box of an agent that works: stop it at once, or on the second press, as set.
    fn escape_stop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let confirm = match self.prefs.chat.escape_to_stop {
            EscapeStop::Ignore => return false,
            EscapeStop::Confirm => true,
            EscapeStop::Stop => false,
        };
        let Some(chat) = self.chat.as_mut().filter(|chat| Self::works(chat)) else {
            return false;
        };
        if confirm && chat.composer.escape_armed.is_none() {
            let pane = chat.pane;
            chat.composer.escape_armed = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(ESCAPE_CONFIRM).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(chat) = this.chat.as_mut().filter(|chat| chat.pane == pane) {
                        chat.composer.escape_armed = None;
                        cx.notify();
                    }
                });
            }));
            cx.notify();
            return true;
        }
        chat.composer.escape_armed = None;
        self.stop_agent(window, cx)
    }

    /// Send, which says what it does with the turn that runs: as Orca's, whose words these are.
    fn send_button(
        composer: &Composer,
        working: bool,
        controls: Controls,
        cx: &Context<Self>,
    ) -> Div {
        let empty =
            composer.attached.is_empty() && composer.input.read(cx).value().trim().is_empty();
        let send = match controls.send_shortcut {
            SendShortcut::Enter => None,
            SendShortcut::ModEnter => Some("Ctrl+Enter"),
            SendShortcut::ShiftEnter => Some("Shift+Enter"),
        };
        let other = if controls.send_shortcut == SendShortcut::ModEnter {
            "Ctrl+Alt+Enter"
        } else {
            "Ctrl+Enter"
        };
        // The other way of sending steers where follow-ups wait, and waits where they steer.
        let ways = if controls.queues {
            ("{} to steer", "Steer")
        } else {
            ("{} to queue", "Queue")
        };
        let reversed = working.then_some(ways);
        let mut hints: Vec<String> = send
            .map(|keys| trf("{} to send", &[keys]))
            .into_iter()
            .collect();
        hints.extend(reversed.map(|(hint, _)| trf(hint, &[other])));
        let hint = if hints.is_empty() {
            tr("Send").to_owned()
        } else {
            hints.join(" · ")
        };
        let previewed = reversed.filter(|_| composer.control_held && !empty);
        div().debug_selector(|| "send-message".to_owned()).child(
            Button::new("send-message")
                .primary()
                .small()
                .icon(IconName::ArrowUp)
                .when_some(previewed, |button, (_, label)| button.label(tr(label)))
                .disabled(empty)
                .tooltip(hint)
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    if event.modifiers().control {
                        this.send_the_other_way(window, cx);
                    } else {
                        this.say(false, window, cx);
                    }
                })),
        )
    }

    /// The microphone: a press toggles dictation, or records while it is held where that is chosen.
    fn dictation_button(listening: bool, holds: bool, cx: &Context<Self>) -> Div {
        let label = if listening {
            "Stop dictation"
        } else {
            "Start voice input"
        };
        div()
            .debug_selector(|| "dictate".to_owned())
            .when(holds, |mic| {
                mic.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.toggle_dictation(window, cx)),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.release_dictation(window, cx)),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.release_dictation(window, cx)),
                )
            })
            .child(
                Button::new("dictate")
                    .ghost()
                    .small()
                    .icon(IconName::Mic)
                    .selected(listening)
                    .tooltip(tr(label))
                    .when(!holds, |button| {
                        button.on_click(cx.listener(|this, _, window, cx| {
                            this.click_dictation(window, cx);
                        }))
                    }),
            )
    }

    fn stop_button(stopping: bool, cx: &Context<Self>) -> Button {
        Button::new("stop-agent")
            .debug_selector(|| "stop-agent".to_owned())
            .outline()
            .small()
            .icon(IconName::Square)
            .disabled(stopping)
            .tooltip(tr("Stop the agent"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.stop_agent(window, cx);
            }))
    }

    /// Do what the Enter that was pressed means with the send key that is chosen; false when the field does it.
    fn enter_in_composer(
        &mut self,
        action: &Enter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match enter_means(
            self.prefs.chat.send_shortcut,
            action.secondary,
            action.shift,
        ) {
            None => return false,
            Some(Entered::Send) => self.say(false, window, cx),
            Some(Entered::Other) => self.send_the_other_way(window, cx),
            Some(Entered::Line) => {
                if let Some(input) = self.composer_mut().map(|c| c.input.clone()) {
                    input.update(cx, |input, cx| input.insert("\n", window, cx));
                }
            }
        }
        true
    }

    fn chats_offer_nothing(&self) -> bool {
        self.chat.as_ref().is_some_and(|chat| {
            let open = chat.composer.drill.as_ref().is_some_and(Drill::open);
            open && chat.composer.offered.is_empty()
        })
    }

    fn at_end_of_word(&self, cx: &Context<Self>) -> bool {
        self.chat.as_ref().is_some_and(|chat| {
            let input = chat.composer.input.read(cx);
            let after = input
                .value()
                .get(input.cursor()..)
                .and_then(|rest| rest.chars().next());
            after.is_none_or(char::is_whitespace)
        })
    }

    /// Queue what is written where it would be sent, or send it where it would be queued. With nothing written, send
    /// the first message that waits.
    fn send_the_other_way(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composer) = self.composer_mut() else {
            return;
        };
        let empty =
            composer.attached.is_empty() && composer.input.read(cx).value().trim().is_empty();
        if empty {
            self.steer_queued(window, cx);
        } else {
            self.say(true, window, cx);
        }
    }

    /// Why what was written last was not sent.
    fn not_sent_line(composer: &Composer, cx: &Context<Self>) -> Option<Div> {
        composer.not_sent.as_ref().map(|&(said, _)| {
            div()
                .debug_selector(|| "not-sent".to_owned())
                .text_color(cx.theme().danger)
                .child(tr(said))
        })
    }

    /// What says that hidden characters were taken out, until it is dismissed.
    fn hidden_line(composer: &Composer, cx: &Context<Self>) -> Option<Div> {
        let said = composer.hidden.as_ref()?.notice();
        Some(
            div()
                .debug_selector(|| "hidden-characters".to_owned())
                .flex()
                .items_center()
                .gap_1()
                .text_color(cx.theme().warning)
                .child(div().flex_1().min_w_0().child(said))
                .child(
                    Button::new("dismiss-hidden-characters")
                        .debug_selector(|| "dismiss-hidden-characters".to_owned())
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .tooltip(tr("Dismiss"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(composer) = this.composer_mut() {
                                composer.hidden = None;
                                cx.notify();
                            }
                        })),
                ),
        )
    }

    /// The key that takes the suggestion, while one stands in the empty field.
    fn suggestion_key(composer: &Composer, cx: &Context<Self>) -> Option<Button> {
        let shown = composer.suggestion.is_some() && composer.input.read(cx).value().is_empty();
        shown.then(|| {
            Button::new("accept-suggestion")
                .debug_selector(|| "accept-suggestion".to_owned())
                .ghost()
                .small()
                .label("Tab")
                .tooltip(tr("Accept suggestion"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.accept_suggestion(window, cx);
                }))
        })
    }

    /// What is done with the files before they can be sent.
    fn at_work(composer: &Composer, cx: &Context<Self>) -> Vec<Div> {
        let color = cx.theme().muted_foreground;
        let said = |words| div().text_color(color).child(tr(words));
        let converting = (composer.converting > 0)
            .then(|| said("Converting to JPEG…").debug_selector(|| "converting".to_owned()));
        let copying = (composer.copying > 0).then(|| said("Copying to the host…"));
        converting.into_iter().chain(copying).collect()
    }

    /// The field, with its buttons at its right.
    fn field_row(
        composer: &Composer,
        working: bool,
        stopping: bool,
        controls: Controls,
        cx: &Context<Self>,
    ) -> Div {
        // What is written is sent with Return while the agent works; Stop stands there only while nothing is.
        let stops = working
            && composer.attached.is_empty()
            && composer.input.read(cx).value().trim().is_empty();
        let pasted = cx.weak_entity();

        div()
            .flex()
            .items_end()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Textarea::new(&composer.input).on_paste(move |item, _, cx| {
                        pasted
                            .update(cx, |this, cx| this.paste_attachments(item, cx))
                            .unwrap_or(false)
                    })),
            )
            .children(Self::suggestion_key(composer, cx))
            .child(
                Button::new("attach")
                    .debug_selector(|| "attach".to_owned())
                    .ghost()
                    .small()
                    .icon(IconName::Paperclip)
                    .tooltip(tr("Attach files"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browse_attachments(window, cx);
                    })),
            )
            .children(
                controls
                    .dictation
                    .map(|listening| Self::dictation_button(listening, controls.holds, cx)),
            )
            .child(if stops {
                Self::stop_button(stopping, cx).into_any_element()
            } else {
                Self::send_button(composer, working, controls, cx).into_any_element()
            })
    }

    /// The list of names, the attached files and the field with its buttons.
    pub(super) fn composer_view(
        composer: &Composer,
        working: bool,
        stopping: bool,
        bots: &[orcxide_core::Bot],
        controls: Controls,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .on_modifiers_changed(cx.listener(|this, held: &ModifiersChangedEvent, _, cx| {
                if let Some(composer) = this.composer_mut() {
                    composer.control_held = held.modifiers.control;
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.step_offer(-1, cx) || this.recall(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.step_offer(1, cx) || this.recall(false, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .map(|composer| Self::on_effort_keys(composer, cx))
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                // With the chats open and none to pick, Enter is no send either.
                let nothing = !action.shift
                    && this.prefs.chat.send_shortcut == SendShortcut::Enter
                    && this.chats_offer_nothing();
                if nothing
                    || (!action.shift && this.accept_offer(None, window, cx))
                    || this.enter_in_composer(action, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            // Where Ctrl+Enter sends, Ctrl+Alt+Enter is the other way of sending; the field has no action for it.
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let held = event.keystroke.modifiers;
                if event.keystroke.key == "enter"
                    && held.control
                    && held.alt
                    && this.prefs.chat.send_shortcut == SendShortcut::ModEnter
                {
                    this.send_the_other_way(window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if this.chats_offer_nothing()
                    || this.accept_offer(None, window, cx)
                    || this.accept_suggestion(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveRight, window, cx| {
                // → opens a bot's chats only with the cursor at the end of the `@` text; else it moves.
                if (this.at_end_of_word(cx) && this.open_mention_chats(None, cx))
                    || this.accept_suggestion(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveLeft, window, cx| {
                if this.mention_chats_unfiltered(cx) && this.close_mention_chats(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| {
                if this.mention_chats_unfiltered(cx) && this.close_mention_chats(window, cx) {
                    cx.stop_propagation();
                }
            }))
            // As in Orca, Escape closes the list of names, and else stops an agent that works.
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.close_mention_chats(window, cx)
                    || this.dismiss_offers(cx)
                    || this.cancel_reply(cx)
                    || this.escape_stop(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .children(Self::offered_view(composer, bots, cx))
            .children(Self::reply_strip(composer, cx))
            .children(Self::not_sent_line(composer, cx))
            .children(Self::hidden_line(composer, cx))
            .children(Self::escape_again_line(composer, working, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(Self::attached_view(composer, cx))
                    .children(Self::at_work(composer, cx)),
            )
            .child(Self::field_row(composer, working, stopping, controls, cx))
    }
}
