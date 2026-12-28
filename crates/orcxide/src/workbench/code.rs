//! What the editor knows of the code: completion, hover, problems and definitions, from the language servers that are
//! installed, the words of the file without one, and the places that were left.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use gpui_kit::component::input::{
    CompletionProvider, DefinitionProvider, EditorState, HoverProvider, Rope, RopeExt as _,
};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    GotoDefinitionResponse, Hover, LocationLink, Position, Range, TextEdit,
};
use orcxide_core::{Location, Signature, declares, definitions, references, signature};
use serde_json::{Value, json};

use super::Workbench;
use super::file_view::linked;
use super::places::{Place, Places};
use crate::json_schemas::Schemas;
use crate::lsp::{self, Client};

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(code, [NavigateBack, NavigateForward, GoToSymbol]);
}
pub(super) use keys::{GoToSymbol, NavigateBack, NavigateForward};

/// The most suggestions that are listed.
const MOST: usize = 200;

#[derive(Default)]
pub(super) struct Code {
    /// The servers that run, by their program and the directory they run for. Each goes with its last file.
    servers: HashMap<(&'static str, PathBuf), Weak<Client>>,
    /// The JSON schemas that were downloaded.
    pub(super) schemas: Arc<Schemas>,
    places: HashMap<Option<PathBuf>, Places>,
}

impl Code {
    /// The server for a file that the user opens, started when none runs yet.
    fn client(&mut self, path: &Path, root: &Path) -> Option<(Arc<Client>, &'static str)> {
        let (server, language) = lsp::server_for(path)?;
        let key = (server.program, root.to_path_buf());
        if let Some(client) = self.servers.get(&key).and_then(Weak::upgrade) {
            return Some((client, language));
        }
        // A test starts no program of the machine it runs on.
        if cfg!(test) {
            return None;
        }
        let client = Client::start(&lsp::installed(server.program)?, root)?;
        client.set_schemas(self.schemas.clone());
        self.servers.insert(key, Arc::downgrade(&client));
        Some((client, language))
    }

