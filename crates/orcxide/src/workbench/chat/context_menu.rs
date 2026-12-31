// The entries of the menu of a chat, their order and their words, what a right click is taken to be on, and that a
// selection the press missed is dropped follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/renderer/src/components/native-chat/pane/actions/use-native-chat-context-menu.tsx
//   src/renderer/src/components/native-chat/pane/actions/native-chat-context-menu-target.ts
//   src/renderer/src/components/native-chat/pane/actions/NativeChatContextMenuItems.tsx
//   src/renderer/src/components/native-chat/pane/actions/NativeChatPaneMenuItems.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The menu of a right click on the conversation: what was pressed, then the chat, then its pane.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::base::TextSelection;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use markdown::mdast::Node;

use super::Chat;
use super::rows::Ready;
use crate::config::Config;
use crate::i18n::tr;
use crate::layout::Direction;
use crate::terminal_view::Asked;
use crate::workbench::shortcuts::hint;
use crate::workbench::{Id, SplitDown, SplitRight, ToggleChat, Workbench};

/// What a right press was on.
#[derive(Default)]
pub(in crate::workbench) struct Pressed {
    message: Option<usize>,
    code: Option<String>,
    link: Option<String>,
    picture: Option<Ready>,
    /// The press was on what is selected.
    in_selection: bool,
}

/// One part of what a press was on, as the element that holds it says.
pub(super) enum Under {
    Message(usize),
    Words {
        code: Option<String>,
        link: Option<String>,
        in_selection: bool,
    },
    Picture(Ready),
}

/// Takes what an element says is under a right press.
pub(super) type Noting = Rc<dyn Fn(Under, &mut App)>;

/// The code of the block of `text` that the source offset `offset` is in.
pub(super) fn code_at(text: &str, offset: usize) -> Option<String> {
    fn find(node: &Node, offset: usize) -> Option<String> {
        if let Node::Code(code) = node
            && let Some(place) = &code.position
            && (place.start.offset..=place.end.offset).contains(&offset)
        {
            return Some(code.value.clone());
        }
        node.children()?
            .iter()
            .find_map(|child| find(child, offset))
    }
    let tree = markdown::to_mdast(text, &markdown::ParseOptions::gfm()).ok()?;
    find(&tree, offset)
}

/// Whether the chat can go back to before the message that was pressed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rewind {
    Not,
    Now,
    /// Why not as things are.
    Refused(&'static str),
}

/// How the pane of the chat stands in its tab.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Alone,
    Beside,
    /// Shown over the panes beside it.
    Expanded,
}

/// What the menu knows of the chat as it opens.
struct Facts {
    selected: Option<String>,
    link: Option<Link>,
    code: Option<String>,
    message: Option<(usize, String)>,
    rewind: Rewind,
    picture: Option<Ready>,
    pane: Pane,
    agent: bool,
    session: bool,
}

/// Where a link of a message leads.
#[derive(Clone)]
enum Link {
    Address(String),
    File {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
}

/// What a row for a link does.
type Open = Box<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

impl Link {
    /// The rows that open it, the usual way first.
    fn rows(&self) -> Vec<(&'static str, Open)> {
        match self {
            Self::Address(url) if url.starts_with("http://") || url.starts_with("https://") => {
                let in_app = Config::load().unwrap_or_default().browser.open_links_in_app;
                [in_app, !in_app]
                    .map(|in_app| {
                        let url = url.clone();
                        let open: Open = Box::new(move |this, window, cx| {
                            this.open_link_in(url.clone(), in_app, window, cx);
                        });
                        let label = if in_app {
                            "Orcxide Browser"
                        } else {
                            "System Browser"
                        };
                        (label, open)
                    })
                    .into()
            }
            Self::Address(address) => {
                let address = address.clone();
                vec![("Open link", Box::new(move |_, _, cx| cx.open_url(&address)))]
            }
            Self::File { path, line, column } => {
                let (file, line, column) = (path.clone(), *line, *column);
                let (system, folder) = (path.clone(), path.clone());
                let label = if path.is_dir() {
                    "Open folder"
                } else {
                    "Open file"
                };
                vec![
                    (
                        label,
                        Box::new(move |this, window, cx| {
                            this.view_file_at(&file, line, column, window, cx);
                        }),
                    ),
                    (
                        "Open with default app",
                        Box::new(move |_, _, cx| cx.open_with_system(&system)),
                    ),
                    (
                        "Open Containing Folder",
                        Box::new(move |_, _, cx| cx.reveal_path(&folder)),
                    ),
                ]
            }
        }
    }

