// The address of a link between documents and how it is shown follow Orca (https://github.com/stablyai/orca), commit
// 482c3f76: src/renderer/src/components/editor/markdown/documents/markdown-doc-links.ts.
// Copyright (c) 2026 Lovecast Inc., MIT license: see licenses/orca-MIT.txt.

//! The links between documents in a Markdown preview and its source: shown as links, followed and completed.

use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::input::{CompletionProvider, EditorState, Rope};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, Position, TextEdit,
};
use markdown::ParseOptions;
use markdown::mdast::Node;
use orcxide_core::doc_links::{Resolution, anchor, completion, is_document, parse, resolve};
use orcxide_core::files;

use super::super::Workbench;
use super::{Look, preview};
use crate::i18n::{tr, trf};
use crate::layout::Id;

/// What the address of a link between documents starts with.
const PREFIX: &str = "#orca-doc-link=";
/// So many documents are offered at most.
const OFFERED: usize = 50;

/// The text of a document with its links between documents written as links of Markdown, and where the two differ.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Linked {
    pub(super) text: String,
    /// The bytes that were replaced, in the source and in `text`.
    changed: Vec<(Range<usize>, Range<usize>)>,
}

impl Linked {
    /// Where `at` of `text` is in the source.
    pub(super) fn back(&self, at: usize) -> usize {
        let before = self.changed.iter().rev().find(|(_, new)| new.start <= at);
        match before {
            Some((old, new)) if at < new.end => old.start,
            Some((old, new)) => old.end + (at - new.end),
            None => at,
        }
    }

    /// Where `at` of the source is in `text`.
    pub(super) fn forward(&self, at: usize) -> usize {
        let before = self.changed.iter().rev().find(|(old, _)| old.start <= at);
        match before {
            Some((old, new)) if at < old.end => new.start,
            Some((old, new)) => new.end + (at - old.end),
            None => at,
        }
    }
}

