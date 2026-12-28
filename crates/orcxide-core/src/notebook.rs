// The cells of a notebook, and editing them in the text of its file without rewriting what was not touched, follow
// Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/notebook/document/ipynb-parse.ts
//   src/renderer/src/components/editor/notebook/document/ipynb-json-edit.ts
//   src/renderer/src/components/editor/notebook/document/ipynb-cell-mutations.ts
//   src/shared/editor/notebooks/new-ipynb-content.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A Jupyter notebook as its cells.
//!
//! Every change is made in the text of the file: what is not changed keeps its
//! bytes, so that saving loses neither cells nor outputs, nor anything that orcxide does not know.

mod json;
mod kernel;
mod outputs;

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use json::{Change, Layout};
pub use kernel::{
    Environment, Environments, Frame, Kernel, VENV_PYTHON, create_venv, describe_python,
    install_ipykernel, python_environments, setup_command, venv_parent,
};
pub use outputs::{LiveOutputs, collapse_carriage_returns, joined, without_ansi};

/// What a new notebook file holds.
pub const NEW_NOTEBOOK: &str = r#"{
 "cells": [
  {
   "cell_type": "code",
   "execution_count": null,
   "id": "cell-1",
   "metadata": {},
   "outputs": [],
   "source": []
  }
 ],
 "metadata": {},
 "nbformat": 4,
 "nbformat_minor": 5
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Code,
    Markdown,
    Raw,
}

