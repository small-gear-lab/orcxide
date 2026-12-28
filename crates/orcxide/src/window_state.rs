//! The size of the window, and whether it was maximized or full screen, kept for the next launch.
//!
//! Ported from Orca, `src/main/window/createMainWindow.ts` and
//! `src/main/window/presentation/window-bounds-validation.ts` at ac959917b.
//! Copyright (c) 2026 Lovecast Inc.
//!
//! Wayland has no way for a window to say where it is to be, so there the place is the compositor's; under X11 it
//! is brought back too.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{Bounds, Context, Pixels, Point, Size, Task, Window, WindowBounds, point, px, size};
use serde::{Deserialize, Serialize};

/// Orca's smallest window.
pub const SMALLEST: Size<Pixels> = size(px(600.), px(400.));

/// The size when no display says its own.
const USUAL: Size<Pixels> = size(px(1200.), px(800.));

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Where it was and how large, while neither maximized nor full screen: `x`, `y`, width, height.
    pub bounds: Option<[i16; 4]>,
    pub maximized: bool,
    pub full_screen: bool,
}

pub fn read(file: &Path) -> Kept {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write(file: &Path, kept: Kept) {
    let written = serde_json::to_vec(&kept)
        .map_err(std::io::Error::other)
        .and_then(|bytes| {
            let next = file.with_extension("next");
            file.parent().map_or(Ok(()), fs::create_dir_all)?;
            fs::write(&next, bytes)?;
            fs::rename(&next, file)
        });
    if let Err(error) = written {
        eprintln!("orcxide: {}: {error}", file.display());
    }
}

/// Whether enough of `rect` is on a display for its title bar to be reached.
fn reachable(rect: Bounds<Pixels>, displays: &[Bounds<Pixels>]) -> bool {
    displays.iter().any(|display| {
        let seen = rect.intersect(display).size;
        seen.width >= SMALLEST.width / 2. && seen.height >= SMALLEST.height / 2.
    })
}

/// How the window is opened: as it was left, or else filling the first display, as in Orca.
pub fn opened(kept: Kept, displays: &[Bounds<Pixels>]) -> WindowBounds {
    let usual = displays
        .first()
        .copied()
        .unwrap_or_else(|| Bounds::new(Point::default(), USUAL));
    let bounds = kept.bounds.map_or(usual, |[x, y, width, height]| {
        let of = |length: i16| px(f32::from(length));
        let size = size(of(width), of(height));
        let saved = Bounds::new(point(of(x), of(y)), size);
        if size.width <= SMALLEST.width || size.height <= SMALLEST.height {
            usual
        } else if displays.is_empty() || reachable(saved, displays) {
            saved
        } else {
            // The display it was on is gone.
            Bounds::new(usual.origin, size)
        }
    });
    if kept.full_screen {
        WindowBounds::Fullscreen(bounds)
    } else if kept.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

/// [`opened`] from what `file` keeps, on the displays there are.
pub fn opened_from(file: Option<&Path>, cx: &gpui_kit::App) -> WindowBounds {
    opened_here(file.map_or_default(read), cx)
}

/// [`opened`] on the displays there are.
pub fn opened_here(kept: Kept, cx: &gpui_kit::App) -> WindowBounds {
    let displays: Vec<_> = cx
        .primary_display()
        .into_iter()
        .chain(cx.displays())
        .map(|display| display.visible_bounds())
        .collect();
    opened(kept, &displays)
}

/// What is to be kept once the window is as `now`.
pub fn next(before: Kept, now: WindowBounds) -> Kept {
    match now {
        WindowBounds::Fullscreen(_) => Kept {
            full_screen: true,
            ..before
        },
        WindowBounds::Maximized(_) => Kept {
            maximized: true,
            full_screen: false,
            ..before
        },
        WindowBounds::Windowed(now) => {
            #[expect(clippy::cast_possible_truncation, reason = "whole pixels of a window")]
            let whole = |length: Pixels| f32::from(length).round() as i16;
            // What is left of a window that is being taken down is not remembered.
            let small = now.size.width <= SMALLEST.width || now.size.height <= SMALLEST.height;
            let bounds = [
                whole(now.origin.x),
                whole(now.origin.y),
                whole(now.size.width),
                whole(now.size.height),
            ];
            Kept {
                bounds: if small { before.bounds } else { Some(bounds) },
                maximized: false,
                full_screen: false,
            }
        }
    }
}

#[derive(Default)]
struct Following {
    kept: Kept,
    /// Not yet written.
    unwritten: bool,
    later: Option<Task<()>>,
}

impl Following {
    fn write(&mut self, file: &Path) {
        if std::mem::take(&mut self.unwritten) {
            write(file, self.kept);
        }
    }
}

/// Keep in `file` what the window of `cx` becomes, from what it was opened with.
pub fn follow<T: 'static>(file: PathBuf, window: &mut Window, cx: &Context<T>) {
    let following = Rc::new(RefCell::new(Following {
        kept: read(&file),
        ..Following::default()
    }));
    let file = Rc::new(file);
    let (seen, to) = (following.clone(), file.clone());
    cx.observe_window_bounds(window, move |_, window, cx| {
        let mut state = seen.borrow_mut();
        let kept = next(state.kept, window.window_bounds());
        if kept == state.kept {
            return;
        }
        state.kept = kept;
        state.unwritten = true;
        // A drag of an edge changes the size many times a second.
        let (seen, to) = (seen.clone(), to.clone());
        state.later = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            seen.borrow_mut().write(&to);
        }));
    })
    .detach();
    // Closed or quit before the wait was over.
    let (seen, to) = (following.clone(), file.clone());
    cx.on_release(move |_, _| seen.borrow_mut().write(&to))
        .detach();
    cx.on_app_quit(move |_, _| {
        following.borrow_mut().write(&file);
        std::future::ready(())
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[test]
    fn a_window_comes_back_as_it_was_left() {
        let display = [rect(0., 0., 1920., 1080.)];
        // The first launch fills the display.
        assert_eq!(
            opened(Kept::default(), &display),
            WindowBounds::Windowed(display[0])
        );
        let small = rect(10., 20., 900., 700.);
        let kept = next(Kept::default(), WindowBounds::Windowed(small));
        assert_eq!(kept.bounds, Some([10, 20, 900, 700]));
        assert_eq!(opened(kept, &display), WindowBounds::Windowed(small));
        // Maximizing keeps the size to go back to.
        let kept = next(kept, WindowBounds::Maximized(display[0]));
        assert_eq!(opened(kept, &display), WindowBounds::Maximized(small));
        let kept = next(kept, WindowBounds::Fullscreen(display[0]));
        assert!(kept.maximized);
        assert_eq!(opened(kept, &display), WindowBounds::Fullscreen(small));
        // A sliver is not remembered, and a display that is gone does not strand the window.
        let kept = next(kept, WindowBounds::Windowed(rect(0., 0., 600., 30.)));
        assert_eq!(kept.bounds, Some([10, 20, 900, 700]));
        let away = Kept {
            bounds: Some([5000, 0, 900, 700]),
            ..Kept::default()
        };
        assert_eq!(
            opened(away, &display),
            WindowBounds::Windowed(rect(0., 0., 900., 700.))
        );
    }

    #[test]
    fn what_is_kept_is_read_back() {
        let root =
            std::env::temp_dir().join(format!("orcxide-window-state-{}", std::process::id()));
        let file = root.join("window.json");
        assert_eq!(read(&file), Kept::default());
        let kept = Kept {
            bounds: Some([1, 2, 800, 600]),
            maximized: true,
            full_screen: false,
        };
        write(&file, kept);
        assert_eq!(read(&file), kept);
        let _ = fs::remove_dir_all(&root);
    }
}
