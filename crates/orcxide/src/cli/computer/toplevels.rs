//! The windows of a desktop that offers the protocols of COSMIC for them: the standard list of toplevels, and
//! COSMIC's own information about each.

use std::sync::OnceLock;
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, QueueHandle, event_created_child};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1 as foreign, ext_foreign_toplevel_list_v1 as list_of,
};

use super::Window;
use super::outputs::{self, Output};

#[allow(clippy::all, clippy::pedantic, clippy::nursery, unused)]
mod protocol {
    use wayland_client;
    use wayland_client::protocol::*;
    use wayland_protocols::ext::foreign_toplevel_list::v1::client::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        use wayland_protocols::ext::foreign_toplevel_list::v1::client::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/cosmic-toplevel-info-unstable-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/cosmic-toplevel-info-unstable-v1.xml");
}

use protocol::{zcosmic_toplevel_handle_v1 as handle_of, zcosmic_toplevel_info_v1 as info_of};

/// What the desktop said about one window.
#[derive(Debug, Default)]
struct Said {
    app: String,
    title: String,
    /// The output it was placed on last, by the number of its global, and its place there.
    place: Option<(u32, [i64; 4])>,
    focused: bool,
    pid: Option<u32>,
    /// Whether COSMIC has said anything about its states, which it does for every window.
    told: bool,
    closed: bool,
}

#[derive(Default)]
struct Asked {
    said: Vec<Said>,
    handles: Vec<foreign::ExtForeignToplevelHandleV1>,
}

/// How often, and how far apart, the details of the windows are waited for before the list is given without them.
const DETAIL_ROUNDS: u32 = 50;
const DETAIL_PAUSE: Duration = Duration::from_millis(10);

/// Whether the states of a window, numbers of 32 bits, include the one of the window that has the keyboard.
fn is_active(states: &[u8]) -> bool {
    let (states, _) = states.as_chunks::<4>();
    states.contains(&2_u32.to_ne_bytes())
}

/// The window in the units of the layout: the place on its output, moved by where that output is.
fn window(said: Said, outputs: &[Output]) -> Window {
    let at = said
        .place
        .map_or([0; 4], |(global, [x, y, width, height])| {
            let (left, top) = outputs
                .iter()
                .find(|output| output.global == global)
                .map_or((0, 0), |output| output.at);
            [x + i64::from(left), y + i64::from(top), width, height]
        });
    Window {
        id: None,
        app: said.app,
        title: said.title,
        at,
        focused: said.focused,
        pid: said.pid,
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Asked {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, u32> for Asked {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<list_of::ExtForeignToplevelListV1, ()> for Asked {
    fn event(
        state: &mut Self,
        _: &list_of::ExtForeignToplevelListV1,
        event: list_of::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let list_of::Event::Toplevel { toplevel } = event {
            state.handles.push(toplevel);
        }
    }

    event_created_child!(Asked, list_of::ExtForeignToplevelListV1, [
        list_of::EVT_TOPLEVEL_OPCODE => (foreign::ExtForeignToplevelHandleV1, OnceLock::new()),
    ]);
}

impl Dispatch<foreign::ExtForeignToplevelHandleV1, OnceLock<usize>> for Asked {
    fn event(
        state: &mut Self,
        _: &foreign::ExtForeignToplevelHandleV1,
        event: foreign::Event,
        index: &OnceLock<usize>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let index = *index.get_or_init(|| {
            state.said.push(Said::default());
            state.said.len() - 1
        });
        match event {
            foreign::Event::Title { title } => state.said[index].title = title,
            foreign::Event::AppId { app_id } => state.said[index].app = app_id,
            foreign::Event::Closed => state.said[index].closed = true,
            _ => {}
        }
    }
}

impl Dispatch<info_of::ZcosmicToplevelInfoV1, ()> for Asked {
    fn event(
        _: &mut Self,
        _: &info_of::ZcosmicToplevelInfoV1,
        _: info_of::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(Asked, info_of::ZcosmicToplevelInfoV1, [
        info_of::EVT_TOPLEVEL_OPCODE => (handle_of::ZcosmicToplevelHandleV1, 0),
    ]);
}

impl Dispatch<handle_of::ZcosmicToplevelHandleV1, usize> for Asked {
    fn event(
        state: &mut Self,
        _: &handle_of::ZcosmicToplevelHandleV1,
        event: handle_of::Event,
        &index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(said) = state.said.get_mut(index) else {
            return;
        };
        match event {
            handle_of::Event::State { state } => {
                said.focused = is_active(&state);
                said.told = true;
            }
            handle_of::Event::Geometry {
                output,
                x,
                y,
                width,
                height,
            } => {
                use wayland_client::Proxy;
                if let Some(&global) = output.data::<u32>() {
                    said.place = Some((global, [x, y, width, height].map(i64::from)));
                }
            }
            handle_of::Event::Pid { pid } => said.pid = Some(pid),
            _ => {}
        }
    }
}

/// The windows of the desktop.
pub fn list() -> Result<Vec<Window>, String> {
    let said = |error: &dyn std::fmt::Display| format!("Wayland: {error}");
    let none = |_| "this desktop gives no list of its windows".to_owned();
    let connection = Connection::connect_to_env().map_err(|error| said(&error))?;
    let (globals, mut queue) =
        registry_queue_init::<Asked>(&connection).map_err(|error| said(&error))?;
    let handle = queue.handle();
    let _list: list_of::ExtForeignToplevelListV1 =
        globals.bind(&handle, 1..=1, ()).map_err(none)?;
    let info: info_of::ZcosmicToplevelInfoV1 = globals.bind(&handle, 2..=4, ()).map_err(none)?;
    for global in globals.contents().clone_list() {
        if global.interface == "wl_output" {
            let _: wl_output::WlOutput =
                globals
                    .registry()
                    .bind(global.name, global.version.min(3), &handle, global.name);
        }
    }
    let mut asked = Asked::default();
    queue.roundtrip(&mut asked).map_err(|error| said(&error))?;
    for (index, toplevel) in asked.handles.iter().enumerate() {
        info.get_cosmic_toplevel(toplevel, &handle, index);
    }
    // COSMIC does not answer the request itself: it sends the details when its event loop next looks over the
    // windows, which can be after the answer to a roundtrip.
    for _ in 0..DETAIL_ROUNDS {
        queue.roundtrip(&mut asked).map_err(|error| said(&error))?;
        if asked.said.iter().all(|window| window.told || window.closed) {
            break;
        }
        std::thread::sleep(DETAIL_PAUSE);
    }
    let outputs = outputs::list()?;
    let open = asked.said.into_iter().filter(|window| !window.closed);
    Ok(open.map(|said| window(said, &outputs)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_placed_by_its_output() {
        let outputs = [Output {
            at: (1920, 0),
            global: 5,
            ..Output::default()
        }];
        let said = Said {
            app: "a".to_owned(),
            place: Some((5, [10, 20, 30, 40])),
            pid: Some(7),
            ..Said::default()
        };
        let placed = window(said, &outputs);
        assert_eq!(placed.at, [1930, 20, 30, 40]);
        assert_eq!(placed.pid, Some(7));
        assert!(is_active(
            &[2_u32.to_ne_bytes(), 0_u32.to_ne_bytes()].concat()
        ));
        assert!(!is_active(&1_u32.to_ne_bytes()));
    }
}