    /// The row that copies where it leads.
    fn copy(&self) -> (&'static str, String) {
        match self {
            Self::Address(address) => ("Copy link", address.clone()),
            Self::File { path, .. } => ("Copy Path", path.to_string_lossy().into_owned()),
        }
    }
}

impl Workbench {
    /// Forget what the last right press on the chat of `pane` was on, before this one is told.
    pub(super) fn forget_pressed(&mut self, pane: Id) {
        if let Some(chat) = self.chat_mut(pane) {
            chat.pressed = Pressed::default();
        }
    }

    /// Takes what the elements of the chat of `pane` say is under a right press.
    pub(super) fn noting(pane: Id, cx: &Context<Self>) -> Noting {
        let workbench = cx.weak_entity();
        Rc::new(move |under, cx| {
            let _ = workbench.update(cx, |this, _| {
                let Some(chat) = this.chat_mut(pane) else {
                    return;
                };
                let pressed = &mut chat.pressed;
                match under {
                    Under::Message(index) => pressed.message = Some(index),
                    Under::Words {
                        code,
                        link,
                        in_selection,
                    } => {
                        pressed.code = code;
                        pressed.link = link;
                        pressed.in_selection = in_selection;
                    }
                    Under::Picture(picture) => pressed.picture = Some(picture),
                }
            });
        })
    }

    fn menu_facts(&self, pane: Id, selected: String) -> Option<Facts> {
        let chat = self.chat_in(pane)?;
        let pressed = &chat.pressed;
        let tab = self
            .workspace()
            .tabs
            .iter()
            .find(|tab| tab.layout.panes().contains(&pane))?;
        let message = pressed
            .message
            .and_then(|index| Some((index, chat.messages.get(index)?)))
            .filter(|(_, message)| !message.tool && !message.text.is_empty());
        Some(Facts {
            selected: Some(selected).filter(|s| pressed.in_selection && !s.trim().is_empty()),
            link: pressed
                .link
                .as_deref()
                .and_then(|link| Self::followed_link(chat, link)),
            code: pressed.code.clone(),
            message: message.map(|(index, message)| (index, message.text.clone())),
            rewind: match message {
                Some((index, message)) if Self::rewinds(chat, index, message) => {
                    Self::no_rewind(chat).map_or(Rewind::Now, Rewind::Refused)
                }
                _ => Rewind::Not,
            },
            picture: pressed.picture.clone(),
            pane: if tab.layout.panes().len() == 1 {
                Pane::Alone
            } else if tab.zoomed && tab.active == pane {
                Pane::Expanded
            } else {
                Pane::Beside
            },
            agent: tab.agent.is_some() && self.agent_pane(tab) == Some(pane),
            session: self.conversation_of(pane).is_some(),
        })
    }

    /// Where the link `address` of a message of `chat` leads.
    fn followed_link(chat: &Chat, address: &str) -> Option<Link> {
        // What is done with a file here can not be done with one of a host.
        if chat.host.is_some() {
            let web = address.contains("://") && !address.starts_with("file://");
            return web.then(|| Link::Address(address.to_owned()));
        }
        match super::paths::followed(address, chat.composer.directory()) {
            Some(file) => Some(Link::File {
                path: file.path,
                line: file.line,
                column: file.column,
            }),
            None if address.contains("://") => Some(Link::Address(address.to_owned())),
            None => None,
        }
    }

    /// The menu of the chat of `pane`, for what was pressed.
    pub(super) fn chat_menu(
        workbench: &WeakEntity<Self>,
        pane: Id,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(entity) = workbench.upgrade() else {
            return menu;
        };
        let selected = TextSelection::selected_text(window, cx);
        let had_selection = !selected.trim().is_empty();
        let Some(facts) = entity.read(cx).menu_facts(pane, selected) else {
            return menu;
        };
        // As the menus of the system do, a press that missed the selection drops it.
        if had_selection && facts.selected.is_none() {
            TextSelection::clear(window, cx);
        }
        let target = Target {
            workbench: workbench.clone(),
            pane,
        };
        let menu = Self::pressed_items(menu, &target, &facts);
        let menu = Self::chat_items(menu.separator(), &target, &facts, cx);
        let menu = Self::quick_items(menu, workbench, pane, window, cx);
        Self::pane_items(menu, &target, &facts, window, cx)
    }

