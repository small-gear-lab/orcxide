// A bot's chats opened from the `@` list follow Orca (https://github.com/stablyai/orca), commit b776a4d281:
//   src/renderer/src/components/native-chat/composer/pickers/use-native-chat-mention-chat-drill.ts
//   src/renderer/src/components/native-chat/composer/pickers/NativeChatMentionChatList.tsx
//   src/shared/bots/turns/bot-mention-context.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One level under a bot in the `@` list: its chats, one of which a message can name.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{
    Bot, ChatNotes, Session, bot_chat_token, is_bot_opening, session_cache, sessions_where,
};

use super::Workbench;
use super::composer::{Composer, Offer};
use crate::i18n::{tr, trf};

/// How many chats of a bot are looked for.
const CHATS: usize = 500;

/// The chats of a bot that are open under the `@`. Opening them does not edit the text: this holds where they were
/// opened, and the filter is whatever is typed after that point, spaces included.
pub(super) struct Drill {
    /// The folder of the open bot; none once the bots are back, which stay over the same `@`.
    bot: Option<String>,
    /// The text typed after `at` when the bots came back, which must not change for them to stay.
    back_with: String,
    /// Where the `@` is: a pick replaces from here to the cursor.
    from: usize,
    /// The cursor when the chats opened.
    at: usize,
    /// The text before `at`, which must stay as it was.
    before: String,
    /// None while they are read.
    chats: Option<Vec<MentionChat>>,
    _read: Task<()>,
}

/// One chat of a bot that a message can name.
struct MentionChat {
    id: String,
    title: String,
    line: String,
    modified: u64,
    /// The Home Chat of another bot, which the bot alone reaches.
    plain: bool,
}

/// What the list under `@` shows while the chats of a bot are open.
pub(super) enum Level {
    /// The bots and the files; where the cursor counts as standing, when the chats were left.
    Bots(Option<usize>),
    Chats,
}

impl Drill {
    fn live(&self, value: &str, cursor: usize) -> bool {
        let Some(typed) = value.get(self.at..cursor) else {
            return false;
        };
        value.starts_with(&self.before)
            && !typed.contains('\n')
            && (self.bot.is_some() || typed == self.back_with)
    }

    pub(super) const fn open(&self) -> bool {
        self.bot.is_some()
    }
}

