//! `[editor]`: how the editor and the diffs look and behave. The names and defaults are those of Orca's settings.

use serde::{Deserialize, Serialize};

/// Whether the letters of a font are joined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ligatures {
    /// For the fonts that are known to have them.
    #[default]
    Auto,
    On,
    Off,
}

impl Ligatures {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// How a Markdown file is shown when it is opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkdownView {
    #[default]
    Preview,
    Source,
}

impl MarkdownView {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Source => "source",
        }
    }
}

/// The delays of autosave in milliseconds that Orca takes.
pub const AUTOSAVE_DELAYS: (f64, f64) = (250.0, 10_000.0);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
// The switches of the file are each on or off by themselves.
#[allow(clippy::struct_excessive_bools)]
pub struct EditorConfig {
    /// Of the editor and the diffs; that of the terminal when empty.
    pub font_family: String,
    /// In pixels; that of the terminal when 0.
    pub font_size: f32,
    /// From 100 to 900; the usual one when 0.
    pub font_weight: f32,
    /// The height of a line as a multiple of the size; the usual one when 0.
    pub line_height: f32,
    pub ligatures: Ligatures,
    pub autosave_delay_ms: f32,
    pub minimap: bool,
    /// Who last changed the line of the cursor, beside the editor.
    pub inline_blame: bool,
    /// The same in the status bar.
    pub status_bar_blame: bool,
    /// The diff of one file shows only the lines around its changes; that of all files always does.
    pub collapse_unchanged: bool,
    /// The diff of all files has a tree of them beside it.
    pub diff_file_tree: bool,
    /// Changes of the amount of white space are shown.
    pub diff_whitespace: bool,
    pub markdown_default_view: MarkdownView,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            font_family: String::new(),
            font_size: 0.0,
            font_weight: 0.0,
            line_height: 0.0,
            ligatures: Ligatures::default(),
            autosave_delay_ms: 1000.0,
            minimap: false,
            inline_blame: false,
            status_bar_blame: true,
            collapse_unchanged: false,
            diff_file_tree: false,
            diff_whitespace: false,
            markdown_default_view: MarkdownView::default(),
        }
    }
}