    /// The rows for what was right clicked.
    fn pressed_items(mut menu: PopupMenu, target: &Target, facts: &Facts) -> PopupMenu {
        if let Some(picture) = facts.picture.clone() {
            menu = menu.item(target.item("Copy image", move |this, _, cx| {
                this.copy_chat_picture(&picture, cx);
            }));
        }
        if let Some(selected) = &facts.selected {
            let text = selected.clone();
            menu = menu.item(
                keyed("Copy", "Ctrl+C".to_owned()).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                }),
            );
            let text = selected.clone();
            menu = menu.item(target.item("Add to Chat", move |this, window, cx| {
                TextSelection::clear(window, cx);
                this.quote_into_field(&text, window, cx);
            }));
        }
        if let Some(link) = &facts.link {
            for (at, (label, _)) in link.rows().into_iter().enumerate() {
                let link = link.clone();
                menu = menu.item(target.item(label, move |this, window, cx| {
                    if let Some((_, open)) = link.rows().get(at) {
                        open(this, window, cx);
                    }
                }));
            }
            let (label, copied) = link.copy();
            menu = menu.item(copying(label, copied));
        }
        if let Some(code) = &facts.code {
            menu = menu.item(copying("Copy code", code.clone()));
        }
        if let Some((index, text)) = &facts.message {
            let index = *index;
            menu = menu.item(copying("Copy message", text.clone()));
            menu = menu.item(target.item("Reply", move |this, window, cx| {
                this.answer_message(index, window, cx);
            }));
            if facts.rewind != Rewind::Not {
                // A disabled row says why.
                let reason = match facts.rewind {
                    Rewind::Refused(why) => Some(tr(why)),
                    _ => None,
                };
                let row = target.on_click(rewind_row(reason), move |this, window, cx| {
                    this.ask_rewind(index, window, cx);
                });
                menu = menu.item(row.disabled(reason.is_some()));
            }
        }
        menu
    }

    /// The rows for the chat as a whole.
    fn chat_items(mut menu: PopupMenu, target: &Target, facts: &Facts, cx: &App) -> PopupMenu {
        let find = keyed("Find in chat", "Ctrl+F".to_owned());
        menu = menu.item(target.on_click(find, |this, window, cx| {
            this.find_in_chat(window, cx);
        }));
        let terminal = keyed("Continue in Terminal", hint(&ToggleChat, cx));
        menu = menu.item(target.on_click(terminal, |this, window, cx| {
            this.leave_chat(window, cx);
        }));
        let pane = target.pane;
        if facts.agent {
            menu = menu.item(target.item("Hand Off to Agent", move |this, window, cx| {
                this.pane_asked(pane, Asked::HandOff, window, cx);
            }));
        }
        menu.item(target.item("Copy Context", move |this, _, cx| {
            this.copy_pane_context(pane, cx);
        }))
    }

    /// The saved commands, each run in a new tab, as Orca's menu of a chat offers them.
    fn quick_items(
        menu: PopupMenu,
        workbench: &WeakEntity<Self>,
        pane: Id,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(entity) = workbench.upgrade() else {
            return menu;
        };
        let commands = entity.read(cx).quick_here();
        let target = Target {
            workbench: workbench.clone(),
            pane,
        };
        menu.submenu(tr("Quick Commands"), window, cx, move |mut menu, _, _| {
            for command in &commands {
                let (command, shown) = (command.clone(), command.label.clone());
                let row = PopupMenuItem::element(move |_, _| {
                    let label = shown.clone();
                    div()
                        .debug_selector(move || format!("chat-menu-quick-{label}"))
                        .child(shown.clone())
                });
                menu = menu.item(target.on_click(row, move |this, window, cx| {
                    this.run_quick_command(&command, window, cx);
                }));
            }
            menu.item(target.item("Add command…", |this, window, cx| {
                this.open_quick_form(None, window, cx);
            }))
        })
    }

    /// The rows for the pane under the chat.
    fn pane_items(
        menu: PopupMenu,
        target: &Target,
        facts: &Facts,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let pane = target.pane;
        let ask = |label: &'static str, asked: Asked| {
            target.item(label, move |this, window, cx| {
                this.pane_asked(pane, asked, window, cx);
            })
        };
        let split = |label: &'static str, keys: String, direction: Direction| {
            target.on_click(keyed(label, keys), move |this, window, cx| {
                this.split(direction, window, cx);
            })
        };
        let mut menu = menu
            .separator()
            .item(split(
                "Split Pane Right",
                hint(&SplitRight, cx),
                Direction::Right,
            ))
            .item(split(
                "Split Pane Down",
                hint(&SplitDown, cx),
                Direction::Down,
            ));
        if facts.pane != Pane::Alone {
            let expand = if facts.pane == Pane::Expanded {
                "Collapse Pane"
            } else {
                "Expand Pane"
            };
            menu = menu
                .item(ask("Equalize Panes", Asked::Equalize))
                .item(ask(expand, Asked::Expand));
        }
        let (target_of_ids, session) = (target.clone(), facts.session);
        menu = menu
            .separator()
            .submenu(tr("Copy ID"), window, cx, move |mut menu, _, _| {
                let ids = [
                    ("Copy Session ID", Asked::CopySessionId),
                    ("Copy Terminal ID", Asked::CopyTerminalId),
                    ("Copy Pane ID", Asked::CopyPaneId),
                ];
                for (label, asked) in ids.into_iter().skip(usize::from(!session)) {
                    menu = menu.item(target_of_ids.item(label, move |this, window, cx| {
                        this.pane_asked(pane, asked, window, cx);
                    }));
                }
                menu
            });
        if facts.pane != Pane::Alone {
            let close =
                PopupMenuItem::element(|_, cx| words("Close Pane").text_color(cx.theme().danger));
            menu = menu
                .separator()
                .item(target.on_click(close, move |this, window, cx| {
                    this.request_close(vec![pane], window, cx);
                }));
        }
        menu
    }

    /// Put the picture on the clipboard.
    fn copy_chat_picture(&mut self, picture: &Ready, cx: &mut Context<Self>) {
        let image = match picture {
            Ready::Held(image) => Some(image.as_ref().clone()),
            Ready::File(path) => ImageFormat::from_mime_type(mime_of(path))
                .zip(std::fs::read(path).ok())
                .map(|(format, bytes)| Image::from_bytes(format, bytes)),
        };
        match image {
            Some(image) => {
                cx.write_to_clipboard(ClipboardItem::new_image(&image));
                self.sidebar.report(tr("Image copied").to_owned());
            }
            None => self.sidebar.report(tr("Couldn't copy image").to_owned()),
        }
        cx.notify();
    }

    /// Copy the recent text of the terminal of `pane`, to be pasted into another tool.
    /// Copy the transcript of `pane`, for the menu of its chat or of its terminal.
    pub(in crate::workbench) fn copy_pane_context(&mut self, pane: Id, cx: &mut Context<Self>) {
        let held = self.panes.get(&pane);
        let text = held.map(|held| held.view.read(cx).retained_text());
        let context = text.and_then(|text| orcxide_core::bounded_transcript(&text));
        let said = match &context {
            Some(_) => "Context copied",
            None => "No terminal context to copy",
        };
        if let Some(context) = context {
            cx.write_to_clipboard(ClipboardItem::new_string(context));
        }
        self.sidebar.report(tr(said).to_owned());
        cx.notify();
    }
}