/// Those of `chats` whose title or second line holds every word typed.
fn matching<'a>(
    chats: &'a [MentionChat],
    filter: &'a str,
) -> impl Iterator<Item = &'a MentionChat> {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    chats.iter().filter(move |chat| {
        let text = format!("{} {}", chat.title, chat.line).to_lowercase();
        words.iter().all(|word| text.contains(word))
    })
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Workbench {
    /// Close what no longer holds, and say what is to be offered.
    pub(super) fn mention_level(&mut self, value: &str, cursor: usize) -> Level {
        let Some(composer) = self.composer_mut() else {
            return Level::Bots(None);
        };
        let Some(drill) = &composer.drill else {
            return Level::Bots(None);
        };
        // Once the text no longer holds where the chats opened, they stay closed even if it comes back.
        if !drill.live(value, cursor) {
            composer.drill = None;
            return Level::Bots(None);
        }
        if drill.bot.is_some() {
            Level::Chats
        } else {
            Level::Bots(Some(drill.at))
        }
    }

    /// Offer the chats of the open bot that the filter leaves.
    pub(super) fn offer_chats(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = self.composer_mut() else {
            return;
        };
        let input = composer.input.read(cx);
        let (value, cursor) = (input.value(), input.cursor());
        let bots = &self.bots.list;
        let Some(composer) = self.chat.as_mut().map(|chat| &mut chat.composer) else {
            return;
        };
        let Some(drill) = &composer.drill else {
            return;
        };
        let bot = bots
            .iter()
            .find(|bot| Some(&bot.folder) == drill.bot.as_ref());
        let filter = value.get(drill.at..cursor).unwrap_or_default();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or_default(|since| since.as_secs());
        let offered = bot
            .zip(drill.chats.as_deref())
            .map_or_default(|(bot, chats)| {
                matching(chats, filter)
                    .map(|chat| {
                        let insert = if chat.plain {
                            format!("@{}", bot.name)
                        } else {
                            bot_chat_token(&bot.name, &bot.folder, &chat.id)
                        };
                        let ago = crate::dashboard::ago(chat.modified, now).map_or_else(
                            || tr("now").to_owned(),
                            |(count, unit)| format!("{count}{unit}"),
                        );
                        Offer {
                            start: drill.from,
                            insert,
                            label: Some(chat.title.clone().into()),
                            about: format!("{ago}  {}", chat.line).into(),
                            bot: None,
                        }
                    })
                    .collect()
            });
        composer.offered = offered;
        composer.selected = 0;
        cx.notify();
    }

    /// Open the chats of the bot of the offer at `at`, or of the chosen one; false when it is no bot, or is paused.
    pub(super) fn open_mention_chats(&mut self, at: Option<usize>, cx: &mut Context<Self>) -> bool {
        let Some(composer) = self.composer_mut() else {
            return false;
        };
        let Some(offer) = composer.offered.get(at.unwrap_or(composer.selected)) else {
            return false;
        };
        let (Some(folder), start) = (offer.bot.clone(), offer.start) else {
            return false;
        };
        let bot = self.bots.list.iter().find(|bot| bot.folder == folder);
        let Some(bot) = bot.filter(|bot| !bot.settings.paused).cloned() else {
            return false;
        };
        let read = self.read_mention_chats(bot, cx);
        let Some(composer) = self.composer_mut() else {
            return false;
        };
        let input = composer.input.read(cx);
        let (value, cursor) = (input.value(), input.cursor());
        // Back at the bots over the same `@`: the text typed after it is the filter again.
        let point = composer.drill.as_ref().map_or(cursor, |drill| drill.at);
        composer.drill = Some(Drill {
            bot: Some(folder),
            back_with: String::new(),
            from: start,
            at: point,
            before: value.get(..point).unwrap_or_default().to_owned(),
            chats: None,
            _read: read,
        });
        composer.offered.clear();
        cx.notify();
        self.offer_chats(cx);
        true
    }

    /// The chats of `bot` that take mail now: not closed, not this one, and not one of a group. The latest first.
    fn read_mention_chats(&self, bot: Bot, cx: &Context<Self>) -> Task<()> {
        let places = self.distinct_history();
        let chat = self.chat.as_ref();
        let own = chat.and_then(|chat| {
            let said = std::fs::read_to_string(crate::status::session_file(&chat.status_file));
            Some(said.ok()?.trim().to_owned())
        });
        let here = chat.and_then(|chat| chat.composer.directory.as_deref());
        // The Home Chat of another bot is reached by naming the bot alone.
        let home = (here != Some(&bot.home))
            .then(|| Self::home_of(&bot)?.session)
            .flatten();
        let groups = self.bots.groups.clone();
        cx.spawn(async move |this, cx| {
            let folder = bot.folder.clone();
            let found = cx
                .background_spawn(async move {
                    let notes = ChatNotes::read(&bot.home).unwrap_or_default();
                    let mut found: Vec<Session> = places
                        .iter()
                        .flat_map(|(_, roots)| {
                            let in_home =
                                |s: &Session| s.directory.as_deref() == Some(bot.home.as_path());
                            sessions_where(roots, CHATS, session_cache().as_deref(), in_home)
                        })
                        .filter(|s| !notes.removed(&s.id) && own.as_ref() != Some(&s.id))
                        .filter(|s| !groups.iter().any(|group| group.uses_session(&s.id)))
                        .collect();
                    found.sort_by_key(|session| std::cmp::Reverse(session.modified));
                    found
                        .into_iter()
                        .map(|session| {
                            let own_title = (!is_bot_opening(&session.title, &bot.home))
                                .then_some(session.title.as_str());
                            let title =
                                one_line(notes.name(&session.id).or(own_title).unwrap_or_default());
                            MentionChat {
                                title: if title.is_empty() {
                                    tr("(untitled)").to_owned()
                                } else {
                                    title
                                },
                                line: one_line(&session.preview),
                                modified: session.modified,
                                plain: home.as_ref() == Some(&session.id),
                                id: session.id,
                            }
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(composer) = this.composer_mut() else {
                    return;
                };
                let open = composer.drill.as_mut();
                if let Some(drill) = open.filter(|drill| drill.bot.as_ref() == Some(&folder)) {
                    drill.chats = Some(found);
                    this.offer_chats(cx);
                }
            });
        })
    }

    /// Go back to the bots over the same `@`; false when no chats are open.
    pub(super) fn close_mention_chats(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(composer) = self.composer_mut() else {
            return false;
        };
        let input = composer.input.read(cx);
        let (value, cursor) = (input.value(), input.cursor());
        let Some(drill) = composer.drill.as_mut().filter(|drill| drill.open()) else {
            return false;
        };
        drill.bot = None;
        let typed = value.get(drill.at..cursor).unwrap_or_default();
        typed.clone_into(&mut drill.back_with);
        self.suggest(window, cx);
        true
    }

    /// Whether the chats are open and nothing is typed to filter them.
    pub(super) fn mention_chats_unfiltered(&self, cx: &Context<Self>) -> bool {
        self.chat.as_ref().is_some_and(|chat| {
            let open = chat.composer.drill.as_ref().filter(|drill| drill.open());
            open.is_some_and(|drill| chat.composer.input.read(cx).cursor() == drill.at)
        })
    }

    /// "‹ Bot" over the chats, and why there is none of them.
    pub(super) fn mention_chats_lines(
        composer: &Composer,
        bots: &[Bot],
        cx: &Context<Self>,
    ) -> (Option<Stateful<Div>>, Option<Div>) {
        let Some(drill) = composer.drill.as_ref().filter(|drill| drill.open()) else {
            return (None, None);
        };
        let bot = bots
            .iter()
            .find(|bot| Some(&bot.folder) == drill.bot.as_ref());
        let name = bot.map_or_default(|bot| bot.name.as_str());
        let header = div()
            .id("mention-back")
            .debug_selector(|| "mention-back".to_owned())
            .px_2()
            .py_0p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().accent))
            .child(format!("‹ {name}"))
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tr("Back to bots")).build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_mention_chats(window, cx);
            }));
        let why = match &drill.chats {
            None => Some(trf("Loading {}'s chats…", &[name])),
            Some(chats)
                if chats.iter().all(|chat| chat.plain) && composer.offered.len() == chats.len() =>
            {
                Some(tr("No other chats").to_owned())
            }
            Some(_) if composer.offered.is_empty() => Some(tr("No matching chats").to_owned()),
            Some(_) => None,
        };
        let why = why.map(|why| div().px_2().py_0p5().opacity(0.6).child(why));
        (Some(header), why)
    }
}