impl CellKind {
    pub const ALL: [Self; 3] = [Self::Code, Self::Markdown, Self::Raw];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Markdown => "markdown",
            Self::Raw => "raw",
        }
    }

    fn of(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub id: Option<String>,
    pub kind: CellKind,
    pub source: String,
    pub execution_count: Option<i64>,
    pub outputs: Vec<Value>,
    pub editable: bool,
    pub deletable: bool,
    /// The pictures that a Markdown cell names as `attachment:NAME`.
    pub attachments: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct Notebook {
    text: String,
    /// Which of the elements of `cells` each cell is; an element of an unknown kind is kept and not shown.
    places: Vec<usize>,
    pub cells: Vec<Cell>,
    pub language: String,
    minor: i64,
}

fn cell_of(value: &Value) -> Option<Cell> {
    let kind = CellKind::of(value.get("cell_type")?.as_str()?)?;
    let allowed = |name: &str| value.pointer(name) != Some(&Value::Bool(false));
    Some(Cell {
        id: value.get("id").and_then(Value::as_str).map(str::to_owned),
        kind,
        source: joined(value.get("source")).replace("\r\n", "\n"),
        execution_count: value.get("execution_count").and_then(Value::as_i64),
        outputs: value
            .get("outputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        editable: allowed("/metadata/editable"),
        deletable: allowed("/metadata/deletable"),
        attachments: value.get("attachments").filter(|a| a.is_object()).cloned(),
    })
}

/// The source of a cell as the lines that a notebook keeps.
fn lines(source: &str) -> Value {
    source.split_inclusive('\n').collect::<Vec<_>>().into()
}

impl Notebook {
    /// # Errors
    ///
    /// When the text is no notebook, with why.
    pub fn parse(text: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|error| error.to_string())?;
        if !value.is_object() {
            return Err(crate::words::said(
                "Notebook root must be a JSON object",
                &[],
            ));
        }
        let Some(all) = value.get("cells").and_then(Value::as_array) else {
            return Err(crate::words::said("Notebook is missing a cells array", &[]));
        };
        let (places, cells) = all
            .iter()
            .enumerate()
            .filter_map(|(at, value)| Some((at, cell_of(value)?)))
            .unzip();
        let language = [
            "/metadata/language_info/name",
            "/metadata/kernelspec/language",
        ]
        .iter()
        .find_map(|name| value.pointer(name).and_then(Value::as_str))
        .unwrap_or("python");
        Ok(Self {
            text: text.to_owned(),
            places,
            cells,
            language: language.to_lowercase(),
            minor: value
                .get("nbformat_minor")
                .and_then(Value::as_i64)
                .unwrap_or(0),
        })
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What tells a cell apart while it is moved or others are removed: its id, or else its place.
    #[must_use]
    pub fn key(&self, at: usize) -> String {
        self.cells
            .get(at)
            .and_then(|cell| cell.id.clone())
            .unwrap_or_else(|| format!("#{at}"))
    }

    #[must_use]
    pub fn position(&self, key: &str) -> Option<usize> {
        (0..self.cells.len()).find(|&at| self.key(at) == key)
    }

    /// The text with what `edit` makes of the elements of `cells`, each as its own text.
    fn with_cells(&self, edit: impl FnOnce(&Layout, &mut Vec<String>)) -> String {
        json::edit_array(&self.text, "cells", edit).unwrap_or_else(|| self.text.clone())
    }

    /// The text with these members of one cell changed.
    fn with_cell(&self, at: usize, changes: &[(&str, Change)]) -> String {
        let Some(&place) = self.places.get(at) else {
            return self.text.clone();
        };
        self.with_cells(|layout, cells| {
            if let Some(cell) = cells.get_mut(place)
                && let Some(changed) = json::edit_object(cell, changes, layout, 2)
            {
                *cell = changed;
            }
        })
    }

    #[must_use]
    pub fn set_source(&self, at: usize, source: &str) -> String {
        match self.cells.get(at) {
            Some(cell) if cell.editable && cell.source != source => {
                self.with_cell(at, &[("source", Change::Set(lines(source)))])
            }
            _ => self.text.clone(),
        }
    }

    /// Make a cell of another kind. A cell that is no longer code loses its outputs, as nbformat has none for it.
    #[must_use]
    pub fn set_kind(&self, at: usize, kind: CellKind) -> String {
        match self.cells.get(at) {
            Some(cell) if cell.editable && cell.kind != kind => {
                let mut changes = vec![("cell_type", Change::Set(kind.name().into()))];
                if kind == CellKind::Code {
                    changes.push(("execution_count", Change::Add(Value::Null)));
                    changes.push(("outputs", Change::Add(json!([]))));
                } else {
                    changes.push(("execution_count", Change::Remove));
                    changes.push(("outputs", Change::Remove));
                }
                self.with_cell(at, &changes)
            }
            _ => self.text.clone(),
        }
    }

    fn fresh_id(&self, taken: &mut HashSet<String>) -> String {
        let mut seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        loop {
            let id = format!("{:08x}", seed & 0xffff_ffff);
            if !self.cells.iter().any(|cell| cell.id.as_ref() == Some(&id))
                && taken.insert(id.clone())
            {
                return id;
            }
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        }
    }

    fn new_cell(&self, kind: CellKind) -> Value {
        let mut cell = Map::new();
        cell.insert("cell_type".to_owned(), kind.name().into());
        if kind == CellKind::Code {
            cell.insert("execution_count".to_owned(), Value::Null);
        }
        if self.minor >= 5 {
            let id = self.fresh_id(&mut HashSet::new());
            cell.insert("id".to_owned(), id.into());
        }
        cell.insert("metadata".to_owned(), json!({}));
        if kind == CellKind::Code {
            cell.insert("outputs".to_owned(), json!([]));
        }
        cell.insert("source".to_owned(), json!([]));
        cell.into()
    }

    /// Put an empty cell before the one at `at`, or at the end.
    #[must_use]
    pub fn insert(&self, at: usize, kind: CellKind) -> String {
        let cell = self.new_cell(kind);
        let place = self.places.get(at).copied();
        self.with_cells(|layout, cells| {
            let at = place.unwrap_or(cells.len()).min(cells.len());
            cells.insert(at, layout.format(&cell, 2));
        })
    }

    /// Take a cell away. The last one that is left is replaced by an empty one.
    #[must_use]
    pub fn delete(&self, at: usize) -> String {
        match (self.cells.get(at), self.places.get(at)) {
            (Some(cell), Some(&place)) if cell.deletable => {
                let empty = (self.cells.len() == 1).then(|| self.new_cell(CellKind::Code));
                self.with_cells(|layout, cells| match &empty {
                    Some(empty) => cells[place] = layout.format(empty, 2),
                    None => {
                        cells.remove(place);
                    }
                })
            }
            _ => self.text.clone(),
        }
    }

    /// Swap a cell with the one above it, or below.
    #[must_use]
    pub fn move_cell(&self, at: usize, down: bool) -> String {
        let to = if down {
            at.checked_add(1)
        } else {
            at.checked_sub(1)
        };
        match (self.places.get(at), to.and_then(|to| self.places.get(to))) {
            (Some(&from), Some(&to)) => self.with_cells(|_, cells| cells.swap(from, to)),
            _ => self.text.clone(),
        }
    }

    /// Keep what a run of the code cell at `at` printed.
    #[must_use]
    pub fn set_run(&self, at: usize, outputs: &[Value], count: Option<i64>) -> String {
        if self.cells.get(at).map(|cell| cell.kind) != Some(CellKind::Code) {
            return self.text.clone();
        }
        let stored: Vec<Value> = outputs.iter().map(outputs::stored).collect();
        self.with_cell(
            at,
            &[
                ("execution_count", Change::Set(count.into())),
                ("outputs", Change::Set(stored.into())),
            ],
        )
    }

    #[must_use]
    pub fn clear_outputs(&self) -> String {
        let places: HashSet<usize> = self
            .cells
            .iter()
            .zip(&self.places)
            .filter(|(cell, _)| cell.kind == CellKind::Code)
            .map(|(_, &place)| place)
            .collect();
        let changes = [
            ("execution_count", Change::Set(Value::Null)),
            ("outputs", Change::Set(json!([]))),
        ];
        self.with_cells(|layout, cells| {
            for (place, cell) in cells.iter_mut().enumerate() {
                if places.contains(&place)
                    && let Some(changed) = json::edit_object(cell, &changes, layout, 2)
                {
                    *cell = changed;
                }
            }
        })
    }

    /// Give each cell that has none an id of nbformat 4.5, as Jupyter does when it upgrades a notebook. A run is
    /// kept by the id of its cell, so that moving cells meanwhile cannot put its outputs elsewhere.
    #[must_use]
    pub fn with_ids(&self) -> String {
        let mut taken = HashSet::new();
        let ids: Vec<(usize, String)> = self
            .cells
            .iter()
            .zip(&self.places)
            .filter(|(cell, _)| cell.id.is_none())
            .map(|(_, &place)| (place, self.fresh_id(&mut taken)))
            .collect();
        if ids.is_empty() {
            return self.text.clone();
        }
        let text = self.with_cells(|layout, cells| {
            for (place, id) in &ids {
                let changes = [("id", Change::Set(id.clone().into()))];
                if let Some(changed) = cells
                    .get(*place)
                    .and_then(|cell| json::edit_object(cell, &changes, layout, 2))
                {
                    cells[*place] = changed;
                }
            }
        });
        if self.minor >= 5 {
            return text;
        }
        let minor = [("nbformat_minor", Change::Set(5.into()))];
        json::edit_root(&text, &minor).unwrap_or(text)
    }
}

#[cfg(test)]
mod tests;
