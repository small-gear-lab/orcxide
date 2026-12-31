// The group chats of the window follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/BotGroupRow.tsx
//   src/renderer/src/components/bots/BotGroupChat.tsx
//   src/renderer/src/components/bots/BotGroupChatStart.tsx
//   src/renderer/src/components/bots/BotGroupMembersDialog.tsx
//   src/renderer/src/components/bots/use-bot-group-delete.ts
// Threads follow commit 9e2ada721: src/renderer/src/components/bots/groups/BotGroupNewThreadMenuItems.tsx.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A room of several bots: its row beside them, what is said in it, and giving each member its turn in a chat of
//! its own, in its home. Files and pictures can be posted with what is said.

use crate::workbench::agent_input::MESSAGE_NOT_SENT;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, Textarea, TextareaState,
};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    Bot, Group, GroupError, GroupTurn, Message, ReplyMode, chat_window, session_file_of,
};

use super::bot_field;
use super::chat::approval;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::sidebar::Question;
use super::{Overlay, Workbench};
use crate::i18n::{tr, trf};
use crate::status::Status;

/// Where the turns of a member are written, in its home.
const TURNS: &str = ".groups";

/// How many of the last messages of a conversation a turn is looked for in.
const TURN_MESSAGES: usize = 1000;

/// The group chat that is shown, and what is typed to it.
#[derive(Default)]
pub(super) struct Room {
    pub(super) id: u64,
    /// The thread of the group that is shown; none for its first room.
    pub(super) thread: Option<u64>,
    pub(super) input: Option<Entity<TextareaState>>,
    /// The name that is marked among those offered at an "@", and where the list was put away.
    marked: usize,
    put_away: Option<usize>,
    /// Why the last post was not sent, or that no bot was asked.
    said: Option<SharedString>,
    scroll: ScrollHandle,
    /// The window of its own that the room is in.
    window: Option<AnyWindowHandle>,
    /// The files and pictures to post with what is typed.
    attached: Vec<PathBuf>,
    /// The permission requests that were answered here, so that no key is sent twice.
    answered: Vec<(PathBuf, String)>,
    /// The turn whose work is shown, under the message or the member it is of.
    work: Option<Work>,
    /// The panel of the items, when it is open, and what it lists.
    items: bool,
    pub(super) listed: super::bot_group_items::Listed,
}

/// What a member did in a turn, as its conversation has it.
struct Work {
    /// The id of the message, or the folder of a member that has not replied.
    of: String,
    lines: Vec<String>,
}

/// What an agent said and called in the turn that was given with one of `told`: the file that a terminal chat was
/// pointed at, or the post that the turn of a structured chat names.
fn turn_lines(messages: &[Message], told: &[String]) -> Vec<String> {
    let Some(start) = messages
        .iter()
        .rposition(|m| m.from_user && told.iter().any(|told| m.text.contains(told)))
    else {
        return Vec::new();
    };
    let turn = messages[start + 1..].iter();
    turn.take_while(|m| !(m.from_user && m.said()))
        .filter(|m| m.aside.is_none())
        .map(|m| {
            m.call.as_ref().map_or_else(
                || m.text.clone(),
                |call| {
                    let paths: Vec<&str> = call.files.iter().map(|f| f.path.as_str()).collect();
                    let what = call.command.clone().unwrap_or_else(|| paths.join(", "));
                    let failed = if call.failed { " ✗" } else { "" };
                    format!("{} {what}{failed}", call.name)
                },
            )
        })
        .filter(|line| !line.trim().is_empty())
        .collect()
}

/// What a member's chat is told to do: the turn itself is in the file, as others' words are no command.
fn pointer(file: &Path, group: &str) -> String {
    format!(
        "Read {} and answer in the group chat \"{group}\" as it says.",
        file.display()
    )
}

/// Write a turn where only the owner can read it.
fn write_turn(home: &Path, group: u64, post: u64, text: &str) -> std::io::Result<PathBuf> {
    let directory = home.join(TURNS);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)?;
    let file = directory.join(format!("{group}-{post}.md"));
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&file)?
        .write_all(text.as_bytes())?;
    Ok(file)
}

