// The settings of the vocabulary of dictation and their wording follow Orca (https://github.com/stablyai/orca),
// commit 219953a35ee6:
//   src/renderer/src/components/settings/voice/VoiceVocabularySetting.tsx
//   src/renderer/src/components/settings/voice/VoiceWordsSettings.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The words that dictation knows: the personal ones, and those of each project.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::OnceLock;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{MOST_TERMS, Term};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// The inputs for a new term and whose terms are shown.
#[derive(Default)]
pub(super) struct Vocabulary {
    fields: Option<[Entity<InputState>; 2]>,
    /// The repository whose terms are shown; the personal ones when none.
    scope: Option<PathBuf>,
    entered: Vec<Subscription>,
}

/// The ordinary words of English that the system has, in lower case; none where there is no list of words.
pub(super) fn common_words() -> &'static HashSet<String> {
    static WORDS: OnceLock<HashSet<String>> = OnceLock::new();
    WORDS.get_or_init(|| {
        // A test reads no file of the machine it runs on.
        let list = (!cfg!(test))
            .then(|| std::fs::read_to_string("/usr/share/dict/words").ok())
            .flatten()
            .unwrap_or_default();
        list.lines()
            .map(str::to_ascii_lowercase)
            .filter(|word| word.bytes().all(|b| b.is_ascii_lowercase()))
            .collect()
    })
}

/// The list as the settings file holds it.
fn written(terms: &[Term]) -> toml_edit::Value {
    let entries = terms.iter().map(|term| {
        let mut entry = toml_edit::InlineTable::new();
        entry.insert("term", term.term.as_str().into());
        if let Some(heard) = &term.heard_as {
            entry.insert("heard_as", heard.as_str().into());
        }
        toml_edit::Value::InlineTable(entry)
    });
    toml_edit::Value::Array(entries.collect())
}