    /// Stand in for the server of the files like `path` under `root`.
    #[cfg(test)]
    pub(super) fn serve(&mut self, path: &str, root: &Path, client: &Arc<Client>) {
        let (server, _) = lsp::server_for(Path::new(path)).unwrap();
        self.servers
            .insert((server.program, root.to_path_buf()), Arc::downgrade(client));
    }
}

/// The file of an editor, under both of its names.
#[derive(Clone)]
struct Own {
    uri: String,
    path: PathBuf,
}

impl Own {
    /// Whether it is TypeScript or JavaScript, for which Orca shows no problems and nothing on hovering.
    fn script(&self) -> bool {
        lsp::server_for(&self.path)
            .is_some_and(|(server, _)| server.program == "typescript-language-server")
    }
}

/// What the editor of one file asks.
struct Help {
    client: Option<Arc<Client>>,
    own: Own,
    /// The directory in which names are searched without a server.
    root: PathBuf,
    /// The links of the documents, in a Markdown file.
    links: Option<Rc<dyn CompletionProvider>>,
}

/// A file as its server knows it; it is closed there when this goes.
pub(super) struct Document {
    help: Rc<Help>,
    /// How much of what the server found wrong was shown.
    seen: Cell<u64>,
    _moved: Subscription,
}

impl Drop for Document {
    fn drop(&mut self) {
        if let Some(client) = &self.help.client {
            client.close(&self.help.own.uri);
        }
    }
}

impl Document {
    /// Tell the server what was typed, and mark what it has found wrong since.
    pub(super) fn follow(&self, editor: &Entity<EditorState>, cx: &mut App) {
        let Some(client) = &self.help.client else {
            return;
        };
        let text = editor.read(cx).value().to_string();
        client.change(&self.help.own.uri, &text);
        if self.help.own.script() {
            return;
        }
        let Some((seen, wrong)) = client.wrong(&self.help.own.uri, self.seen.get()) else {
            return;
        };
        self.seen.set(seen);
        editor.update(cx, |editor, cx| {
            let rope = editor.text().clone();
            if let Some(marks) = editor.diagnostics_mut() {
                marks.reset(&rope);
                marks.extend(wrong.into_iter().map(|mut problem| {
                    problem.range = in_characters(&text, problem.range);
                    problem
                }));
                cx.notify();
            }
        });
    }
}

fn line_of(text: &str, line: u32) -> &str {
    text.split('\n').nth(line as usize).unwrap_or_default()
}

/// The protocol counts the columns in UTF-16, the editor in characters.
fn in_characters(text: &str, range: Range) -> Range {
    let column = |at: Position| {
        let mut units = 0;
        let characters = line_of(text, at.line)
            .chars()
            .take_while(|c| {
                units += c.len_utf16();
                units <= at.character as usize
            })
            .count();
        Position::new(at.line, u32::try_from(characters).unwrap_or(u32::MAX))
    };
    Range::new(column(range.start), column(range.end))
}

fn in_units(text: &str, at: Position) -> Position {
    let units: usize = line_of(text, at.line)
        .chars()
        .take(at.character as usize)
        .map(char::len_utf16)
        .sum();
    Position::new(at.line, u32::try_from(units).unwrap_or(u32::MAX))
}

fn of_a_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Where the word that ends at `offset` starts.
fn word_start(text: &str, offset: usize) -> usize {
    offset
        - text[..offset]
            .chars()
            .rev()
            .take_while(|&c| of_a_word(c))
            .map(char::len_utf8)
            .sum::<usize>()
}

/// Whether `typed` picks `name`: its letters are there in their order, the first at the start.
fn picks(typed: &str, name: &str) -> bool {
    let mut letters = name.chars().flat_map(char::to_lowercase);
    let mut typed = typed.chars().flat_map(char::to_lowercase);
    let Some(first) = typed.next() else {
        return true;
    };
    letters.next() == Some(first) && typed.all(|wanted| letters.any(|letter| letter == wanted))
}

fn starts(name: &str, typed: &str) -> bool {
    name.to_lowercase().starts_with(&typed.to_lowercase())
}

/// The words of the file that the one before `offset` picks, as Monaco suggests without a language service.
fn words(text: &str, offset: usize) -> Vec<String> {
    let start = word_start(text, offset);
    let typed = &text[start..offset];
    let mut found: Vec<&str> = text
        .split(|c| !of_a_word(c))
        .filter(|word| word.len() > 1 && !word.starts_with(|c: char| c.is_ascii_digit()))
        // Not the one that is being typed.
        .filter(|word| *word != typed && picks(typed, word))
        .collect();
    found.sort_unstable_by_key(|word| (!starts(word, typed), *word));
    found.dedup();
    found.into_iter().take(MOST).map(str::to_owned).collect()
}

fn replacing(mut item: CompletionItem, range: Range, text: String) -> CompletionItem {
    item.text_edit = Some(CompletionTextEdit::Edit(TextEdit::new(range, text)));
    item.insert_text = None;
    // What would be changed elsewhere in the file comes only when asked for, which is not done.
    item.additional_text_edits = None;
    item
}

/// The suggestions of a server, or the words of the file without any, each replacing what it completes.
fn suggestions(
    text: &str,
    offset: usize,
    answer: Option<CompletionResponse>,
) -> Vec<CompletionItem> {
    let rope = Rope::from(text);
    let cursor = rope.offset_to_position(offset);
    let word = rope.offset_to_position(word_start(text, offset));
    let served = match answer {
        Some(CompletionResponse::Array(items)) => items,
        Some(CompletionResponse::List(list)) => list.items,
        None => Vec::new(),
    };
    if served.is_empty() {
        return words(text, offset)
            .into_iter()
            .map(|found| {
                let item = CompletionItem {
                    label: found.clone(),
                    kind: Some(lsp_types::CompletionItemKind::TEXT),
                    ..CompletionItem::default()
                };
                replacing(item, Range::new(word, cursor), found)
            })
            .collect();
    }
    let mut kept: Vec<(bool, String, CompletionItem)> = served
        .into_iter()
        .filter_map(|item| {
            let (start, new) = match &item.text_edit {
                Some(CompletionTextEdit::Edit(edit)) => (Some(edit.range), edit.new_text.clone()),
                Some(CompletionTextEdit::InsertAndReplace(edit)) => {
                    (Some(edit.insert), edit.new_text.clone())
                }
                None => (
                    None,
                    item.insert_text
                        .clone()
                        .unwrap_or_else(|| item.label.clone()),
                ),
            };
            let start = start.map_or(word, |range| in_characters(text, range).start);
            let typed = text
                .get(rope.position_to_offset(&start)..offset)
                .unwrap_or_default();
            let name = item.filter_text.as_ref().unwrap_or(&item.label);
            if !picks(typed, name) {
                return None;
            }
            let later = !starts(name, typed);
            let order = item.sort_text.clone().unwrap_or_else(|| item.label.clone());
            Some((
                later,
                order,
                replacing(item, Range::new(start, cursor), new),
            ))
        })
        .collect();
    kept.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    kept.into_iter()
        .take(MOST)
        .map(|(_, _, item)| item)
        .collect()
}

impl Help {
    /// Ask the server about the place of `offset`, once it answers.
    fn ask(
        &self,
        method: &str,
        text: &str,
        offset: usize,
    ) -> Option<async_channel::Receiver<Value>> {
        let client = self.client.as_ref().filter(|client| client.ready())?;
        client.change(&self.own.uri, text);
        let at = Rope::from(text).offset_to_position(offset);
        let params =
            json!({ "textDocument": { "uri": self.own.uri }, "position": in_units(text, at) });
        Some(client.request(method, &params))
    }
}

async fn answered<T: serde::de::DeserializeOwned>(
    asked: Option<async_channel::Receiver<Value>>,
) -> Option<T> {
    serde_json::from_value(asked?.recv().await.ok()?).ok()
}

impl CompletionProvider for Help {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        context: CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        if let Some(links) = &self.links
            && linked::writing_one(text, offset)
        {
            return links.completions(text, offset, context, window, cx);
        }
        let text = text.to_string();
        let before = text[..offset].chars().next_back();
        let triggered = before.is_some_and(|c| {
            self.client
                .as_ref()
                .is_some_and(|client| client.triggers(&c.to_string()))
        });
        // Nothing is suggested after a space or a sign, which also closes the list of the word before.
        if !triggered && !before.is_some_and(of_a_word) {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        }
        let asked = self.ask("textDocument/completion", &text, offset);
        cx.background_spawn(async move {
            let answer = answered(asked).await;
            Ok(CompletionResponse::Array(suggestions(
                &text, offset, answer,
            )))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        // Not for what is pasted.
        new_text.chars().count() == 1
    }
}

impl HoverProvider for Help {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        if self.own.script() {
            return Task::ready(Ok(None));
        }
        let text = text.to_string();
        let asked = self.ask("textDocument/hover", &text, offset);
        cx.background_spawn(async move {
            Ok(answered::<Option<Hover>>(asked)
                .await
                .flatten()
                .map(|mut hover| {
                    hover.range = hover.range.map(|range| in_characters(&text, range));
                    hover
                }))
        })
    }
}

/// The path that an address of a file names.
pub fn file_of(uri: &str) -> Option<PathBuf> {
    let mut rest = uri.strip_prefix("file://")?.bytes();
    let mut path = Vec::new();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let digits = [rest.next()?, rest.next()?];
            path.push(u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?);
        } else {
            path.push(byte);
        }
    }
    String::from_utf8(path).ok().map(PathBuf::from)
}

