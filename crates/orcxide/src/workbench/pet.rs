// What the pet shows of the agents, its sizes, its setting and its menu follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/pet/pet-agent-state.ts
//   src/renderer/src/components/status-bar/PetStatusSegment.tsx
//   src/shared/pets/pet-types.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pet: a small animal that floats over the window and shows what the agents do. "Mochi" and its drawings are
//! orcxide's own; Orca's bundled pets are not copied.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, AppContext as _, Context, DragMoveEvent, Image,
    ImageFormat, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions,
    Pixels, Point, Render, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window,
    div, img, px,
};

use super::Workbench;
use crate::i18n::{tr, trf};
use crate::status::Status;

/// The least, the most and the usual width and height, in points of the window.
pub(super) const SIZES: (u16, u16, u16) = (60, 360, 180);
/// The sizes the menu offers.
const OFFERED: [u16; 5] = [60, 120, 180, 240, 360];
/// Where it starts: from the right and the bottom of the window.
const HOME: (i32, i32) = (64, 40);
const MAX_BYTES: u64 = 10 * 1024 * 1024;
const KINDS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "svg"];

/// What the agents do, as the pet shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mood {
    Idle,
    /// An agent works.
    Running,
    /// An agent has finished, and nobody has looked yet.
    Review,
    /// An agent asks something.
    Waiting,
}

/// The mood of the states of the tabs, each with whether it has not been looked at.
pub(super) fn mood(tabs: impl Iterator<Item = (Option<Status>, bool)>) -> Mood {
    let (mut working, mut done) = (false, false);
    for (status, unread) in tabs {
        match status {
            Some(Status::Waiting) => return Mood::Waiting,
            Some(Status::Working) => working = true,
            Some(Status::Done | Status::Failed) => done |= unread,
            Some(Status::Running) | None => {}
        }
    }
    if working {
        Mood::Running
    } else if done {
        Mood::Review
    } else {
        Mood::Idle
    }
}

/// Mochi, a dumpling with two leaves on its head.
fn drawing(mood: Mood) -> String {
    let eyes = match mood {
        Mood::Idle => r#"<circle cx="38" cy="58" r="4"/><circle cx="62" cy="58" r="4"/>"#,
        Mood::Running => r#"<circle cx="38" cy="56" r="6"/><circle cx="62" cy="56" r="6"/>"#,
        Mood::Review => {
            r##"<path d="M32 59q6-9 12 0M56 59q6-9 12 0" fill="none" stroke="#3f2a33" stroke-width="3" stroke-linecap="round"/>"##
        }
        Mood::Waiting => r#"<circle cx="40" cy="53" r="5"/><circle cx="64" cy="53" r="5"/>"#,
    };
    let mouth = match mood {
        Mood::Idle => "M45 68q5 4 10 0",
        Mood::Running => "M44 68q6 8 12 0z",
        Mood::Review => "M42 66q8 11 16 0z",
        Mood::Waiting => "M46 70h8",
    };
    let sign = match mood {
        Mood::Idle => "",
        Mood::Running => {
            r##"<path d="M3 52h10M1 63h12M4 74h9" stroke="#8b8f98" stroke-width="3" stroke-linecap="round"/>"##
        }
        Mood::Review => {
            r##"<circle cx="84" cy="22" r="13" fill="#22c55e"/><path d="M78 22l4 4 8-8" fill="none" stroke="#fff" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round"/>"##
        }
        Mood::Waiting => {
            r##"<circle cx="84" cy="22" r="13" fill="#f59e0b"/><path d="M80 18q1-5 5-4t2 6q-3 2-3 4" fill="none" stroke="#fff" stroke-width="3" stroke-linecap="round"/><circle cx="84" cy="29" r="2" fill="#fff"/>"##
        }
    };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400" viewBox="0 0 100 100"><ellipse cx="50" cy="92" rx="28" ry="4" fill="#000" opacity=".18"/><path d="M50 30q-4-16-20-14 2 16 20 14zM50 30q3-13 17-11-2 13-17 11z" fill="#6cbf6a"/><path d="M50 28c22 0 36 22 36 40s-10 24-36 24-36-6-36-24 14-40 36-40z" fill="#f6c9d4" stroke="#b9718a" stroke-width="2.5"/><g fill="#e98fa8" opacity=".7"><ellipse cx="27" cy="67" rx="6" ry="4"/><ellipse cx="73" cy="67" rx="6" ry="4"/></g><g fill="#3f2a33">{eyes}</g><path d="{mouth}" fill="#8a3b55" stroke="#3f2a33" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>{sign}</svg>"##
    )
}