fn escaped(label: &str) -> String {
    let mut escaped = String::with_capacity(label.len());
    for c in label.chars() {
        if "\\[]*_`<>&~$".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

fn encoded(target: &str) -> String {
    target.bytes().fold(String::new(), |mut encoded, byte| {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
        encoded
    })
}

/// The stretches of the source where nothing is a link between documents: code, formulas and links already.
fn taken(node: &Node, into: &mut Vec<Range<usize>>) {
    match node {
        Node::Link(_)
        | Node::LinkReference(_)
        | Node::Code(_)
        | Node::InlineCode(_)
        | Node::Math(_)
        | Node::InlineMath(_)
        | Node::Html(_)
        | Node::Yaml(_)
        | Node::Definition(_) => {
            if let Some(position) = node.position() {
                into.push(position.start.offset..position.end.offset);
            }
        }
        _ => {
            for child in node.children().into_iter().flatten() {
                taken(child, into);
            }
        }
    }
}

/// Write the links between documents of `source` as links.
pub(super) fn linked(source: &str) -> Linked {
    let mut options = ParseOptions::gfm();
    options.constructs.frontmatter = true;
    options.constructs.math_text = true;
    options.constructs.math_flow = true;
    let mut kept = Vec::new();
    if source.contains("[[")
        && let Ok(tree) = markdown::to_mdast(source, &options)
    {
        taken(&tree, &mut kept);
    }
    let mut linked = Linked::default();
    let (mut done, mut from) = (0, 0);
    while let Some(start) = source.get(from..).and_then(|rest| rest.find("[[")) {
        let start = from + start;
        from = start + 1;
        let ahead = source[start..].split('\n').next().unwrap_or_default();
        let Some(end) = ahead.get(2..).and_then(|rest| rest.find("]]")) else {
            continue;
        };
        let end = start + 2 + end;
        if kept
            .iter()
            .any(|kept| kept.start < end + 2 && start < kept.end)
        {
            continue;
        }
        let Some(link) = parse(&source[start + 2..end]) else {
            continue;
        };
        linked.text.push_str(&source[done..start]);
        let new = linked.text.len();
        let _ = write!(
            linked.text,
            "[{}]({PREFIX}{})",
            escaped(link.label),
            encoded(link.target)
        );
        done = end + 2;
        from = done;
        linked.changed.push((start..done, new..linked.text.len()));
    }
    linked.text.push_str(&source[done..]);
    linked
}

/// The paths of the documents below `root`.
fn documents(root: &Path) -> Vec<String> {
    let mut found = files(root);
    found.retain(|path| is_document(path));
    found
}

/// Offers the documents after `[[`.
struct Offer {
    root: PathBuf,
}

/// Where the name that is being typed after `[[` starts, at the end of `line`.
fn typed(line: &str) -> Option<usize> {
    let start = line.rfind("[[")? + 2;
    (!line[start..].contains([']', '|', '#'])).then_some(start)
}

/// Whether a link is being written at `offset`, where the links are what there is to offer.
pub(in crate::workbench) fn writing_one(text: &Rope, offset: usize) -> bool {
    let before = text.slice(0..offset).to_string();
    typed(before.rsplit('\n').next().unwrap_or_default()).is_some()
}

impl CompletionProvider for Offer {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let before = text.slice(0..offset).to_string();
        let row = before.matches('\n').count();
        let line = before.rsplit('\n').next().unwrap_or_default().to_owned();
        let nothing = || Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        let Some(start) = typed(&line) else {
            return nothing();
        };
        let at = |byte: usize| {
            let column = line[..byte].encode_utf16().count();
            Position::new(
                u32::try_from(row).unwrap_or(u32::MAX),
                u32::try_from(column).unwrap_or(u32::MAX),
            )
        };
        // The editor closes brackets by itself: what it closed goes with the name.
        let end = offset + text.len().saturating_sub(offset).min(2);
        let closed = text.slice(offset..end).to_string();
        let brackets = u32::try_from(closed.chars().take_while(|&c| c == ']').count()).unwrap_or(0);
        let mut last = at(line.len());
        last.character += brackets;
        let range = lsp_types::Range::new(at(start), last);
        let query = line[start..].to_lowercase();
        let root = self.root.clone();
        cx.background_spawn(async move {
            let documents = documents(&root);
            let items = documents
                .iter()
                .filter(|path| path.to_lowercase().contains(&query))
                .take(OFFERED)
                .map(|path| {
                    let target = completion(path, &documents);
                    CompletionItem {
                        label: target.clone(),
                        detail: Some(path.clone()),
                        filter_text: Some(query.clone()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                            range,
                            format!("{target}]]"),
                        ))),
                        ..CompletionItem::default()
                    }
                })
                .collect();
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        !new_text.is_empty() && !new_text.contains('\n')
    }
}

/// Complete the links in the editor of a Markdown file of `root`.
pub(super) fn complete(editor: &Entity<EditorState>, root: PathBuf, cx: &mut App) {
    editor.update(cx, |editor, _| {
        editor.lsp_mut().completion_provider = Some(Rc::new(Offer { root }));
    });
}

impl Workbench {
    /// Go where a link of the preview of the file of the tab `id` leads.
    pub(super) fn follow_link(
        &mut self,
        id: Id,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let here = file.path.clone();
        let directory = here.parent().map_or_default(Path::to_path_buf);
        let root = file.workspace.clone().unwrap_or_else(|| directory.clone());
        let said = if let Some(target) = url.strip_prefix(PREFIX) {
            let target = preview::unescaped(target);
            match resolve(&target, &documents(&root)) {
                Resolution::Found { path, heading } => {
                    self.go_to_document(&root.join(path), heading.as_deref(), window, cx);
                    None
                }
                Resolution::Missing => Some(trf("No document is named “{}”", &[&target])),
                Resolution::Ambiguous(paths) => Some(trf(
                    "Several documents are named “{}”: {}",
                    &[&target, &paths.join(", ")],
                )),
            }
        } else if let Some(heading) = url.strip_prefix('#') {
            self.go_to_document(&here, Some(&preview::unescaped(heading)), window, cx);
            None
        } else if url.contains("://") || url.starts_with("mailto:") {
            cx.open_url(url);
            None
        } else {
            let (path, heading) = url.split_once('#').unwrap_or((url, ""));
            let path = directory.join(preview::unescaped(path));
            if path.is_file() {
                let heading = (!heading.is_empty()).then_some(heading);
                self.go_to_document(&path, heading, window, cx);
                None
            } else {
                Some(tr("Failed to load file preview").to_owned())
            }
        };
        if let Some(said) = said
            && let Some(file) = self.files.iter_mut().find(|file| file.id == id)
        {
            file.said = Some(said.into());
        }
        cx.notify();
    }

    fn go_to_document(
        &mut self,
        path: &Path,
        heading: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view_file(path, window, cx);
        let Some(heading) = heading else {
            return;
        };
        let wanted = anchor(heading);
        let Some(file) = self.files.iter_mut().find(|file| file.path == path) else {
            return;
        };
        if let Some(reading) = &file.reading
            && let Some(at) = reading
                .headings
                .iter()
                .position(|heading| anchor(&heading.title) == wanted)
        {
            file.look = Look::Preview;
            reading.go(at, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{linked, typed};

    #[test]
    fn links_are_written_as_links_and_places_are_kept() {
        let source = "a [[My note|see *it*]] b `[[code]]`\n\n- [ ] [[x]]\n";
        let shown = linked(source);
        assert_eq!(
            shown.text,
            "a [see \\*it\\*](#orca-doc-link=My%20note) b `[[code]]`\n\n- [ ] [x](#orca-doc-link=x)\n"
        );
        let marker = source.find("[ ]").expect("marker");
        let there = shown.text.find("[ ]").expect("marker");
        assert_eq!((shown.back(there), shown.forward(marker)), (marker, there));
        assert_eq!(shown.back(shown.text.len()), source.len());
        assert_eq!(linked("[a](b) [c]").text, "[a](b) [c]");
        assert_eq!(
            (typed("see [[no"), typed("[[a]] "), typed("[[a|")),
            (Some(6), None, None)
        );
    }
}