/// The places of a definition as the editor takes them.
fn links(found: GotoDefinitionResponse, uri: &str, text: &str) -> Vec<LocationLink> {
    let links = match found {
        GotoDefinitionResponse::Scalar(one) => vec![one],
        GotoDefinitionResponse::Array(several) => several,
        GotoDefinitionResponse::Link(links) => {
            return links
                .into_iter()
                .map(|link| converted(link, uri, text))
                .collect();
        }
    };
    links
        .into_iter()
        .map(|location| {
            let link = LocationLink {
                origin_selection_range: None,
                target_uri: location.uri,
                target_range: location.range,
                target_selection_range: location.range,
            };
            converted(link, uri, text)
        })
        .collect()
}

fn converted(mut link: LocationLink, uri: &str, text: &str) -> LocationLink {
    let target = if link.target_uri.as_str() == uri {
        Some(text.to_owned())
    } else {
        file_of(link.target_uri.as_str()).and_then(|path| std::fs::read_to_string(path).ok())
    };
    if let Some(target) = target {
        link.target_range = in_characters(&target, link.target_range);
        link.target_selection_range = in_characters(&target, link.target_selection_range);
    }
    link.origin_selection_range = link
        .origin_selection_range
        .map(|range| in_characters(text, range));
    link
}

/// The address of the file at `path` as the protocol writes it.
fn address_of(path: &Path) -> Option<lsp_types::Uri> {
    crate::browser::address::address(&path.to_string_lossy())
        .parse()
        .ok()
}