/// Remove the turns that a member was given in a group that is gone.
fn forget_turns(home: &Path, group: u64) {
    let prefix = format!("{group}-");
    let files = fs::read_dir(home.join(TURNS))
        .into_iter()
        .flatten()
        .flatten();
    for file in files {
        if file.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// Who handed `message` to its writer: the other bot whose words its turn answers.
// As `bot-group-peer-line.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c) 2026
// Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
fn asked_line(
    said: &[&orcxide_core::GroupMessage],
    message: &orcxide_core::GroupMessage,
) -> Option<(String, String)> {
    let writer = message.from.as_ref()?;
    let post = message.turn.as_ref()?.post;
    let asker = said.iter().find(|one| one.id == post)?;
    asker.from.as_ref().filter(|from| *from != writer)?;
    Some((asker.name.clone(), message.name.clone()))
}

fn group_said(error: &GroupError) -> String {
    match error {
        GroupError::Ambiguous => tr("Correct the ambiguous bot mention before sending.").to_owned(),
        GroupError::Unavailable => {
            tr("Correct the unavailable or ambiguous bot mention before sending.").to_owned()
        }
        GroupError::NoReplier => tr("Choose a room member under Replies: first.").to_owned(),
        GroupError::Other(said) => said.clone(),
    }
}

/// The key under which the draft of a room is kept.
fn room_draft(group: u64, thread: Option<u64>) -> String {
    format!("group:{group}:{}", thread.unwrap_or_default())
}

impl Room {
    /// The window of its own that shows it.
    pub(super) const fn window(&self) -> Option<AnyWindowHandle> {
        self.window
    }
}

impl Workbench {
    pub(super) fn group_of_key(&self, key: &str) -> Option<&Group> {
        let id: u64 = key.strip_prefix("group:")?.parse().ok()?;
        self.group(id)
    }

    pub(super) fn group(&self, id: u64) -> Option<&Group> {
        self.bots.groups.iter().find(|group| group.id == id)
    }

    pub(super) fn bot_in(&self, folder: &str) -> Option<&Bot> {
        self.bots.list.iter().find(|bot| bot.folder == folder)
    }

    /// Read the group chats again; whether they changed.
    pub(super) fn read_groups(&mut self) -> bool {
        let Some(store) = self.bots.shown() else {
            return false;
        };
        let groups = match store.groups().list() {
            Ok(groups) => groups,
            Err(error) => {
                eprintln!("orcxide: the group chats of the bots: {error}");
                return false;
            }
        };
        let changed = groups != self.bots.groups;
        self.bots.groups = groups;
        changed
    }

    /// Read the group chats, and give the members the turns they are owed.
    pub(super) fn follow_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_groups() {
            self.bots.room.scroll.scroll_to_bottom();
            for room in self.bots.popped.values() {
                room.scroll.scroll_to_bottom();
            }
            cx.notify();
        }
        let owed: Vec<(u64, Option<u64>, String)> = self
            .bots
            .groups
            .iter()
            .flat_map(|g| {
                g.rooms().flat_map(move |thread| {
                    let owed = g.members_in(thread).iter();
                    let owed = owed.filter(|m| !m.owed.is_empty());
                    owed.map(move |m| (g.id, thread, m.bot.clone()))
                })
            })
            .collect();
        for (group, thread, bot) in owed {
            self.give_turn(group, thread, &bot, window, cx);
        }
        self.see_rooms(window, cx);
    }

    /// What is looked at is seen: the room of this window, and those of windows of their own that are in front.
    fn see_rooms(&mut self, window: &Window, cx: &mut Context<Self>) {
        let main = (self.overlay == Some(Overlay::Group) && window.is_window_active())
            .then_some(&self.bots.room);
        let popped: Vec<(u64, Option<u64>)> = self
            .bots
            .popped
            .values()
            .filter(|room| {
                room.window.is_some_and(|handle| {
                    handle
                        .update(cx, |_, window, _| window.is_window_active())
                        .unwrap_or(false)
                })
            })
            .chain(main)
            .map(|room| (room.id, room.thread))
            .collect();
        for (id, thread) in popped {
            if self.group(id).is_some_and(|g| g.unread_in(thread))
                && let Some(store) = self.bots.shown()
                && store.groups().see(id, thread).is_ok()
            {
                self.read_groups();
                cx.notify();
            }
        }
    }

    /// The room of a group, in this window or in one of its own.
    pub(super) fn room(&self, id: u64) -> &Room {
        self.bots.popped.get(&id).unwrap_or(&self.bots.room)
    }

    pub(super) fn room_mut(&mut self, id: u64) -> &mut Room {
        self.bots.popped.get_mut(&id).unwrap_or(&mut self.bots.room)
    }

    /// Give a member its turn: typed into its chat of the group, or into a new one in its home.
    fn give_turn(
        &mut self,
        id: u64,
        thread: Option<u64>,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self.group(id) else {
            return;
        };
        let name = group.name.clone();
        let Some(member) = group.members_in(thread).iter().find(|m| m.bot == folder) else {
            return;
        };
        let post = member.owed.iter().copied().max().unwrap_or_default();
        let chat = member.chat.clone();
        let Some(bot) = self.bot_in(folder).cloned() else {
            return;
        };
        let view = match self.chat_of(chat.as_ref(), cx) {
            super::bot_items::To::Later => return,
            super::bot_items::To::Pane(view) => Some(view),
            super::bot_items::To::Gone => None,
        };
        // Where the chat is driven over the protocol, the turn is given through it.
        let structured = if view.is_some() {
            chat.as_deref()
                .is_some_and(|chat| crate::structured::marker(chat).exists())
        } else {
            self.bot_launch(&bot)
                .is_some_and(|launch| crate::structured::drives(&launch))
        };
        // A turn that cannot be taken up stays owed.
        if view.is_none() && !self.can_start(&bot) {
            self.room_mut(id).said =
                Some(trf("{} is not installed", &[&bot.settings.agent]).into());
            return;
        }
        let Some(store) = self.bots.shown() else {
            return;
        };
        let groups = store.groups();
        let file = match groups.take_turn(id, thread, &bot, structured) {
            Ok(Some(turn)) => write_turn(&bot.home, id, post, &turn),
            Ok(None) => return,
            Err(error) => {
                self.sidebar.report(error);
                return;
            }
        };
        let file = match file {
            Ok(file) => file,
            Err(error) => {
                self.sidebar
                    .report(format!("{}: {error}", bot.home.display()));
                return;
            }
        };
        let turn = structured.then(|| crate::structured::Turn {
            room: crate::structured::Room { group: id, thread },
            file: file.clone(),
        });
        if let Some(view) = view {
            let reader = self.reader(None);
            let said = turn.map_or_else(
                || view.read(cx).say(&reader, &pointer(&file, &name)),
                |turn| {
                    let order = crate::structured::Order::Turn(turn);
                    let order = serde_json::to_string(&order).unwrap_or_default();
                    view.read(cx)
                        .type_to(&reader, crate::acp::input::told(&order))
                },
            );
            if !said {
                self.room_mut(id).said = Some(tr(MESSAGE_NOT_SENT).into());
            }
        } else {
            let said = turn.is_none().then(|| pointer(&file, &name));
            let chat = self.start_behind(&bot, said.as_deref(), turn, window, cx);
            if let Some(store) = self.bots.shown()
                && let Err(error) = store.groups().set_chat(id, thread, &bot.folder, chat)
            {
                self.sidebar.report(error);
            }
        }
        self.read_groups();
        cx.notify();
    }

    fn can_start(&self, bot: &Bot) -> bool {
        let agent = &bot.settings.agent;
        self.bot_launches()
            .iter()
            .any(|l| l.key.as_deref() == Some(agent.as_str()) || &l.name == agent)
    }

    /// Start a chat of a bot in its home without leaving what is shown; the status file of the chat.
    fn start_behind(
        &mut self,
        bot: &Bot,
        first: Option<&str>,
        turn: Option<crate::structured::Turn>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        self.in_home(&bot.home, window, cx, |this, window, cx| {
            this.start_bot_chat_with(bot, first, turn, window, cx);
            this.tab().and_then(|tab| tab.status_file.clone())
        })
    }

    /// Do `act` in the workspace of the home of a bot, and come back to what is shown.
    pub(super) fn in_home<T>(
        &mut self,
        home: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) -> T,
    ) -> T {
        let (back, overlay) = (self.active, self.overlay);
        // A chat that opens with the new agent does not take the place of the shown one.
        let chat = self.chat.take();
        self.active = self.workspace_of(Some(home.to_owned()));
        let shown = self.workspace().current;
        let before = self.workspace().tabs.len();
        let done = act(self, window, cx);
        // The tab that was shown in that home stays the shown one.
        if before > 0 {
            self.workspace_mut().current = shown;
        }
        self.active = back;
        self.overlay = overlay;
        self.park_chat();
        self.chat = chat;
        match (overlay, &self.bots.room.input) {
            (Some(Overlay::Group), Some(input)) => {
                input
                    .clone()
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            _ => self.focus_active(window, cx),
        }
        done
    }

    /// Show the room of a group.
    pub(super) fn open_group(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.group(id).is_none() {
            return;
        }
        // One that has a window of its own is shown there.
        if let Some(handle) = self.bots.popped.get(&id).and_then(|room| room.window) {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            });
            return;
        }
        if self.bots.room.id != id || self.bots.room.input.is_none() {
            self.bots.room = Self::new_room(id, window, cx);
            self.restore_room_draft(id, window, cx);
        }
        self.overlay = Some(Overlay::Group);
        self.cleanup = None;
        let key = format!("group:{id}");
        if self.bots.layout.unread.contains(&key) {
            self.change_folders(
                move |layout| {
                    layout.unread.remove(&key);
                },
                cx,
            );
        }
        self.bots.room.scroll.scroll_to_bottom();
        if let Some(input) = self.bots.room.input.clone() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.follow_groups(window, cx);
        cx.notify();
    }

    /// Put in the field of a room what was written to it and not sent.
    fn restore_room_draft(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.read_drafts();
        let room = self.room(id);
        let draft = self
            .bots
            .drafts
            .get(&room_draft(id, room.thread))
            .to_owned();
        if let Some(input) = room.input.clone() {
            input.update(cx, |input, cx| input.set_value(draft, window, cx));
        }
    }

    /// Give the room of a window of its own a field in that window.
    pub(super) fn move_field(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.room(id).input.as_ref().map(|i| i.read(cx).value());
        let field = Self::new_room(id, window, cx).input;
        if let (Some(typed), Some(input)) = (typed, &field) {
            input.update(cx, |input, cx| input.set_value(typed, window, cx));
        }
        let room = self.room_mut(id);
        room.input = field;
        room.scroll = ScrollHandle::new();
        room.scroll.scroll_to_bottom();
        if let Some(input) = room.input.clone() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    pub(super) fn set_room_window(&mut self, id: u64, handle: AnyWindowHandle) {
        if let Some(room) = self.bots.popped.get_mut(&id) {
            room.window = Some(handle);
        }
    }

    /// The room of a group with a field of its own in `window`.
    fn new_room(id: u64, window: &mut Window, cx: &mut Context<Self>) -> Room {
        let placeholder = tr("Message the group, @ to mention a bot");
        let input = bot_field::bot_field(placeholder, window, cx);
        cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
            if bot_field::sends(event) {
                this.post_to_group(id, window, cx);
            } else if matches!(event, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                let room = this.room_mut(id);
                room.said = None;
                room.marked = 0;
                let key = room_draft(room.id, room.thread);
                this.read_drafts();
                this.bots.drafts.keep(&key, &text);
                cx.notify();
            }
        })
        .detach();
        let room = Room {
            id,
            input: Some(input),
            ..Room::default()
        };
        room.scroll.scroll_to_bottom();
        room
    }

    /// Send what is typed to the group.
    pub(super) fn post_to_group(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.room(id).input.clone() else {
            return;
        };
        let text = input.read(cx).value().trim().to_owned();
        let files = self.room(id).attached.clone();
        if text.is_empty() && files.is_empty() {
            return;
        }
        let Some(store) = self.bots.shown() else {
            return;
        };
        let now = jiff::Timestamp::now().as_second();
        let room = self.room(id);
        match store
            .groups()
            .post(room.id, room.thread, &text, &files, &self.bots.list, now)
        {
            Ok(reached) => {
                input.update(cx, |input, cx| input.set_value("", window, cx));
                let key = room_draft(self.room(id).id, self.room(id).thread);
                self.bots.drafts.keep(&key, "");
                self.room_mut(id).attached.clear();
                self.room_mut(id).said = reached.is_empty().then(|| {
                    tr("No bot was asked. Mention one with @Name or change Replies.").into()
                });
                self.follow_room(id, window, cx);
            }
            Err(error) => self.room_mut(id).said = Some(group_said(&error).into()),
        }
        cx.notify();
    }

    /// Turns are given by the main window, in which the chats are: a room in a window of its own leaves them to it.
    fn follow_room(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.bots.popped.contains_key(&id) {
            self.read_groups();
            self.room(id).scroll.scroll_to_bottom();
            self.with_main_window(window, cx, Self::follow_groups);
            cx.notify();
        } else {
            self.follow_groups(window, cx);
        }
    }

    /// Keep these to be posted with the next message of the group.
    pub(super) fn attach_to_group(&mut self, id: u64, files: &[PathBuf], cx: &mut Context<Self>) {
        for file in files {
            if file.is_file() && !self.room_mut(id).attached.contains(file) {
                self.room_mut(id).attached.push(file.clone());
            }
        }
        cx.notify();
    }

    fn pick_group_files(id: u64, window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("Attach").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(files))) = picked.await {
                let _ = this.update(cx, |this, cx| this.attach_to_group(id, &files, cx));
            }
        })
        .detach();
    }

    /// Attach the pictures and files of the clipboard to the message of the group; false when it holds none, so
    /// that its text is pasted.
    pub(super) fn paste_into_group(
        &mut self,
        id: u64,
        item: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> bool {
        let files = self.clipboard_files(item, cx);
        if files.is_empty() {
            return false;
        }
        self.attach_to_group(id, &files, cx);
        true
    }

    /// What was posted with a message: a picture as a picture, a file by its name.
    fn posted_files(message: &orcxide_core::GroupMessage, cx: &Context<Self>) -> Vec<AnyElement> {
        let one = |(index, file): (usize, &PathBuf)| {
            let selector = format!("posted-{}-{index}", message.id);
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            if orcxide_core::is_image(file) {
                div()
                    .debug_selector(move || selector)
                    .child(img(file.clone()).max_w(px(256.)).max_h(px(192.)))
                    .into_any_element()
            } else {
                div()
                    .debug_selector(move || selector)
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(Icon::new(IconName::File).size_3())
                    .child(name.into_owned())
                    .into_any_element()
            }
        };
        message.files.iter().enumerate().map(one).collect()
    }

    /// The field of the group, with what is attached and why the last post was not sent.
    fn group_composer(&self, id: u64, cx: &Context<Self>) -> Div {
        let room = self.room(id);
        let attached = room.attached.iter().enumerate().map(|(at, file)| {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            div()
                .debug_selector(move || format!("group-attached-{at}"))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .rounded_md()
                .bg(cx.theme().muted)
                .child(name.into_owned())
                .child(
                    div()
                        .id(("group-detach", at))
                        .debug_selector(move || format!("group-detach-{at}"))
                        .cursor_pointer()
                        .child(Icon::new(IconName::X).size_3())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.room_mut(id).attached.remove(at);
                            cx.notify();
                        })),
                )
        });
        let pasted = cx.weak_entity();
        let offered = self.mentions_view(id, cx);
        let input = room.input.as_ref().map(|input| {
            Textarea::new(input).on_paste(move |item, _, cx| {
                pasted
                    .update(cx, |this, cx| this.paste_into_group(id, item, cx))
                    .unwrap_or(false)
            })
        });
        let attach = Button::new("group-attach")
            .debug_selector(|| "group-attach".to_owned())
            .icon(IconName::Plus)
            .ghost()
            .small()
            .tooltip(tr("Attach"))
            .on_click(cx.listener(move |_, _, window, cx| {
                Self::pick_group_files(id, window, cx);
            }));
        let said = room.said.clone();
        let listening = self.composer_controls().dictation;
        let mic = room
            .input
            .as_ref()
            .and_then(|input| bot_field::mic_button("group-dictate", input, listening, cx));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_3()
            .map(|composer| Self::mention_keys(composer, id, cx))
            .children(said.map(|said| div().text_xs().text_color(cx.theme().warning).child(said)))
            .children(offered)
            .child(div().flex().flex_wrap().gap_1().children(attached))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(attach)
                    .child(div().flex_1().min_w_0().children(input))
                    .children(mic),
            )
    }

    /// The bots of the group that the "@" being written may name, with where it begins.
    fn mentions_offered(&self, id: u64, cx: &App) -> Option<(usize, Vec<String>)> {
        let room = self.room(id);
        let input = room.input.as_ref()?.read(cx);
        let value = input.value();
        let (start, query) = bot_field::mention_at(&value, input.cursor())?;
        if room.put_away == Some(start) {
            return None;
        }
        let group = self.group(room.id)?;
        let names: Vec<&str> = group
            .members
            .iter()
            .filter_map(|member| self.bot_in(&member.bot))
            .map(|bot| bot.name.as_str())
            .collect();
        let names = bot_field::offered(&names, query);
        let names: Vec<String> = names.into_iter().map(str::to_owned).collect();
        (!names.is_empty()).then_some((start, names))
    }

    /// Put the name at `at` of those offered in the place of the "@" that is being written.
    fn take_mention(
        &self,
        id: u64,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((start, names)) = self.mentions_offered(id, cx) else {
            return false;
        };
        let (Some(name), Some(input)) = (names.get(at % names.len()), self.room(id).input.clone())
        else {
            return false;
        };
        input.update(cx, |input, cx| {
            let cursor = input.cursor();
            input.set_selected_range(start..cursor, cx);
            input.replace(format!("@{name} "), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
        true
    }

    /// Move the mark through the names; false when none are offered.
    fn step_mention(&mut self, id: u64, step: isize, cx: &mut Context<Self>) -> bool {
        let Some((_, names)) = self.mentions_offered(id, cx) else {
            return false;
        };
        let room = self.room_mut(id);
        let count = names.len().cast_signed();
        room.marked = (room.marked.cast_signed() + step)
            .rem_euclid(count)
            .cast_unsigned();
        cx.notify();
        true
    }

    /// The keys of the list of names, which the field has no use of while it is shown.
    fn mention_keys(composer: Div, id: u64, cx: &Context<Self>) -> Div {
        composer
            .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                if this.step_mention(id, -1, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                if this.step_mention(id, 1, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, action: &Enter, window, cx| {
                let marked = this.room(id).marked;
                if !action.shift && this.take_mention(id, marked, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &IndentInline, window, cx| {
                let marked = this.room(id).marked;
                if this.take_mention(id, marked, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &Escape, _, cx| {
                if let Some((start, _)) = this.mentions_offered(id, cx) {
                    this.room_mut(id).put_away = Some(start);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
    }

    fn mentions_view(&self, id: u64, cx: &Context<Self>) -> Option<Div> {
        let (_, names) = self.mentions_offered(id, cx)?;
        let marked = self.room(id).marked % names.len();
        let rows = names.into_iter().enumerate().map(|(at, name)| {
            div()
                .id(("group-mention", at))
                .debug_selector(move || format!("group-mention-{at}"))
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .when(at == marked, |row| row.bg(cx.theme().accent))
                .child(format!("@{name}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.take_mention(id, at, window, cx);
                }))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .border_1()
                .rounded_md()
                .border_color(cx.theme().border)
                .children(rows),
        )
    }

    fn reply_words(&self, reply: &ReplyMode) -> String {
        match reply {
            ReplyMode::All => tr("All bots").to_owned(),
            ReplyMode::Mentions => tr("Only when mentioned").to_owned(),
            ReplyMode::Bot(folder) => self
                .bot_in(folder)
                .map_or_else(|| tr("Unavailable bot").to_owned(), |bot| bot.name.clone()),
        }
    }

    /// Ask for the name, the members and who replies, of a new group or of the group `id`.
    pub(super) fn ask_group(
        &mut self,
        id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let group = id.and_then(|id| self.group(id)).cloned();
        self.bots.picked = group
            .as_ref()
            .map_or_default(|g| g.members.iter().map(|m| m.bot.clone()).collect());
        self.bots.reply = group.as_ref().map_or_default(|g| g.reply.clone());
        self.ask(Question::Group(id), tr("Name your group"), window, cx);
        if let (Some(group), Some(field)) = (group, &self.sidebar.field) {
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value(group.name, window, cx));
        }
    }

    /// The name a group gets when none is typed: its members.
    fn suggested_name(&self) -> String {
        let names: Vec<&str> = self
            .bots
            .picked
            .iter()
            .filter_map(|folder| self.bot_in(folder))
            .map(|bot| bot.name.as_str())
            .collect();
        let name = match names[..] {
            [] | [_] => String::new(),
            [a, b] => trf("{} & {}", &[a, b]),
            [a, b, c] => trf("{}, {} & {}", &[a, b, c]),
            [a, b, ref rest @ ..] => trf("{}, {} & {} more", &[a, b, &rest.len().to_string()]),
        };
        name.chars().take(64).collect()
    }

    /// The members and who replies, under the name in the dialog of a group.
    pub(super) fn group_choice(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let titled = |title: &'static str| div().text_xs().text_color(muted).child(title);
        let rows = self
            .bots
            .list
            .iter()
            .map(|bot| self.check_row(&bot.folder, bot.name.clone(), cx));
        let modes = [ReplyMode::All, ReplyMode::Mentions]
            .into_iter()
            .chain(self.bots.picked.iter().cloned().map(ReplyMode::Bot));
        let modes = modes.enumerate().map(|(index, mode)| {
            let chosen = self.bots.reply == mode;
            button(("reply-mode", index), self.reply_words(&mode), chosen, cx)
                .debug_selector(move || format!("reply-mode-{index}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bots.reply = mode.clone();
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_color(muted)
                    .child(tr("Bots in a group share one room.")),
            )
            .child(titled(tr("Members")))
            .child(
                div()
                    .id("group-members")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children((self.bots.picked.len() < 2).then(|| titled(tr("Pick 2 or more bots"))))
            .child(titled(tr("Who replies by default")))
            .child(div().flex().flex_wrap().gap_1().children(modes))
    }

    /// Make or change the group that the dialog asks for.
    pub(super) fn answer_group(
        &mut self,
        id: Option<u64>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = if name.is_empty() {
            self.suggested_name()
        } else {
            name.to_owned()
        };
        let members = self.bots.picked.clone();
        let mut reply = self.bots.reply.clone();
        if matches!(&reply, ReplyMode::Bot(bot) if !members.contains(bot)) {
            reply = ReplyMode::Mentions;
        }
        let Some(store) = self.bots.shown() else {
            return;
        };
        let groups = store.groups();
        let done = if members.len() < 2 {
            Err(tr("A group needs at least two bots.").to_owned())
        } else if let Some(id) = id {
            groups.update(id, &name, &members, reply).map(|()| id)
        } else {
            groups.create(&name, &members, reply)
        };
        match done {
            Ok(made) => {
                self.close_field(window, cx);
                self.read_groups();
                if id.is_none() {
                    self.open_group(made, window, cx);
                }
            }
            Err(error) => {
                if let Some(field) = &mut self.sidebar.field {
                    field.error = Some(error.into());
                }
            }
        }
        cx.notify();
    }

    /// Ask before a group is deleted: its messages go, its bots stay.
    pub(super) fn ask_group_deletion(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self.group(id) else {
            return;
        };
        let mut lines = vec![Line::Text(tr("Its bots are not deleted.").to_owned())];
        let files: usize = group.messages.iter().map(|m| m.files.len()).sum();
        if files > 0 {
            lines.push(Line::Warning(trf(
                "The copies of the files posted to it are deleted. Files: {}",
                &[&files.to_string()],
            )));
        }
        if !group.messages.is_empty() {
            let count = group.messages.len().to_string();
            lines.push(Line::Warning(trf(
                "What was said in it is deleted. Messages: {}",
                &[&count],
            )));
        }
        let title = trf("Delete {}?", &[&group.name]);
        let delete = Choice::new("delete-group", "Delete group", true, move |this, _, cx| {
            this.delete_group(id, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn delete_group(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let groups = store.groups();
        let members = self.group(id).map_or_default(|g| g.members.clone());
        if let Err(error) = groups.delete(id) {
            self.sidebar.report(error);
            cx.notify();
            return;
        }
        for member in members {
            if let Some(bot) = self.bot_in(&member.bot) {
                forget_turns(&bot.home, id);
            }
        }
        if let Some(handle) = self.bots.popped.remove(&id).and_then(|room| room.window) {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
        if self.overlay == Some(Overlay::Group) && self.bots.room.id == id {
            self.overlay = None;
        }
        self.read_groups();
        cx.notify();
    }

    /// Go to the chat of a member.
    fn open_member_chat(
        &mut self,
        id: u64,
        folder: &str,
        chat: Option<&PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bots.popped.contains_key(&id) {
            let (folder, chat) = (folder.to_owned(), chat.cloned());
            self.in_main_window(window, cx, move |this, window, cx| {
                this.open_member_chat(0, &folder, chat.as_ref(), window, cx);
            });
            return;
        }
        let Some(home) = self.bot_in(folder).map(|bot| bot.home.clone()) else {
            return;
        };
        self.enter_workspace(Some(home));
        let at = self
            .workspace()
            .tabs
            .iter()
            .position(|tab| chat.is_some() && tab.status_file.as_ref() == chat);
        if let Some(at) = at {
            self.show_tab(at, window, cx);
        }
        self.refresh_side(window, cx);
        cx.notify();
    }

    /// Show a thread of the shown group, or its first room.
    pub(super) fn open_thread(
        &mut self,
        id: u64,
        thread: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.room_mut(id).thread = thread;
        self.room_mut(id).said = None;
        self.restore_room_draft(id, window, cx);
        self.room(id).scroll.scroll_to_bottom();
        if let Some(input) = self.room(id).input.clone() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.follow_room(id, window, cx);
        cx.notify();
    }

    fn start_thread(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        match store.groups().new_thread(id) {
            Ok(thread) => {
                self.read_groups();
                self.open_thread(id, Some(thread), window, cx);
            }
            Err(error) => {
                self.room_mut(id).said = Some(error.into());
                cx.notify();
            }
        }
    }

    /// Ask for another name of a thread.
    fn ask_thread_name(
        &mut self,
        id: u64,
        thread: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self
            .group(id)
            .and_then(|g| g.thread(thread))
            .map_or_default(|t| t.title.clone());
        self.ask(
            Question::ThreadName(id, thread),
            tr("Rename thread"),
            window,
            cx,
        );
        if let Some(field) = &self.sidebar.field {
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value(title, window, cx));
        }
    }

    pub(super) fn answer_thread_name(
        &mut self,
        id: u64,
        thread: u64,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        match store.groups().rename_thread(id, thread, name) {
            Ok(()) => {
                self.close_field(window, cx);
                self.read_groups();
            }
            Err(error) => {
                if let Some(field) = &mut self.sidebar.field {
                    field.error = Some(error.into());
                }
            }
        }
        cx.notify();
    }

    /// The first room and the threads of a group, and the button that starts another.
    fn thread_strip(&self, group: &Group, cx: &Context<Self>) -> Stateful<Div> {
        let id = group.id;
        let chips = group.rooms().enumerate().map(|(index, thread)| {
            let title = match thread.and_then(|t| group.thread(t)) {
                None => tr("Chat").to_owned(),
                Some(t) if t.title.is_empty() => tr("New thread").to_owned(),
                Some(t) => t.title.clone(),
            };
            let shown = self.room(id).thread == thread;
            button(("thread", index), title, shown, cx)
                .debug_selector(move || format!("thread-{index}"))
                .max_w(px(220.))
                .truncate()
                .when(group.unread_in(thread), |chip| {
                    chip.font_weight(FontWeight::BOLD)
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    match thread {
                        // A second click names it, as a double click on its tab does.
                        Some(thread)
                            if event.click_count() == 2 && !this.bots.popped.contains_key(&id) =>
                        {
                            this.ask_thread_name(id, thread, window, cx);
                        }
                        _ => this.open_thread(id, thread, window, cx),
                    }
                }))
        });
        div()
            .id("group-threads")
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(cx.theme().border)
            .children(chips)
            .child(
                Button::new("thread-new")
                    .debug_selector(|| "thread-new".to_owned())
                    .icon(IconName::Plus)
                    .label(tr("New thread"))
                    .ghost()
                    .xsmall()
                    .tooltip(tr("starts fresh"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_thread(id, window, cx);
                    })),
            )
    }

    /// Show what a member did in a turn, or hide it again.
    fn toggle_work(
        &mut self,
        id: u64,
        of: String,
        bot: &str,
        turn: &GroupTurn,
        cx: &mut Context<Self>,
    ) {
        if self
            .room_mut(id)
            .work
            .take()
            .is_some_and(|work| work.of == of)
        {
            cx.notify();
            return;
        }
        let agent = self
            .bot_in(bot)
            .map_or_default(|bot| bot.settings.agent.clone());
        let kind = agent.split(':').next().unwrap_or_default().to_owned();
        let file = self
            .chat_roots(&agent)
            .and_then(|roots| session_file_of(&roots, &kind, &turn.session));
        let told = [
            format!("{}-{}.md", id, turn.post),
            format!("(room message {}):", turn.post),
        ];
        let lines = file.map_or_default(|file| {
            turn_lines(&chat_window(&kind, &file, TURN_MESSAGES).messages, &told)
        });
        self.room_mut(id).work = Some(Work { of, lines });
        cx.notify();
    }

    /// The button that shows the work of a turn, and the work when it is shown.
    fn work_of(&self, id: u64, of: &str, bot: &str, turn: GroupTurn, cx: &Context<Self>) -> Div {
        let shown = self.room(id).work.as_ref().filter(|work| work.of == of);
        let lines = shown.map(|work| {
            let empty = work.lines.is_empty();
            div()
                .debug_selector(|| "group-work".to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .pl_2()
                .border_l_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .children(empty.then(|| tr("Nothing of this turn can be read.").to_owned()))
                .children(work.lines.clone())
        });
        let (of, bot) = (of.to_owned(), bot.to_owned());
        let selector = format!("work-{of}");
        let label = if lines.is_some() {
            tr("Hide work")
        } else {
            tr("Show work")
        };
        let toggle = Button::new(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .label(label)
            .ghost()
            .xsmall()
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_work(id, of.clone(), &bot, &turn, cx);
            }));
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(toggle)
            .children(lines)
    }

    /// Stop the turn of one member of the shown room, or of all: what is owed is not given, and an agent that works
    /// on it or asks to be allowed something is interrupted with Escape, as its own Stop does.
    fn stop_group(&mut self, id: u64, bot: Option<&str>, cx: &mut Context<Self>) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let thread = self.room(id).thread;
        match store.groups().stop(id, thread, bot) {
            Ok(chats) => {
                for chat in chats {
                    let busy =
                        matches!(Status::read(&chat), Some(Status::Working | Status::Waiting));
                    // One that asks is told to nothing but its keys.
                    if busy && let Some(view) = self.pane_of(&chat) {
                        // Nothing is left to stop where the agent does not read.
                        let _ = view.read(cx).type_to(&self.reader(None), &b"\x1b"[..]);
                    }
                }
                self.read_groups();
            }
            Err(error) => self.sidebar.report(error),
        }
        cx.notify();
    }

    /// The terminal of the chat that reports in this file.
    fn pane_of(&self, chat: &Path) -> Option<Entity<crate::terminal_view::TerminalView>> {
        let mut panes = self.panes.values();
        let pane = panes.find(|pane| pane.status_file.as_deref() == Some(chat));
        pane.map(|pane| pane.view.clone())
    }

    /// Answer the permission prompt of a member's chat, unless it asks for something else by now.
    fn answer_member(
        &mut self,
        id: u64,
        chat: &Path,
        told: &str,
        choice: approval::Choice,
        cx: &mut Context<Self>,
    ) {
        if approval::waiting(chat).as_deref() == Some(told)
            && let Some(view) = self.pane_of(chat)
            && view.read(cx).type_to(&self.reader(None), choice.keys())
        {
            let answered = (chat.to_owned(), told.to_owned());
            self.room_mut(id).answered.push(answered);
        }
        cx.notify();
    }

    /// What the chats of the members of the shown room ask to be allowed.
    fn member_requests(&self, group: &Group, cx: &Context<Self>) -> Vec<Div> {
        let members = group.members_in(self.room(group.id).thread).iter();
        let asking = members.filter_map(|member| {
            let chat = member.chat.clone()?;
            let told = approval::waiting(&chat)?;
            let bot = self.bot_in(&member.bot)?;
            let answered = &self.room(group.id).answered;
            (!answered.iter().any(|(c, t)| *c == chat && *t == told)).then_some((bot, chat, told))
        });
        asking
            .enumerate()
            .filter_map(|(index, (bot, chat, told))| {
                let request = approval::read(told.clone())?;
                let folder = bot.folder.clone();
                let id = group.id;
                let answer: approval::Answer =
                    std::rc::Rc::new(move |this, choice, window, cx| match choice {
                        Some(choice) => this.answer_member(id, &chat, &told, choice, cx),
                        None => this.open_member_chat(id, &folder, Some(&chat), window, cx),
                    });
                let card =
                    Self::approval_card(Some(&request), &format!("-{index}"), None, &answer, cx);
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("{} · {}", bot.name, tr("Needs you"))),
                        )
                        .child(card),
                )
            })
            .collect()
    }

    /// The work of the turns that go on.
    fn live_work(&self, group: &Group, cx: &Context<Self>) -> Vec<Div> {
        let members = group.members_in(self.room(group.id).thread).iter();
        members
            .filter(|m| m.asked && m.owed.is_empty())
            .filter_map(|member| {
                let bot = self.bot_in(&member.bot)?;
                let of = format!("live-{}", member.bot);
                let work = self.work_of(group.id, &of, &member.bot, member.turn()?, cx);
                let name = div().text_xs().child(bot.name.clone());
                Some(div().flex().items_start().gap_2().child(name).child(work))
            })
            .collect()
    }

    /// Who has been asked and has not replied, with how its chat is.
    fn waiting_rows(&self, group: &Group, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let muted = cx.theme().muted_foreground;
        let id = group.id;
        let members = group.members_in(self.room(group.id).thread).iter();
        let asked = members.filter(|m| m.asked).enumerate();
        asked
            .filter_map(|(index, member)| {
                let bot = self.bot_in(&member.bot)?;
                let status = member
                    .chat
                    .as_ref()
                    .and_then(|file| Status::parse(&fs::read_to_string(file).unwrap_or_default()));
                let said = match status {
                    Some(Status::Waiting) => trf("{} needs you", &[&bot.name]),
                    Some(Status::Done) => trf("{} has not replied here", &[&bot.name]),
                    _ if member.owed.is_empty() => trf("{} is working", &[&bot.name]),
                    _ => trf("Asking {}…", &[&bot.name]),
                };
                let (folder, chat) = (member.bot.clone(), member.chat.clone());
                let stopped = member.bot.clone();
                let stop = Button::new(("group-stop", index))
                    .debug_selector(move || format!("group-stop-{index}"))
                    .label(trf("Stop {}", &[&bot.name]))
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_group(id, Some(&stopped), cx);
                    }));
                Some(
                    div()
                        .id(("asked", index))
                        .debug_selector(move || format!("asked-{index}"))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(muted)
                        .cursor_pointer()
                        .child(Icon::new(IconName::LoaderCircle).size_3())
                        .child(said)
                        .child(stop)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_member_chat(id, &folder, chat.as_ref(), window, cx);
                        })),
                )
            })
            .collect()
    }

    fn message_rows(&self, group: &Group, thread: Option<u64>, cx: &Context<Self>) -> Vec<Div> {
        let muted = cx.theme().muted_foreground;
        let said: Vec<&orcxide_core::GroupMessage> = group.said_in(thread).collect();
        said.iter()
            .map(|&message| {
                let asked = asked_line(&said, message);
                let who = if message.from.is_some() {
                    message.name.clone()
                } else {
                    tr("You").to_owned()
                };
                div()
                    .flex()
                    .flex_col()
                    .when(message.from.is_none(), |m| {
                        m.bg(cx.theme().secondary).rounded_lg().px_2().py_1()
                    })
                    .children(asked.map(|(from, to)| {
                        let id = message.id;
                        div()
                            .debug_selector(move || format!("peer-{id}"))
                            .text_xs()
                            .text_center()
                            .text_color(muted)
                            .child(trf("{} asked {}", &[&from, &to]))
                    }))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .text_color(muted)
                            .child(who)
                            .child(super::age(
                                super::now().saturating_sub(u64::try_from(message.at).unwrap_or(0)),
                            ))
                            .children(self.group_reply_button(group.id, message, cx)),
                    )
                    .child(div().whitespace_normal().child(message.text.clone()))
                    .children(Self::posted_files(message, cx))
                    .children(
                        message
                            .from
                            .as_ref()
                            .zip(message.turn.clone())
                            .map(|(bot, turn)| {
                                self.work_of(group.id, &message.id.to_string(), bot, turn, cx)
                            }),
                    )
            })
            .collect()
    }

    /// "Reply to <bot>" on what a bot said: its name stands in the field, ready to be written to.
    fn group_reply_button(
        &self,
        id: u64,
        message: &orcxide_core::GroupMessage,
        cx: &Context<Self>,
    ) -> Option<Button> {
        let bot = self.bot_in(message.from.as_deref()?)?;
        let mention = format!("@{} ", bot.name);
        let said = message.id;
        let index = usize::try_from(said).unwrap_or_default();
        Some(
            Button::new(("group-reply", index))
                .debug_selector(move || format!("group-reply-{said}"))
                .icon(IconName::Reply)
                .ghost()
                .xsmall()
                .tooltip(trf("Reply to {}", &[&bot.name]))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let Some(input) = this.room(id).input.clone() else {
                        return;
                    };
                    input.update(cx, |input, cx| {
                        let written = input.value().to_string();
                        if !written.starts_with(&mention) {
                            input.set_value(format!("{mention}{written}"), window, cx);
                        }
                        input.focus(window, cx);
                    });
                })),
        )
    }

    /// Before the first message: what the room is for, and names to start with.
    fn group_start(&self, group: &Group, cx: &Context<Self>) -> Div {
        let id = group.id;
        let chips = group
            .members
            .iter()
            .filter_map(|m| self.bot_in(&m.bot))
            .take(4)
            .enumerate()
            .map(move |(index, bot)| {
                let mention = format!("@{} ", bot.name);
                button(("mention", index), mention.trim().to_owned(), false, cx)
                    .debug_selector(move || format!("mention-{index}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(input) = this.room(id).input.clone() else {
                            return;
                        };
                        input.update(cx, |input, cx| {
                            if input.value().is_empty() {
                                input.set_value(mention.clone(), window, cx);
                            }
                            input.focus(window, cx);
                        });
                    }))
            });
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .py_12()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(group.name.clone()),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(tr(
                "Start a conversation with this group. Mention bots with @Name or @everyone.",
            )))
            .child(div().flex().flex_wrap().gap_2().children(chips))
    }

    /// Its name, members and who replies, and the buttons that change and delete it.
    fn group_header(&self, group: &Group, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let id = group.id;
        let popped = self.bots.popped.contains_key(&id);
        let names: Vec<String> = group
            .members
            .iter()
            .filter_map(|m| self.bot_in(&m.bot))
            .map(|bot| bot.name.clone())
            .collect();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(group.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(format!(
                        "{} · {}",
                        names.join(", "),
                        trf("Replies: {}", &[&self.reply_words(&group.reply)])
                    )),
            )
            .child(
                Button::new("group-items-button")
                    .debug_selector(|| "group-items-button".to_owned())
                    .label(tr("Items"))
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let room = this.room_mut(id);
                        room.items = !room.items;
                        this.read_items();
                        cx.notify();
                    })),
            )
            .when(!popped, |row| {
                row.child(
                    Button::new("group-popout")
                        .debug_selector(|| "group-popout".to_owned())
                        .icon(IconName::ExternalLink)
                        .ghost()
                        .xsmall()
                        .tooltip(tr("Open in new window"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pop_out_group(id, window, cx);
                        })),
                )
                .child(
                    Button::new("group-members-button")
                        .debug_selector(|| "group-members-button".to_owned())
                        .label(tr("Manage members"))
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.ask_group(Some(id), window, cx);
                        })),
                )
                .child(
                    Button::new("group-delete")
                        .debug_selector(|| "group-delete".to_owned())
                        .icon(IconName::Trash)
                        .ghost()
                        .xsmall()
                        .tooltip(tr("Delete group"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.ask_group_deletion(id, window, cx);
                        })),
                )
            })
    }

    pub(super) fn group_view(&self, id: u64, cx: &Context<Self>) -> AnyElement {
        let Some(group) = self.group(id) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let header = self.group_header(group, cx);
        let thread = self.room(id).thread;
        let strip = self.thread_strip(group, cx);
        let (handoffs, paused) = group.handed(thread);
        let paused = paused.then(|| {
            div().text_xs().text_color(muted).child(trf(
                "Paused after {} hand-offs. Reply to continue.",
                &[&handoffs.to_string()],
            ))
        });
        let empty = group
            .said_in(thread)
            .next()
            .is_none()
            .then(|| self.group_start(group, cx));
        let messages = div()
            .id("group-messages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.room(id).scroll)
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .children(empty)
            .children(self.message_rows(group, thread, cx))
            .children(paused)
            .children(self.waiting_rows(group, cx))
            .children(self.live_work(group, cx))
            .children(self.member_requests(group, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .id("group-room")
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(strip)
                            .child(messages)
                            .child(self.group_composer(id, cx)),
                    )
                    .children(self.room(id).items.then(|| self.group_items(group, cx))),
            )
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dropped: &ExternalPaths, _, cx| {
                this.attach_to_group(id, dropped.paths(), cx);
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_hand_off_says_who_asked_whom() {
        let said = |id, from: &str, post| orcxide_core::GroupMessage {
            id,
            thread: None,
            from: (!from.is_empty()).then(|| from.to_owned()),
            name: from.to_owned(),
            text: "x".to_owned(),
            files: Vec::new(),
            at: 0,
            turn: (post > 0).then(|| orcxide_core::GroupTurn {
                post,
                session: "s".to_owned(),
            }),
        };
        let all = [said(1, "", 0), said(2, "Scout", 1), said(3, "Fixer", 2)];
        let all: Vec<_> = all.iter().collect();
        assert_eq!(super::asked_line(&all, all[1]), None);
        assert_eq!(
            super::asked_line(&all, all[2]),
            Some(("Scout".to_owned(), "Fixer".to_owned()))
        );
    }

    use super::turn_lines;
    use orcxide_core::Message;

    fn said(from_user: bool, text: &str) -> Message {
        Message {
            from_user,
            text: text.to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: None,
            aside: None,
            record: None,
        }
    }

    #[test]
    fn the_work_of_a_turn_is_what_follows_the_line_that_gave_it() {
        let messages = [
            said(true, "Read /h/.groups/1-1.md and answer"),
            said(false, "old"),
            said(true, "Read /h/.groups/1-3.md and answer"),
            said(false, "looking"),
            said(true, "something else"),
            said(false, "other"),
        ];
        assert_eq!(turn_lines(&messages, &["1-3.md".to_owned()]), ["looking"]);
        assert_eq!(
            turn_lines(&messages, &["1-9.md".to_owned()]),
            Vec::<String>::new()
        );
    }
}