fn mime_of(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => "image/png",
    }
}

/// The chat that the rows of an open menu act on.
#[derive(Clone)]
struct Target {
    workbench: WeakEntity<Workbench>,
    pane: Id,
}

impl Target {
    fn on_click(
        &self,
        item: PopupMenuItem,
        act: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
    ) -> PopupMenuItem {
        let (workbench, pane) = (self.workbench.clone(), self.pane);
        item.on_click(move |_, window, cx| {
            let _ = workbench.update(cx, |this, cx| {
                // The menu of a chat that is gone does nothing.
                if this.chat_in(pane).is_some() {
                    this.chat_pressed(pane, cx);
                    act(this, window, cx);
                }
            });
        })
    }

    fn item(
        &self,
        label: &'static str,
        act: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
    ) -> PopupMenuItem {
        self.on_click(row(label), act)
    }
}

/// The words of a row, named for the tests.
fn words(label: &'static str) -> Div {
    div()
        .debug_selector(move || format!("chat-menu-{label}"))
        .child(tr(label))
}

fn row(label: &'static str) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| words(label))
}

/// A row with its keys at its right.
fn keyed(label: &'static str, keys: String) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        words(label)
            .flex_1()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(keys.clone()),
            )
    })
}

fn rewind_row(reason: Option<&'static str>) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        let row = words("Rewind to here").flex().flex_col();
        row.children(reason.map(|reason| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(reason)
        }))
    })
}

fn copying(label: &'static str, text: String) -> PopupMenuItem {
    row(label).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
    })
}

#[cfg(test)]
mod tests {
    use super::code_at;

    #[test]
    fn the_code_under_a_press_is_the_block_that_holds_it() {
        let text =
            "one `two`\n\n```sh\nmake all\nmake check\n```\n\n- item\n\n  ```\n  nested\n  ```\n";
        let at = |found: &str| text.find(found).expect("found");
        assert_eq!(
            code_at(text, at("check")),
            Some("make all\nmake check".to_owned())
        );
        assert_eq!(code_at(text, at("nested")), Some("nested".to_owned()));
        assert_eq!(code_at(text, at("two")), None);
        assert_eq!(code_at(text, at("item")), None);
    }
}
