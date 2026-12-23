//! Where the outputs are, as the compositor says over Wayland, and how a position in a picture of the screen becomes a
//! position on one of them.

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};

/// An output in the layout of the desktop.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Output {
    /// Left and top in the layout.
    pub at: (i32, i32),
    /// Width and height in the layout, as the output is turned.
    pub size: (i32, i32),
    /// Width and height of its mode, before it is turned.
    pub mode: (i32, i32),
    pub turned: bool,
    /// The number of its global, which is the same for every client.
    pub global: u32,
}

impl Output {
    /// Pixels for one unit of the layout.
    fn scale(self) -> f64 {
        let across = if self.turned {
            self.mode.1
        } else {
            self.mode.0
        };
        if across > 0 && self.size.0 > 0 {
            f64::from(across) / f64::from(self.size.0)
        } else {
            1.0
        }
    }
}

/// A stream of a screen cast: one output, in the units that pointer positions are given in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stream {
    pub node: u32,
    pub position: Option<(i32, i32)>,
    pub size: (i32, i32),
}

/// Pixels of the picture of the whole desktop for one unit of the layout. One output is pictured with its own
/// pixels. Of several, COSMIC makes a picture in units of the layout, and others scale all of it by the largest.
pub fn picture_scale(outputs: &[Output], cosmic: bool) -> f64 {
    match outputs {
        [only] => only.scale(),
        _ if cosmic => 1.0,
        _ => outputs.iter().map(|o| o.scale()).fold(1.0, f64::max),
    }
}

/// The stream, and the position in it, of the point `x`, `y` of the picture.
pub fn locate(
    (x, y): (u16, u16),
    outputs: &[Output],
    streams: &[Stream],
    cosmic: bool,
) -> Result<(u32, f64, f64), String> {
    let scale = picture_scale(outputs, cosmic);
    let left = outputs.iter().map(|o| o.at.0).min().unwrap_or(0);
    let top = outputs.iter().map(|o| o.at.1).min().unwrap_or(0);
    let point = (
        f64::from(left) + f64::from(x) / scale,
        f64::from(top) + f64::from(y) / scale,
    );
    let inside = |from: i32, length: i32, at: f64| {
        at >= f64::from(from) && at < f64::from(from) + f64::from(length)
    };
    let output = outputs
        .iter()
        .find(|o| inside(o.at.0, o.size.0, point.0) && inside(o.at.1, o.size.1, point.1))
        .ok_or_else(|| format!("{x},{y} is on no screen"))?;
    let stream = match streams {
        [only] if outputs.len() == 1 => only,
        _ => streams
            .iter()
            .find(|s| s.position == Some(output.at))
            .ok_or("the screen at that place is not shared with orcxide")?,
    };
    // A desktop may give the size of a turned output as it was before it was turned.
    let (mut width, mut height) = stream.size;
    if (width > height) != (output.size.0 > output.size.1) {
        std::mem::swap(&mut width, &mut height);
    }
    let along = |point: f64, from: i32, length: i32, pixels: i32| {
        (point - f64::from(from)) * f64::from(pixels) / f64::from(length)
    };
    Ok((
        stream.node,
        along(point.0, output.at.0, output.size.0, width),
        along(point.1, output.at.1, output.size.1, height),
    ))
}

#[derive(Default)]
struct Asked {
    outputs: Vec<Output>,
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

impl Dispatch<wl_output::WlOutput, usize> for Asked {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        &index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) => {
                state.outputs[index].mode = (width, height);
            }
            wl_output::Event::Geometry {
                transform: WEnum::Value(transform),
                ..
            } => {
                use wl_output::Transform;
                state.outputs[index].turned = matches!(
                    transform,
                    Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for Asked {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        &index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => state.outputs[index].at = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                state.outputs[index].size = (width, height);
            }
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(Asked: zxdg_output_manager_v1::ZxdgOutputManagerV1);

/// The outputs of the desktop.
pub fn list() -> Result<Vec<Output>, String> {
    let said = |error: &dyn std::fmt::Display| format!("Wayland: {error}");
    let connection = Connection::connect_to_env().map_err(|error| said(&error))?;
    let (globals, mut queue) =
        registry_queue_init::<Asked>(&connection).map_err(|error| said(&error))?;
    let handle = queue.handle();
    let manager: zxdg_output_manager_v1::ZxdgOutputManagerV1 = globals
        .bind(&handle, 1..=3, ())
        .map_err(|error| said(&error))?;
    let mut asked = Asked::default();
    let registry = globals.registry();
    for global in globals.contents().clone_list() {
        if global.interface == "wl_output" {
            let index = asked.outputs.len();
            asked.outputs.push(Output {
                global: global.name,
                ..Output::default()
            });
            let output: wl_output::WlOutput =
                registry.bind(global.name, global.version.min(3), &handle, index);
            manager.get_xdg_output(&output, &handle, index);
        }
    }
    queue.roundtrip(&mut asked).map_err(|error| said(&error))?;
    asked.outputs.retain(|o| o.size.0 > 0 && o.size.1 > 0);
    Ok(asked.outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(at: (i32, i32), size: (i32, i32), mode: (i32, i32), turned: bool) -> Output {
        Output {
            at,
            size,
            mode,
            turned,
            global: 0,
        }
    }

    fn stream(node: u32, position: (i32, i32), size: (i32, i32)) -> Stream {
        Stream {
            node,
            position: Some(position),
            size,
        }
    }

    #[test]
    fn a_point_of_one_scaled_output_is_found_in_either_unit_of_its_stream() {
        let outputs = [output((0, 0), (1280, 720), (2560, 1440), false)];
        // In pixels, as COSMIC gives a stream, and in units of the layout, as the portal describes it.
        for (size, at) in [((2560, 1440), (200.0, 100.0)), ((1280, 720), (100.0, 50.0))] {
            let found = locate((200, 100), &outputs, &[stream(7, (0, 0), size)], true);
            assert_eq!(found, Ok((7, at.0, at.1)));
        }
    }

    #[test]
    fn a_point_is_on_the_right_one_of_two_outputs() {
        let outputs = [
            output((0, 0), (1920, 1080), (1920, 1080), false),
            output((1920, 0), (1080, 1920), (1920, 1080), true),
        ];
        // The second stream has its size as before the turn.
        let streams = [
            stream(1, (0, 0), (1920, 1080)),
            stream(2, (1920, 0), (1920, 1080)),
        ];
        assert_eq!(
            locate((2020, 1500), &outputs, &streams, true),
            Ok((2, 100.0, 1500.0))
        );
        assert_eq!(
            locate((10, 20), &outputs, &streams, true),
            Ok((1, 10.0, 20.0))
        );
        assert!(locate((10, 1500), &outputs, &streams, true).is_err());
    }

    #[test]
    fn a_picture_of_several_outputs_is_scaled_by_the_largest_but_on_cosmic() {
        let outputs = [
            output((0, 0), (1000, 500), (2000, 1000), false),
            output((1000, 0), (1000, 500), (1000, 500), false),
        ];
        assert!((picture_scale(&outputs, false) - 2.0).abs() < f64::EPSILON);
        assert!((picture_scale(&outputs, true) - 1.0).abs() < f64::EPSILON);
    }
}
