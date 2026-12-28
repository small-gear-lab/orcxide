// Predictive local echo in a pane is ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/renderer/src/components/terminal-pane/pty-connection/predictive-echo/pane-predictive-echo-controller.ts
//   src/renderer/src/components/terminal-pane/pty-connection/predictive-echo/predictive-echo-overlay-style.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is typed into a terminal on a host is shown before the host echoes it, where that is chosen.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui_kit::{Context, Task};
use orcxide_terminal::{Cell, EchoMode, Grid, Palette, Predictor, Session, Snapshot};

use super::{TerminalView, look};
use crate::config::{PredictiveEcho, PredictiveEchoStyle};

/// The predictions of a pane.
pub(super) struct Echo {
    /// Whatever else is sent to the terminal throws the predictions away, also where the view is only read.
    predictor: RefCell<Predictor>,
    clock: Instant,
    /// Gives up what was not echoed in time.
    expiry: Option<Task<()>>,
}

impl Echo {
    pub(super) fn new() -> Self {
        Self {
            predictor: RefCell::new(Predictor::new(EchoMode::Auto)),
            clock: Instant::now(),
            expiry: None,
        }
    }

    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64() * 1000.0
    }

    /// Something else than typing was sent.
    pub(super) fn reset(&self) {
        self.predictor.borrow_mut().reset();
    }

    /// Change `snapshot` to read as predicted.
    pub(super) fn draw(
        &self,
        snapshot: &mut Snapshot,
        palette: &Palette,
        style: PredictiveEchoStyle,
    ) {
        let Some(overlay) = self.predictor.borrow().overlay() else {
            return;
        };
        let (Ok(row), Ok(cursor)) = (u16::try_from(overlay.row), u16::try_from(overlay.cursor))
        else {
            return;
        };
        let background = palette.background();
        let foreground = match style {
            PredictiveEchoStyle::Dim => look::mix(background, palette.foreground(), 0.55),
            PredictiveEchoStyle::Underline | PredictiveEchoStyle::None => palette.foreground(),
        };
        for (column, predicted) in overlay.cells {
            let Ok(column) = u16::try_from(column) else {
                continue;
            };
            snapshot
                .cells
                .retain(|cell| (cell.row, cell.column) != (row, column));
            if predicted != ' ' {
                snapshot.cells.push(Cell {
                    row,
                    column,
                    text: predicted.to_string(),
                    wide: false,
                    foreground,
                    background,
                    bold: false,
                    dim: false,
                    italic: false,
                    underline: style == PredictiveEchoStyle::Underline,
                    strikeout: false,
                    selected: false,
                    found: None,
                });
            }
        }
        snapshot.cells.sort_by_key(|cell| (cell.row, cell.column));
        snapshot.cursor = Some((row, cursor));
    }
}

fn grid(session: &Session) -> Grid {
    let size = session.size();
    Grid::of(
        &session.snapshot(),
        usize::from(size.columns),
        usize::from(size.rows),
    )
}

impl TerminalView {
    /// The session to predict for: one on a host, where that is chosen and no program draws the whole screen.
    fn predicted_session(&self) -> Option<(&Session, EchoMode)> {
        let mode = match self.settings.predictive_echo {
            PredictiveEcho::Off => return None,
            PredictiveEcho::Auto => EchoMode::Auto,
            PredictiveEcho::Always => EchoMode::Always,
        };
        self.host.as_ref()?;
        let session = self.session.as_ref()?;
        (!session.alternate_screen()).then_some((session, mode))
    }

    /// `keys`, which were typed, are about to be sent.
    pub(super) fn predict(&mut self, keys: &[u8], cx: &Context<Self>) {
        let now = self.echo.now();
        let Some((session, mode)) = self.predicted_session() else {
            return self.echo.reset();
        };
        let grid = grid(session);
        let predictor = self.echo.predictor.get_mut();
        predictor.set_mode(mode);
        predictor.typed(keys, &grid, now);
        self.await_echo(cx);
    }

    /// The program wrote something.
    pub(super) fn echo_heard(&mut self, cx: &Context<Self>) {
        if !self.echo.predictor.borrow().has_pending() {
            return;
        }
        let now = self.echo.now();
        let Some((session, _)) = self.predicted_session() else {
            return self.echo.reset();
        };
        let grid = grid(session);
        self.echo.predictor.get_mut().reconcile(&grid, now);
        self.await_echo(cx);
    }

    fn await_echo(&mut self, cx: &Context<Self>) {
        let now = self.echo.now();
        let deadline = self.echo.predictor.get_mut().deadline();
        self.echo.expiry = deadline.map(|deadline| {
            let wait = Duration::from_secs_f64((deadline - now).max(1.0) / 1000.0);
            cx.spawn(async move |view, cx| {
                cx.background_executor().timer(wait).await;
                let _ = view.update(cx, |view, cx| {
                    let now = view.echo.now();
                    view.echo.predictor.get_mut().expire(now);
                    view.await_echo(cx);
                    cx.notify();
                });
            })
        });
    }
}