impl Own {
    /// A place that the text of the files gave, as the editor takes it.
    fn link(&self, found: &Location) -> Option<LocationLink> {
        let uri = if found.path == self.path {
            self.uri.parse().ok()?
        } else {
            address_of(&found.path)?
        };
        let start = Position::new(found.line - 1, found.column - 1);
        let end = Position::new(start.line, start.character + found.length);
        let range = Range::new(start, end);
        Some(LocationLink {
            origin_selection_range: None,
            target_uri: uri,
            target_range: range,
            target_selection_range: range,
        })
    }

    /// The place that a link of a server names.
    fn location(&self, uri: &str, range: Range) -> Option<Location> {
        let path = if uri == self.uri {
            self.path.clone()
        } else {
            file_of(uri)?
        };
        let same_line = range.start.line == range.end.line;
        Some(Location {
            path,
            line: range.start.line + 1,
            column: range.start.character + 1,
            length: if same_line {
                range.end.character.saturating_sub(range.start.character)
            } else {
                0
            },
        })
    }
}

impl Help {
    /// Where the name at `offset` is defined: what the server says, and without it what the files say.
    fn defined(&self, text: String, offset: usize, cx: &App) -> Task<Vec<LocationLink>> {
        let asked = self.ask("textDocument/definition", &text, offset);
        let (own, root) = (self.own.clone(), self.root.clone());
        cx.background_spawn(async move {
            let served = answered::<Option<GotoDefinitionResponse>>(asked)
                .await
                .flatten()
                .map(|found| links(found, &own.uri, &text))
                .filter(|found| !found.is_empty());
            served.unwrap_or_else(|| {
                definitions(&root, &own.path, &text, offset)
                    .iter()
                    .filter_map(|found| own.link(found))
                    .collect()
            })
        })
    }
}

impl DefinitionProvider for Help {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let found = self.defined(text.to_string(), offset, cx);
        cx.background_spawn(async move { Ok(found.await) })
    }
}

impl Document {
    /// Where the name at `offset` of `text` is defined.
    pub(super) fn definitions(&self, text: String, offset: usize, cx: &App) -> Task<Vec<Location>> {
        let found = self.help.defined(text, offset, cx);
        let own = self.help.own.clone();
        cx.background_spawn(async move {
            found
                .await
                .iter()
                .filter_map(|link| {
                    own.location(link.target_uri.as_str(), link.target_selection_range)
                })
                .collect()
        })
    }