impl Workbench {
    /// Make the inputs of the settings, or let them go.
    pub(super) fn vocabulary_fields(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.dictation.vocabulary.scope.take();
        self.dictation.vocabulary = Vocabulary {
            scope,
            ..Vocabulary::default()
        };
        if !open {
            return;
        }
        let fields = ["Word or phrase", "Heard as (optional)"].map(|placeholder| {
            cx.new(|cx| InputState::new(window, cx).placeholder(tr(placeholder)))
        });
        for field in &fields {
            let entered = cx.subscribe_in(field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_term(window, cx);
                }
            });
            self.dictation.vocabulary.entered.push(entered);
        }
        self.dictation.vocabulary.fields = Some(fields);
    }

    /// The terms of the chosen scope.
    fn scope_terms(&self) -> Vec<Term> {
        let Some(repository) = &self.dictation.vocabulary.scope else {
            return self.dictation.config.dictation_terms.clone();
        };
        self.project_at(repository)
            .map_or_default(|project| project.repository.settings.dictation_terms.clone())
    }

    fn keep_terms(&mut self, terms: Vec<Term>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.dictation.vocabulary.scope.clone() else {
            let value = (!terms.is_empty()).then(|| written(&terms));
            self.put_setting("voice.dictation_terms", value, window, cx);
            return;
        };
        let Some(project) = self.project_at(&repository) else {
            return;
        };
        let name = project.repository.name.clone();
        let mut settings = project.repository.settings.clone();
        settings.dictation_terms = terms;
        let change = Change::Configure {
            repository,
            name,
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, cx| cx.notify());
    }

    fn add_term(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = self.dictation.vocabulary.fields.clone() else {
            return;
        };
        let [term, heard] = fields.each_ref().map(|f| f.read(cx).value().to_string());
        let added = Term::new(&term, &heard);
        let mut terms = self.scope_terms();
        if added.term.is_empty() || terms.len() >= MOST_TERMS || terms.contains(&added) {
            return;
        }
        terms.push(added);
        for field in &fields {
            field.update(cx, |field, cx| field.set_value("", window, cx));
        }
        self.keep_terms(terms, window, cx);
    }

    fn ask_remove_term(&mut self, term: Term, window: &mut Window, cx: &mut Context<Self>) {
        let title = trf("Remove {}?", &[&term.term]);
        let mut lines = Vec::new();
        if let Some(heard) = &term.heard_as {
            lines.push(Line::Item(trf(
                "“{}” is no longer spelled {}.",
                &[heard, &term.term],
            )));
        }
        lines.push(Line::Item(
            tr("Dictation no longer spells this word your way.").to_owned(),
        ));
        let remove = Choice::new("term-remove", "Remove", true, move |this, window, cx| {
            let mut terms = this.scope_terms();
            terms.retain(|one| *one != term);
            this.keep_terms(terms, window, cx);
        });
        let asked = Confirmation::new(title, lines, vec![remove], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// "Vocabulary" in the settings of Voice.
    pub(super) fn vocabulary_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some([term, heard]) = &self.dictation.vocabulary.fields else {
            return Vec::new();
        };
        let muted = cx.theme().muted_foreground;
        let used = self
            .dictation
            .vocabulary
            .scope
            .as_ref()
            .and_then(|repository| self.project_at(repository))
            .map_or_else(
                || tr("Used in every repo.").to_owned(),
                |project| {
                    trf(
                        "Only used while you dictate in {}.",
                        &[&project.repository.name],
                    )
                },
            );
        let block = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(tr("Vocabulary"))
            .child(div().text_color(muted).child(tr(
                "Add names and technical terms. Include common mishearings to improve spelling.",
            )))
            .child(self.scope_chips(cx))
            .child(div().text_color(muted).child(used))
            .children(self.term_rows(cx))
            .child(Self::new_term_row(term, heard, cx));
        vec![block.into_any_element()]
    }

    /// Whose terms are shown: the personal ones, or those of a project.
    fn scope_chips(&self, cx: &Context<Self>) -> Div {
        let scope = self.dictation.vocabulary.scope.clone();
        let chip = |id: String, label: String, of: Option<PathBuf>, cx: &Context<Self>| {
            let button = Button::new(SharedString::from(id.clone()))
                .label(label)
                .small()
                .selected(scope == of)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dictation.vocabulary.scope.clone_from(&of);
                    cx.notify();
                }));
            div().debug_selector(move || id).child(button)
        };
        let personal = self.dictation.config.dictation_terms.len().to_string();
        let scopes = std::iter::once(chip(
            "terms-personal".to_owned(),
            trf("Personal · {}", &[&personal]),
            None,
            cx,
        ))
        .chain(self.picker_projects(None).enumerate().map(|(at, project)| {
            let count = project
                .repository
                .settings
                .dictation_terms
                .len()
                .to_string();
            let label = format!("{} · {count}", project.repository.name);
            let path = project.repository.path.clone();
            chip(format!("terms-project-{at}"), label, Some(path), cx)
        }));
        div().flex().flex_wrap().gap_1().children(scopes)
    }

    fn term_rows(&self, cx: &Context<Self>) -> impl Iterator<Item = Div> {
        let muted = cx.theme().muted_foreground;
        let terms = self.scope_terms();
        terms.into_iter().enumerate().map(move |(at, term)| {
            let said = term
                .heard_as
                .clone()
                .map_or_else(String::new, |heard| format!("{} {heard}", tr("Heard as")));
            let id = format!("term-remove-{at}");
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().child(term.term.clone()))
                .child(div().flex_1().text_color(muted).child(said))
                .child(
                    div()
                        .debug_selector({
                            let id = id.clone();
                            move || id
                        })
                        .child(
                            Button::new(SharedString::from(id))
                                .label(tr("Remove"))
                                .ghost()
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.ask_remove_term(term.clone(), window, cx);
                                })),
                        ),
                )
        })
    }

    fn new_term_row(
        term: &Entity<InputState>,
        heard: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .debug_selector(|| "term-field".to_owned())
                    .child(Input::new(term)),
            )
            .child(
                div()
                    .flex_1()
                    .debug_selector(|| "term-heard-field".to_owned())
                    .child(Input::new(heard)),
            )
            .child(
                div().debug_selector(|| "term-add".to_owned()).child(
                    Button::new("term-add")
                        .label(tr("Add"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_term(window, cx);
                        })),
                ),
            )
    }
}