fn drawn(mood: Mood) -> Arc<Image> {
    static DRAWN: LazyLock<[Arc<Image>; 4]> = LazyLock::new(|| {
        [Mood::Idle, Mood::Running, Mood::Review, Mood::Waiting].map(|mood| {
            let bytes = drawing(mood).into_bytes();
            Arc::new(Image::from_bytes(ImageFormat::Svg, bytes))
        })
    });
    Arc::clone(&DRAWN[mood as usize])
}

/// Whether an image of the user can be the pet, or what to tell of why not.
fn fit(file: &Path) -> Result<(), &'static str> {
    let kind = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    if !KINDS.iter().any(|known| known.eq_ignore_ascii_case(kind)) {
        return Err("Pick a PNG, JPEG, GIF, WebP or SVG image.");
    }
    match std::fs::metadata(file) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_BYTES => Ok(()),
        Ok(meta) if meta.is_file() => Err("Image is larger than 10 MB."),
        _ => Err("Could not read the selected file."),
    }
}

/// What is dragged: where the pointer holds the pet, from its left top corner.
#[derive(Clone, Default)]
struct PetDrag(Rc<Cell<Point<Pixels>>>);

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// From the right and the bottom, so that it stays by the same corner; never out of the window.
fn placed(at: (i32, i32), size: f32, window: (f32, f32)) -> (f32, f32) {
    #[allow(clippy::cast_precision_loss)]
    let keep = |from_edge: i32, length: f32| (from_edge as f32).clamp(0., (length - size).max(0.));
    (keep(at.0, window.0), keep(at.1, window.1))
}

impl Workbench {
    fn pet_mood(&self) -> Mood {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        mood(tabs.map(|tab| (tab.status, tab.unread)))
    }

    fn pet_size(&self) -> u16 {
        match self.kept.view.pet_size {
            0 => SIZES.2,
            size => size.clamp(SIZES.0, SIZES.1),
        }
    }

