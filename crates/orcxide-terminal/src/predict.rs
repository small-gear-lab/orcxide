// Predictive local echo is ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/shared/terminal/predictive-echo/engine.ts
//   src/shared/terminal/predictive-echo/policy.ts
//   src/shared/terminal/predictive-echo/row-ops.ts
//   src/shared/terminal/predictive-echo/row-reconcile.ts
//   src/shared/terminal/predictive-echo/grid-anchor.ts
//   src/shared/terminal/predictive-echo/epoch-promotion.ts
//   src/shared/terminal/predictive-echo/rtt-gate.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is typed into a terminal on a host is drawn before the host echoes it. Nothing is drawn until the host has
//! echoed one typed character where it was expected, so that a password prompt, which echoes nothing, shows nothing.
//! Whatever does not match what was expected throws the predictions away.
//!
//! Times are milliseconds on a clock of the caller's choosing.

use std::collections::BTreeMap;

use crate::snapshot::Snapshot;

const ENTER_RTT_MS: f64 = 30.0;
const EXIT_RTT_MS: f64 = 20.0;
const GLITCH_MS: f64 = 50.0;
const LOW_SAMPLES_TO_EXIT: u8 = 4;
const MOST_PENDING: usize = 64;
const MOST_VERTICAL_SHIFT: usize = 4;
const MOST_MIDLINE_SHIFT: usize = 128;
const CONTEXT_ROWS: usize = 2;

/// When predictions are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Only over a connection that is slow to echo.
    Auto,
    Always,
}

/// One column of a row. The second column of a wide character has the width 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridCell {
    pub char: char,
    pub width: u8,
    pub dim: bool,
}

const BLANK: GridCell = GridCell {
    char: ' ',
    width: 1,
    dim: false,
};

/// The part of a screen that predictions look at.
#[derive(Debug, Clone, Default)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    /// How many lines there are above the screen.
    pub history: usize,
    /// The view is at the newest line.
    pub pinned: bool,
    /// Row and column; none while the cursor is hidden.
    pub cursor: Option<(usize, usize)>,
    /// The row of the cursor, then the rows above it, as far as there are.
    pub lines: Vec<Vec<GridCell>>,
}

impl Grid {
    /// What predictions look at of a screen of `cols` by `rows`.
    #[must_use]
    pub fn of(snapshot: &Snapshot, cols: usize, rows: usize) -> Self {
        let cursor = snapshot
            .cursor
            .map(|(row, col)| (usize::from(row), usize::from(col)));
        let lines = cursor.map_or_else(Vec::new, |(row, _)| {
            let mut lines = vec![vec![BLANK; cols]; row.min(CONTEXT_ROWS) + 1];
            for cell in &snapshot.cells {
                let Some(above) = row.checked_sub(usize::from(cell.row)) else {
                    continue;
                };
                let column = usize::from(cell.column);
                let Some(line) = lines.get_mut(above).filter(|_| column < cols) else {
                    continue;
                };
                line[column] = GridCell {
                    char: cell.text.chars().next().unwrap_or(' '),
                    width: if cell.wide { 2 } else { 1 },
                    dim: cell.dim,
                };
                if let Some(second) = line.get_mut(column + 1).filter(|_| cell.wide) {
                    second.width = 0;
                }
            }
            lines
        });
        Self {
            cols,
            rows,
            history: snapshot.history,
            pinned: snapshot.offset == 0,
            cursor,
            lines,
        }
    }

    fn valid(&self) -> Option<(usize, usize)> {
        let (row, col) = self.cursor?;
        (self.cols > 0 && col <= self.cols && row < self.rows && !self.lines.is_empty())
            .then_some((row, col))
    }
}

/// Frames of a program's screen, which predictions do not write over.
const fn is_border(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}')
}

/// A faint character at or after the cursor is a suggestion of the program, which typing replaces: it counts as
/// blank.
const fn faint_suggestion(cell: GridCell, col: usize, cursor: usize) -> bool {
    col >= cursor && cell.dim && !is_border(cell.char)
}