    /// The places that use the name at `offset` of `text`.
    pub(super) fn references(&self, text: String, offset: usize, cx: &App) -> Task<Vec<Location>> {
        let ready = self.help.client.as_ref().filter(|client| client.ready());
        let asked = ready.map(|client| {
            client.change(&self.help.own.uri, &text);
            let at = Rope::from(text.as_str()).offset_to_position(offset);
            let params = json!({
                "textDocument": { "uri": self.help.own.uri },
                "position": in_units(&text, at),
                "context": { "includeDeclaration": true },
            });
            client.request("textDocument/references", &params)
        });
        let (own, root) = (self.help.own.clone(), self.help.root.clone());
        cx.background_spawn(async move {
            let served: Vec<Location> = answered::<Option<Vec<lsp_types::Location>>>(asked)
                .await
                .flatten()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|found| {
                    let uri = found.uri.as_str();
                    let range = if uri == own.uri {
                        in_characters(&text, found.range)
                    } else {
                        let other = std::fs::read_to_string(file_of(uri)?).ok()?;
                        in_characters(&other, found.range)
                    };
                    own.location(uri, range)
                })
                .collect();
            if served.is_empty() {
                references(&root, &own.path, &text, offset)
            } else {
                served
            }
        })
    }

    /// How the function that is being called at `offset` of `text` is declared.
    pub(super) fn signature(
        &self,
        text: String,
        offset: usize,
        cx: &App,
    ) -> Task<Option<Signature>> {
        let asked = self.help.ask("textDocument/signatureHelp", &text, offset);
        let (path, root) = (self.help.own.path.clone(), self.help.root.clone());
        cx.background_spawn(async move {
            match asked {
                // A server that answers is believed, also when it says that there is no call.
                Some(asked) => answered::<Option<lsp_types::SignatureHelp>>(Some(asked))
                    .await
                    .flatten()
                    .and_then(of_server),
                None => signature(&root, &path, &text, offset),
            }
        })
    }

    /// Whether the name at `offset` of `text` stands where it is declared.
    pub(super) fn declares(&self, text: &str, offset: usize) -> bool {
        declares(&self.help.own.path, text, offset)
    }
}

/// The signature that a server says is meant, with its parameters as parts of the label.
fn of_server(help: lsp_types::SignatureHelp) -> Option<Signature> {
    let chosen = help.active_signature.unwrap_or(0) as usize;
    let signature = help.signatures.into_iter().nth(chosen)?;
    let label = signature.label;
    // The protocol counts the offsets in UTF-16.
    let byte = |units: u32| {
        let mut counted = 0;
        label
            .char_indices()
            .find(|(_, c)| {
                let here = counted >= units as usize;
                counted += c.len_utf16();
                here
            })
            .map_or(label.len(), |(at, _)| at)
    };
    let mut from = 0;
    let parameters = signature
        .parameters
        .unwrap_or_default()
        .into_iter()
        .map(|parameter| match parameter.label {
            lsp_types::ParameterLabel::Simple(name) => {
                let at = label[from..].find(&name).map_or(0, |at| from + at);
                let end = (at + name.len()).min(label.len());
                from = end;
                at..end
            }
            lsp_types::ParameterLabel::LabelOffsets([start, end]) => byte(start)..byte(end),
        })
        .collect();
    let active = signature.active_parameter.or(help.active_parameter);
    Some(Signature {
        parameters,
        active: active.unwrap_or(0) as usize,
        label,
    })
}