    pub(super) fn pet_overlay(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.prefs.pet || self.kept.view.pet_hidden {
            return None;
        }
        let size = f32::from(self.pet_size());
        let viewport = window.viewport_size();
        let viewport = (f32::from(viewport.width), f32::from(viewport.height));
        let at = self.kept.view.pet_at.unwrap_or(HOME);
        let (right, bottom) = placed(at, size, viewport);
        let mood = self.pet_mood();
        let picture = if self.kept.view.pet_image.is_empty() {
            img(drawn(mood))
        } else {
            img(PathBuf::from(&self.kept.view.pet_image))
        };
        let picture = picture
            .size(px(size))
            .object_fit(gpui_kit::ObjectFit::Contain);
        // It breathes while nothing happens, hops while an agent works and calls while one waits.
        let (beat, height) = match mood {
            Mood::Idle => (2_400, 0.02),
            Mood::Running => (500, 0.08),
            Mood::Review => (1_200, 0.05),
            Mood::Waiting => (800, 0.10),
        };
        let picture = if cx.reduce_motion() {
            picture.into_any_element()
        } else {
            let animation = Animation::new(Duration::from_millis(beat)).repeat();
            div()
                .relative()
                .size(px(size))
                .child(picture)
                .with_animation("pet-moves", animation, move |pet, at| {
                    let lift = (at * std::f32::consts::PI).sin() * height * size;
                    pet.top(px(-lift))
                })
                .into_any_element()
        };
        Some(
            div()
                .id("pet")
                .debug_selector(|| "pet".to_owned())
                .absolute()
                .right(px(right))
                .bottom(px(bottom))
                .size(px(size))
                .cursor_grab()
                .child(picture)
                .on_drag(PetDrag::default(), |held, offset, _, cx| {
                    held.0.set(offset);
                    cx.new(|_| Nothing)
                })
                .on_drag_move(
                    cx.listener(|this, moved: &DragMoveEvent<PetDrag>, window, cx| {
                        let held = moved.drag(cx).0.get();
                        let size = f32::from(this.pet_size());
                        let viewport = window.viewport_size();
                        let corner = moved.event.position - held;
                        let right = f32::from(viewport.width - corner.x) - size;
                        let bottom = f32::from(viewport.height - corner.y) - size;
                        #[allow(clippy::cast_possible_truncation)]
                        let at = (right.max(0.) as i32, bottom.max(0.) as i32);
                        this.arrange_window(|view| view.pet_at = Some(at), cx);
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }

    fn pick_pet(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Upload your own…").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update(cx, |this, cx| this.take_pet(&path, cx));
            }
        })
        .detach();
    }

    pub(super) fn take_pet(&mut self, path: &Path, cx: &mut Context<Self>) {
        match fit(path) {
            Ok(()) => {
                let file = path.to_string_lossy().into_owned();
                self.arrange_window(
                    |view| {
                        view.pet_image = file;
                        view.pet_hidden = false;
                    },
                    cx,
                );
            }
            Err(problem) => self.sidebar.report(tr(problem).to_owned()),
        }
        cx.notify();
    }

    /// The pet's button in the status bar, with its menu; none while the setting is off.
    pub(super) fn pet_segment(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.prefs.pet {
            return None;
        }
        let hidden = self.kept.view.pet_hidden;
        let size = self.pet_size();
        let image = self.kept.view.pet_image.clone();
        let workbench = cx.weak_entity();
        let button = Button::new("status-pet")
            .debug_selector(|| "status-pet".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::Heart)
            .label(tr("Pet"));
        Some(button.dropdown_menu(move |menu, _, _| {
            let arranged = |edit: fn(&mut super::view::View)| {
                let workbench = workbench.clone();
                move |_: &_, _: &mut Window, cx: &mut gpui_kit::App| {
                    // The window may be gone by then.
                    let _ = workbench.update(cx, |this, cx| {
                        this.arrange_window(edit, cx);
                        cx.notify();
                    });
                }
            };
            let shown = if hidden { "Show pet" } else { "Hide pet" };
            let mut menu = menu
                .item(PopupMenuItem::new(tr(shown)).on_click(arranged(|view| {
                    view.pet_hidden = !view.pet_hidden;
                })))
                .separator()
                .label(tr("Size"));
            for offered in OFFERED {
                let said = format!("{offered}{}", tr("px"));
                let workbench = workbench.clone();
                let item = PopupMenuItem::new(said).checked(offered == size);
                menu = menu.item(item.on_click(move |_, _, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.arrange_window(|view| view.pet_size = offered, cx);
                        cx.notify();
                    });
                }));
            }
            let mochi = PopupMenuItem::new("Mochi").checked(image.is_empty());
            let mut menu = menu
                .separator()
                .label(tr("Choose pet"))
                .item(mochi.on_click(arranged(|view| view.pet_image.clear())));
            if let Some(name) = Path::new(&image).file_name() {
                let name = name.to_string_lossy().into_owned();
                menu = menu
                    .item(PopupMenuItem::new(name.clone()).checked(true))
                    // Only the pet is forgotten: the file stays where it is.
                    .item(
                        PopupMenuItem::new(trf("Remove {}", &[&name]))
                            .on_click(arranged(|view| view.pet_image.clear())),
                    );
            }
            let workbench = workbench.clone();
            let own = PopupMenuItem::new(tr("Upload your own…"));
            menu.item(own.on_click(move |_, window, cx| {
                let _ = workbench.update(cx, |_, cx| Self::pick_pet(window, cx));
            }))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Mood, mood, placed};
    use crate::status::Status;

    #[test]
    fn a_question_comes_before_work_and_work_before_what_is_to_be_looked_at() {
        let of = |tabs: &[(Status, bool)]| mood(tabs.iter().map(|&(s, unread)| (Some(s), unread)));
        assert_eq!(of(&[]), Mood::Idle);
        assert_eq!(of(&[(Status::Running, true)]), Mood::Idle);
        assert_eq!(of(&[(Status::Done, false)]), Mood::Idle);
        assert_eq!(of(&[(Status::Done, true)]), Mood::Review);
        assert_eq!(
            of(&[(Status::Done, true), (Status::Working, false)]),
            Mood::Running
        );
        assert_eq!(
            of(&[(Status::Working, false), (Status::Waiting, false)]),
            Mood::Waiting
        );
    }

    #[test]
    fn the_pet_stays_inside_the_window() {
        assert_eq!(placed((64, 40), 180., (1000., 800.)), (64., 40.));
        assert_eq!(placed((5000, -3), 180., (1000., 800.)), (820., 0.));
    }
}