fn char_at(line: &[GridCell], col: usize, cursor: usize) -> char {
    let cell = line.get(col).copied().unwrap_or(BLANK);
    if faint_suggestion(cell, col, cursor) {
        ' '
    } else {
        cell.char
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Insert(char),
    Backspace,
    Left,
    Right,
}

/// What a sent key is expected to do; none for a key whose effect is not known.
fn classify(data: &[u8]) -> Option<Kind> {
    match data {
        [byte @ 0x20..=0x7e] => Some(Kind::Insert(char::from(*byte))),
        [0x7f | 0x08] => Some(Kind::Backspace),
        b"\x1b[D" | b"\x1bOD" => Some(Kind::Left),
        b"\x1b[C" | b"\x1bOC" => Some(Kind::Right),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
struct Op {
    epoch: u64,
    kind: Kind,
    at: f64,
}

/// The row of the cursor as it was, and the part of it between the borders around the cursor.
#[derive(Debug, Clone)]
struct Baseline {
    cols: usize,
    rows: usize,
    row: usize,
    cursor: usize,
    chars: Vec<char>,
    widths: Vec<u8>,
    start: usize,
    limit: usize,
    last_text: Option<usize>,
    rightmost_wide: Option<usize>,
}

impl Baseline {
    fn of(grid: &Grid) -> Option<Self> {
        let (row, cursor) = grid.valid()?;
        if grid.cols <= 1 || cursor >= grid.cols {
            return None;
        }
        let line = grid.lines.first()?;
        let chars: Vec<char> = (0..grid.cols)
            .map(|col| char_at(line, col, cursor))
            .collect();
        let widths: Vec<u8> = (0..grid.cols)
            .map(|col| {
                let cell = line.get(col).copied().unwrap_or(BLANK);
                if faint_suggestion(cell, col, cursor) {
                    1
                } else {
                    cell.width
                }
            })
            .collect();
        let border = |col: &usize| is_border(chars[*col]);
        let start = (0..cursor).rev().find(border).map_or(0, |col| col + 1);
        let limit = (cursor..grid.cols).find(border).unwrap_or(grid.cols);
        let last_text = (start..limit).rev().find(|&col| chars[col] != ' ');
        let rightmost_wide = (start..limit).rev().find(|&col| widths[col] != 1);
        Some(Self {
            cols: grid.cols,
            rows: grid.rows,
            row,
            cursor,
            chars,
            widths,
            start,
            limit,
            last_text,
            rightmost_wide,
        })
    }

    const fn same_shape(&self, grid: &Grid) -> bool {
        self.cols == grid.cols && self.rows == grid.rows
    }
}

/// The row as it is expected to become.
#[derive(Debug, Clone)]
struct Sim {
    edits: BTreeMap<usize, char>,
    last_text: Option<usize>,
    cursor: usize,
    dirty_min: usize,
    dirty_max: Option<usize>,
    visited_min: usize,
    visited_max: usize,
}

impl Sim {
    fn new(base: &Baseline) -> Self {
        let cursor = base.cursor.min(base.cols - 1);
        Self {
            edits: BTreeMap::new(),
            last_text: base.last_text,
            cursor: base.cursor,
            dirty_min: base.cols,
            dirty_max: None,
            visited_min: cursor,
            visited_max: cursor,
        }
    }

    fn read(&self, base: &Baseline, col: usize) -> char {
        let edited = self.edits.get(&col).copied();
        edited.unwrap_or_else(|| base.chars[col])
    }

    fn visit(&mut self, col: usize, cols: usize) {
        let col = col.min(cols - 1);
        self.visited_min = self.visited_min.min(col);
        self.visited_max = self.visited_max.max(col);
    }

    fn span_end(&self) -> usize {
        self.visited_max.max(self.dirty_max.unwrap_or(0))
    }

    /// Let go of the blanks at the end, a bounded number of them.
    fn trim_to(&mut self, base: &Baseline, min: usize) -> bool {
        let mut steps = 0;
        while let Some(last) = self.last_text.filter(|&last| last >= min) {
            if self.read(base, last) != ' ' {
                break;
            }
            self.last_text = last.checked_sub(1);
            steps += 1;
            if steps > MOST_MIDLINE_SHIFT {
                return false;
            }
        }
        true
    }

    /// False when the effect cannot be told.
    fn apply(&mut self, base: &Baseline, kind: Kind) -> bool {
        let col = self.cursor;
        let wide = |col: usize| base.widths.get(col).is_none_or(|&width| width != 1);
        match kind {
            Kind::Insert(c) => self.insert(base, c),
            Kind::Backspace => self.backspace(base),
            Kind::Left => {
                if col <= base.start
                    || col >= base.limit
                    || wide(col - 1)
                    || (col < base.cols && wide(col))
                {
                    return false;
                }
                self.cursor = col - 1;
                self.visit(self.cursor, base.cols);
                true
            }
            Kind::Right => {
                if col + 1 >= base.cols || col + 1 >= base.limit || wide(col) || wide(col + 1) {
                    return false;
                }
                self.cursor = col + 1;
                self.visit(self.cursor, base.cols);
                true
            }
        }
    }

    fn insert(&mut self, base: &Baseline, c: char) -> bool {
        let col = self.cursor;
        if col < base.start
            || col + 1 >= base.cols
            || base.widths[col] != 1
            || base.limit <= col + 1
        {
            return false;
        }
        if self.last_text >= Some(col) && !self.trim_to(base, col) {
            return false;
        }
        if let Some(last) = self.last_text.filter(|&last| last >= col) {
            // What follows the cursor moves along.
            let most = if base.limit == base.cols {
                base.cols - 2
            } else {
                base.limit - 1
            };
            if base.rightmost_wide >= Some(col) || last >= most || last - col > MOST_MIDLINE_SHIFT {
                return false;
            }
            for at in (col + 1..=last + 1).rev() {
                let moved = self.read(base, at - 1);
                self.edits.insert(at, moved);
            }
            self.last_text = Some(last + 1);
            self.dirty_max = self.dirty_max.max(Some(last + 1));
        } else if c != ' ' {
            self.last_text = Some(col);
        }
        self.edits.insert(col, c);
        self.cursor = col + 1;
        self.dirty_min = self.dirty_min.min(col);
        self.dirty_max = self.dirty_max.max(Some(col));
        self.visit(self.cursor, base.cols);
        true
    }

    fn backspace(&mut self, base: &Baseline) -> bool {
        let col = self.cursor;
        let Some(target) = col.checked_sub(1) else {
            return false;
        };
        if target < base.start || col >= base.limit || base.widths[target] != 1 {
            return false;
        }
        if self.last_text >= Some(col) && !self.trim_to(base, col) {
            return false;
        }
        if let Some(last) = self.last_text.filter(|&last| last >= col) {
            if base.rightmost_wide >= Some(col) || last - col > MOST_MIDLINE_SHIFT {
                return false;
            }
            for at in target..last {
                let moved = self.read(base, at + 1);
                self.edits.insert(at, moved);
            }
            self.edits.insert(last, ' ');
            self.dirty_max = self.dirty_max.max(Some(last));
            self.last_text = last.checked_sub(1);
        } else {
            self.edits.insert(target, ' ');
            self.dirty_max = self.dirty_max.max(Some(target));
            if self.last_text == Some(target) {
                self.last_text = target.checked_sub(1);
            }
        }
        self.cursor = target;
        self.dirty_min = self.dirty_min.min(target);
        self.visit(target, base.cols);
        true
    }
}

fn simulate(base: &Baseline, ops: &[Op]) -> Option<Sim> {
    let mut sim = Sim::new(base);
    ops.iter().all(|op| sim.apply(base, op.kind)).then_some(sim)
}

/// The rows above the cursor, without their trailing blanks.
fn context_of(grid: &Grid) -> Vec<String> {
    let above = grid.lines.iter().skip(1);
    above
        .map(|line| {
            let text: String = (0..grid.cols)
                .map(|col| char_at(line, col, grid.cols))
                .collect();
            text.trim_end_matches(' ').to_owned()
        })
        .collect()
}

fn same_context(grid: &Grid, expected: &[String]) -> bool {
    grid.valid().is_some() && context_of(grid) == expected
}

/// Where the cursor was left after predictions that all came true, to notice that it has gone elsewhere.
#[derive(Debug, Clone)]
struct Anchor {
    cols: usize,
    rows: usize,
    history: usize,
    cursor: (usize, usize),
    prefix: Vec<char>,
    context: Vec<String>,
}

impl Anchor {
    fn of(grid: &Grid, context: &[String]) -> Option<Self> {
        let cursor = grid.valid()?;
        let line = grid.lines.first()?;
        Some(Self {
            cols: grid.cols,
            rows: grid.rows,
            history: grid.history,
            cursor,
            prefix: (0..cursor.1.min(grid.cols))
                .map(|col| char_at(line, col, cursor.1))
                .collect(),
            context: context.to_vec(),
        })
    }

    fn holds(&self, grid: &Grid) -> bool {
        Self::of(grid, &context_of(grid)).is_some_and(|now| {
            (now.cols, now.rows, now.history, now.cursor)
                == (self.cols, self.rows, self.history, self.cursor)
                && now.prefix == self.prefix
                && now.context == self.context
        })
    }
}

#[derive(Debug, Clone)]
struct Active {
    base: Baseline,
    history: usize,
    sim: Sim,
    context: Vec<String>,
}

impl Active {
    /// The row still reads as when the predictions started.
    fn unchanged(&self, grid: &Grid, cursor: usize, confirmed: Option<&[String]>) -> bool {
        let line = &grid.lines[0];
        cursor == self.base.cursor
            && (0..=self.sim.span_end())
                .all(|col| char_at(line, col, cursor) == self.base.chars[col])
            && confirmed.is_none_or(|context| same_context(grid, context))
    }

    /// Unchanged, and nothing was drawn just after the span that a prediction would write over.
    fn pending_holds(&self, grid: &Grid, confirmed: Option<&[String]>) -> bool {
        let Some((row, cursor)) = grid.valid() else {
            return false;
        };
        if !self.base.same_shape(grid)
            || grid.history != self.history
            || row != self.base.row
            || !self.unchanged(grid, cursor, confirmed)
        {
            return false;
        }
        let end = self.sim.span_end();
        let boundary = (end + 1).max(self.sim.cursor + 1).min(grid.cols - 1);
        (end + 1..=boundary).all(|col| char_at(&grid.lines[0], col, cursor) == self.base.chars[col])
    }
}

/// How many of the first `ops` the row shows as done; 0 when none.
fn matching_ops(base: &Baseline, ops: &[Op], line: &[GridCell], cursor: usize) -> usize {
    let mut sim = Sim::new(base);
    for (at, op) in ops.iter().enumerate() {
        if !sim.apply(base, op.kind) {
            return 0;
        }
        // A prefix that leaves the row as it was cannot be told from no echo at all.
        let nothing =
            sim.cursor == base.cursor && sim.edits.iter().all(|(&col, &c)| base.chars[col] == c);
        if sim.cursor != cursor || nothing {
            continue;
        }
        if (0..=sim.span_end()).all(|col| char_at(line, col, cursor) == sim.read(base, col)) {
            return at + 1;
        }
    }
    0
}

/// Whether one of the characters typed by `ops` stays on the screen and is not a mask: only that shows that typed
/// text is echoed here.
fn shows_typed_text(base: &Baseline, ops: &[Op]) -> bool {
    let mut sim = Sim::new(base);
    let mut typed: Vec<usize> = Vec::new();
    for op in ops {
        let before = sim.cursor;
        if !sim.apply(base, op.kind) {
            return false;
        }
        match op.kind {
            Kind::Insert(c) => {
                for col in &mut typed {
                    *col += usize::from(*col >= before);
                }
                typed.retain(|&col| col < base.limit);
                if !matches!(c, '*' | '#' | ' ') {
                    typed.push(before);
                }
            }
            Kind::Backspace => {
                let gone = before.saturating_sub(1);
                typed.retain(|&col| col != gone);
                for col in &mut typed {
                    *col -= usize::from(*col > gone);
                }
            }
            Kind::Left | Kind::Right => {}
        }
    }
    !typed.is_empty()
}

/// Whether echoes are slow enough to be worth predicting, with hysteresis.
#[derive(Debug, Clone, Default)]
struct Gate {
    smoothed: Option<f64>,
    active: bool,
    low: u8,
}

impl Gate {
    fn record(&mut self, sample: f64) {
        if !(0.0..=3000.0).contains(&sample) {
            return;
        }
        let smoothed = self
            .smoothed
            .map_or(sample, |was| was.mul_add(0.75, sample * 0.25));
        self.smoothed = Some(smoothed);
        if !self.active {
            if smoothed >= ENTER_RTT_MS || sample >= GLITCH_MS {
                self.active = true;
                self.low = 0;
            }
        } else if sample < EXIT_RTT_MS {
            self.low = self.low.saturating_add(1);
            if self.low >= LOW_SAMPLES_TO_EXIT && smoothed < EXIT_RTT_MS {
                self.active = false;
                self.low = 0;
            }
        } else {
            self.low = 0;
        }
    }
}

/// What to draw over the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlay {
    pub row: usize,
    /// The columns that are to read otherwise; a space erases.
    pub cells: Vec<(usize, char)>,
    pub cursor: usize,
}

/// The predictions of one terminal.
#[derive(Debug, Clone)]
pub struct Predictor {
    mode: Mode,
    gate: Gate,
    /// Predictions of an epoch are drawn once one of them came true.
    epoch: u64,
    confirmed_epoch: u64,
    context: Option<Vec<String>>,
    anchor: Option<Anchor>,
    active: Option<Active>,
    pending: Vec<Op>,
    pinned: bool,
}

impl Predictor {
    #[must_use]
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            gate: Gate::default(),
            epoch: 1,
            confirmed_epoch: 0,
            context: None,
            anchor: None,
            active: None,
            pending: Vec::new(),
            pinned: true,
        }
    }

    pub const fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    #[must_use]
    pub const fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// When the oldest prediction is given up.
    #[must_use]
    pub fn deadline(&self) -> Option<f64> {
        let first = self.pending.first()?;
        let smoothed = self.gate.smoothed.unwrap_or(120.0);
        Some(first.at + smoothed.mul_add(2.5, 150.0).round().clamp(500.0, 3000.0))
    }

    /// Forget what was predicted, and that typed text is echoed here.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.active = None;
        self.context = None;
        self.anchor = None;
        self.epoch += 1;
        self.pinned = true;
    }

    const fn confirmed(&self) -> bool {
        self.confirmed_epoch == self.epoch
    }

    fn expected_context(&self) -> Option<&[String]> {
        self.context.as_deref().filter(|_| self.confirmed())
    }

    /// `data` is about to be sent, with the screen as `grid` shows it.
    pub fn typed(&mut self, data: &[u8], grid: &Grid, now: f64) {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            self.reset();
        }
        self.pinned = grid.pinned;
        let kind = classify(data);
        let Some(kind) = kind
            .filter(|_| grid.valid().is_some() && grid.pinned && self.pending.len() < MOST_PENDING)
        else {
            return self.reset();
        };
        if let Some(active) = &self.active {
            if !active.pending_holds(grid, self.expected_context()) {
                return self.reset();
            }
        } else {
            if self.confirmed() && !self.anchor.as_ref().is_some_and(|a| a.holds(grid)) {
                self.reset();
            }
            if matches!(kind, Kind::Left | Kind::Right) && !self.confirmed() {
                return self.reset();
            }
            let Some(base) = Baseline::of(grid) else {
                return self.reset();
            };
            self.active = Some(Active {
                sim: Sim::new(&base),
                history: grid.history,
                context: context_of(grid),
                base,
            });
        }
        let applied = self
            .active
            .as_mut()
            .is_some_and(|active| active.sim.apply(&active.base, kind));
        if !applied {
            return self.reset();
        }
        self.pending.push(Op {
            epoch: self.epoch,
            kind,
            at: now,
        });
    }

    /// The program wrote something: compare it with what was predicted.
    pub fn reconcile(&mut self, grid: &Grid, now: f64) {
        if self.pending.is_empty() {
            return;
        }
        let late = self.deadline().is_some_and(|deadline| now >= deadline);
        let Some(active) = self.active.as_ref().filter(|_| !late) else {
            return self.reset();
        };
        let Some((row, cursor)) = grid.valid() else {
            return self.reset();
        };
        let shift = row.abs_diff(active.base.row);
        let moved = (grid.history + row).abs_diff(active.history + active.base.row);
        if !active.base.same_shape(grid)
            || shift > MOST_VERTICAL_SHIFT
            || moved > MOST_VERTICAL_SHIFT
        {
            return self.reset();
        }
        let same_row = grid.history == active.history && shift == 0;
        // Before the match, so that keys that cancel each other do not confirm themselves on a silent prompt.
        if same_row && active.unchanged(grid, cursor, self.expected_context()) {
            self.pinned = grid.pinned;
            return;
        }
        self.pinned = grid.pinned;
        let matched = matching_ops(&active.base, &self.pending, &grid.lines[0], cursor);
        if matched == 0 {
            return self.reset();
        }
        self.confirm(matched, grid, now);
    }

    fn confirm(&mut self, matched: usize, grid: &Grid, now: f64) {
        let last = self.pending[matched - 1];
        self.gate.record(now - last.at);
        let Some(active) = &self.active else { return };
        if last.epoch > self.confirmed_epoch
            && shows_typed_text(&active.base, &self.pending[..matched])
        {
            if !same_context(grid, &active.context) {
                return self.reset();
            }
            self.confirmed_epoch = last.epoch;
            self.context = Some(active.context.clone());
        } else if self.confirmed()
            && !self
                .context
                .as_deref()
                .is_some_and(|c| same_context(grid, c))
        {
            return self.reset();
        }
        self.pending.drain(..matched);
        if self.pending.is_empty() {
            self.active = None;
            let confirmed = self.confirmed();
            self.anchor = self
                .context
                .as_deref()
                .filter(|_| confirmed)
                .and_then(|context| Anchor::of(grid, context));
            if confirmed && self.anchor.is_none() {
                self.reset();
            }
            return;
        }
        self.anchor = None;
        let next = Baseline::of(grid).and_then(|base| {
            let sim = simulate(&base, &self.pending)?;
            Some((base, sim))
        });
        let Some((base, sim)) = next else {
            return self.reset();
        };
        if let Some(active) = &mut self.active {
            active.base = base;
            active.sim = sim;
            active.history = grid.history;
        }
    }

    /// Give up what has waited too long.
    pub fn expire(&mut self, now: f64) {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            self.reset();
        }
    }

    /// What to draw now.
    #[must_use]
    pub fn overlay(&self) -> Option<Overlay> {
        let active = self.active.as_ref()?;
        let wanted = self.mode == Mode::Always || self.gate.active;
        if !self.pinned || !wanted || !self.confirmed() || self.pending.is_empty() {
            return None;
        }
        let cells: Vec<(usize, char)> = active
            .sim
            .edits
            .iter()
            .filter(|&(&col, &c)| active.base.chars[col] != c)
            .map(|(&col, &c)| (col, c))
            .collect();
        (!cells.is_empty() || active.sim.cursor != active.base.cursor).then_some(Overlay {
            row: active.base.row,
            cells,
            cursor: active.sim.cursor,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{BLANK, Grid, GridCell, Mode, Overlay, Predictor};

    /// A screen of 20 by 4 whose second row, with the cursor, reads `line`.
    fn screen(line: &str, cursor: usize) -> Grid {
        let row = |text: &str| {
            let mut cells = vec![BLANK; 20];
            for (cell, char) in cells.iter_mut().zip(text.chars()) {
                *cell = GridCell { char, ..BLANK };
            }
            cells
        };
        Grid {
            cols: 20,
            rows: 4,
            history: 0,
            pinned: true,
            cursor: Some((1, cursor)),
            lines: vec![row(line), row("welcome")],
        }
    }

    /// Type `a`, and have it echoed after `rtt` milliseconds.
    fn echoed(predictor: &mut Predictor, rtt: f64) {
        predictor.typed(b"a", &screen("$ ", 2), 0.0);
        assert_eq!(predictor.overlay(), None, "nothing before the first echo");
        predictor.reconcile(&screen("$ a", 3), rtt);
        assert!(!predictor.has_pending());
    }

    #[test]
    fn typing_is_drawn_once_an_echo_was_seen() {
        let mut predictor = Predictor::new(Mode::Auto);
        echoed(&mut predictor, 100.0);
        predictor.typed(b"b", &screen("$ a", 3), 200.0);
        predictor.typed(b"c", &screen("$ a", 3), 210.0);
        let expected = Overlay {
            row: 1,
            cells: vec![(3, 'b'), (4, 'c')],
            cursor: 5,
        };
        assert_eq!(predictor.overlay(), Some(expected));
        // One of the two arrived.
        predictor.reconcile(&screen("$ ab", 4), 300.0);
        assert_eq!(predictor.overlay().map(|o| o.cells), Some(vec![(4, 'c')]));
        predictor.typed(b"\x7f", &screen("$ ab", 4), 310.0);
        predictor.typed(b"\x1b[D", &screen("$ ab", 4), 320.0);
        assert_eq!(predictor.overlay().map(|o| o.cursor), Some(3));
    }

    #[test]
    fn a_fast_connection_is_predicted_only_when_always_is_chosen() {
        let mut auto = Predictor::new(Mode::Auto);
        echoed(&mut auto, 5.0);
        auto.typed(b"b", &screen("$ a", 3), 10.0);
        assert_eq!(auto.overlay(), None);
        auto.set_mode(Mode::Always);
        assert!(auto.overlay().is_some());
    }

    #[test]
    fn nothing_is_drawn_where_nothing_is_echoed_or_something_else_comes() {
        let mut predictor = Predictor::new(Mode::Always);
        // A password prompt: the keys change nothing.
        let prompt = screen("Password: ", 10);
        predictor.typed(b"s", &prompt, 0.0);
        predictor.reconcile(&prompt, 100.0);
        predictor.typed(b"3", &prompt, 110.0);
        assert_eq!(predictor.overlay(), None);
        // Given up after a time.
        predictor.expire(5000.0);
        assert!(!predictor.has_pending());

        // Masks do not count as an echo.
        predictor.typed(b"x", &screen("$ ", 2), 6000.0);
        predictor.reconcile(&screen("$ *", 3), 6050.0);
        predictor.typed(b"y", &screen("$ *", 3), 6060.0);
        assert_eq!(predictor.overlay(), None);

        let mut predictor = Predictor::new(Mode::Always);
        echoed(&mut predictor, 100.0);
        predictor.typed(b"b", &screen("$ a", 3), 200.0);
        predictor.reconcile(&screen("$ something else", 16), 250.0);
        assert_eq!(predictor.overlay(), None);
        // A new line must be echoed again before anything is drawn there.
        predictor.typed(b"\r", &screen("$ ", 2), 260.0);
        predictor.typed(b"c", &screen("$ ", 2), 270.0);
        assert_eq!(predictor.overlay(), None);
    }
}