impl Workbench {
    /// Give the editor of the file at `path` its help, and watch where its cursor goes.
    pub(super) fn attend(
        &mut self,
        path: &Path,
        editor: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Document {
        let root = self
            .workspace()
            .path
            .clone()
            .or_else(|| path.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let uri = crate::browser::address::address(&path.to_string_lossy());
        let large = super::file_view::is_large(editor.read(cx).text().len());
        // A server would be told all of a large file at every change.
        let server = (!large).then(|| self.code.client(path, &root)).flatten();
        if let Some((client, language)) = &server {
            let text = editor.read(cx).value();
            client.open(&uri, language, &text);
            if language.starts_with("json") {
                self.associate_schema(client.clone(), uri.clone(), path.to_path_buf(), &text, cx);
            }
        }
        // What the editor of a Markdown file offers already, which this must not replace.
        let links = editor.update(cx, |editor, _| editor.lsp_mut().completion_provider.clone());
        let help = Rc::new(Help {
            client: server.map(|(client, _)| client),
            own: Own {
                uri,
                path: path.to_path_buf(),
            },
            root,
            links,
        });
        let workbench = cx.weak_entity();
        let own = help.own.uri.clone();
        editor.update(cx, |editor, _| {
            let lsp = editor.lsp_mut();
            // Words are suggested and shown from a copy of all of the text, at every letter.
            if !large {
                lsp.completion_provider = Some(help.clone());
                lsp.hover_provider = Some(help.clone());
            }
            lsp.definition_provider = Some(help.clone());
            lsp.show_document = Some(Rc::new(move |shown, window, cx| {
                let Some(path) = file_of(shown.uri.as_str()).filter(|_| shown.uri.as_str() != own)
                else {
                    return false;
                };
                let at = shown.selection.map_or_default(|range| range.start);
                let workbench = workbench.clone();
                // The editor that asks is being changed now.
                window.defer(cx, move |window, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.view_file_at(
                            &path,
                            Some(at.line + 1),
                            Some(at.character + 1),
                            window,
                            cx,
                        );
                    });
                });
                true
            }));
        });
        Document {
            help,
            seen: Cell::new(0),
            _moved: cx.observe_in(editor, window, |this, _, window, cx| this.moved(window, cx)),
        }
    }

    /// Tell the JSON server the schema that the catalog has for the name of a file.
    fn associate_schema(
        &self,
        client: Arc<Client>,
        uri: String,
        path: PathBuf,
        text: &str,
        cx: &Context<Self>,
    ) {
        let schemas = self.code.schemas.clone();
        let value: Option<Value> = serde_json::from_str(text).ok();
        cx.background_spawn(async move {
            if let Some(schema) = schemas.of_catalog(&path, value.as_ref()) {
                client.associate(&uri, &schema);
            }
        })
        .detach();
    }

    /// Where the cursor of the file that is shown is.
    fn code_place(&self, cx: &App) -> Option<Place> {
        let (path, line, column) = self.cursor_in_file(cx)?;
        Some(Place { path, line, column })
    }

    pub(super) fn note_place(&mut self, cx: &App) {
        if let Some(place) = self.code_place(cx) {
            let workspace = self.workspace().path.clone();
            self.code
                .places
                .entry(workspace)
                .or_default()
                .record(&place);
        }
    }

    /// Go to the place that was left before this one, or with `forward` to the one that was come back from.
    pub(super) fn navigate(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.code_place(cx);
        let workspace = self.workspace().path.clone();
        let places = self.code.places.entry(workspace).or_default();
        let target = if forward {
            places.forward(here)
        } else {
            places.back(here)
        };
        if let Some(place) = target {
            self.view_file_at(
                &place.path,
                Some(place.line),
                Some(place.column),
                window,
                cx,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use lsp_types::{CompletionItem, CompletionResponse, CompletionTextEdit, Position, Range};

    use super::{file_of, in_characters, in_units, suggestions, words};

    #[test]
    fn words_of_the_file_complete_the_one_that_is_typed() {
        let text = "let counter = count_all(); co";
        assert_eq!(words(text, text.len()), ["count_all", "counter"]);
        assert_eq!(words("alpha beta al", 13), ["alpha"]);
        assert_eq!(words("a_long_name aln", 15), ["a_long_name"]);
    }

    #[test]
    fn what_a_server_suggests_replaces_the_word_and_is_picked_by_it() {
        let item = |label: &str| CompletionItem {
            label: label.to_owned(),
            ..CompletionItem::default()
        };
        let text = "😀 x.to";
        let found = suggestions(
            text,
            text.len(),
            Some(CompletionResponse::Array(vec![
                item("length"),
                item("toString"),
            ])),
        );
        assert_eq!(found.len(), 1);
        let Some(CompletionTextEdit::Edit(edit)) = &found[0].text_edit else {
            panic!("no edit");
        };
        assert_eq!(
            edit.range,
            Range::new(Position::new(0, 4), Position::new(0, 6))
        );
        assert_eq!(edit.new_text, "toString");
    }

    #[test]
    fn columns_and_paths_are_converted() {
        let text = "a\n😀b";
        let range = Range::new(Position::new(1, 2), Position::new(1, 3));
        assert_eq!(
            in_characters(text, range),
            Range::new(Position::new(1, 1), Position::new(1, 2))
        );
        assert_eq!(in_units(text, Position::new(1, 1)), Position::new(1, 2));
        assert_eq!(file_of("file:///a%20b/c.ts"), Some("/a b/c.ts".into()));
    }
}
