//! `playbin` of `GStreamer`, with the pictures taken by an `appsink`.

use crate::{Frame, Run, Sound, State};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::{AppSink, AppSinkCallbacks};
use gstreamer_video::prelude::*;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

/// The newest picture that was not taken yet.
type Shown = Arc<Mutex<Option<Frame>>>;

#[derive(Debug)]
pub struct Player {
    pipeline: gst::Element,
    bus: gst::Bus,
    shown: Shown,
    video: bool,
    /// What it is asked to do, or that it came to the end.
    run: Run,
    failed: bool,
    rate: f64,
    /// The rate still has to be told to the pipeline, which takes it with a seek.
    rate_pending: bool,
    /// Where it was asked to go, until it is there.
    wanted: Option<f64>,
    position: f64,
    duration: Option<f64>,
    size: Option<(u32, u32)>,
}

fn said(error: &impl ToString) -> String {
    error.to_string()
}

/// The picture of a sample, its rows put together.
fn picture(sample: &gst::Sample) -> Option<Frame> {
    let info = gstreamer_video::VideoInfo::from_caps(sample.caps()?).ok()?;
    let buffer = sample.buffer()?;
    let frame = gstreamer_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info).ok()?;
    let (width, height) = (info.width(), info.height());
    let stride = usize::try_from(*frame.plane_stride().first()?).ok()?;
    let row = usize::try_from(width).ok()? * 4;
    let data = frame.plane_data(0).ok()?;
    let mut bgra = Vec::with_capacity(row * usize::try_from(height).ok()?);
    for line in data.chunks(stride).take(usize::try_from(height).ok()?) {
        bgra.extend_from_slice(line.get(..row)?);
    }
    Some(Frame {
        width,
        height,
        bgra,
    })
}

fn keep(shown: &Shown, sample: Result<gst::Sample, gstreamer::glib::BoolError>) {
    if let Some(frame) = sample.ok().as_ref().and_then(picture) {
        *shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(frame);
    }
}

fn video_sink(shown: &Shown) -> gst::Element {
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "BGRA")
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
        .build();
    let (preroll, sample) = (shown.clone(), shown.clone());
    AppSink::builder()
        .caps(&caps)
        .max_buffers(1)
        .drop(true)
        .callbacks(
            AppSinkCallbacks::builder()
                .new_preroll(move |sink| {
                    keep(&preroll, sink.pull_preroll());
                    Ok(gst::FlowSuccess::Ok)
                })
                .new_sample(move |sink| {
                    keep(&sample, sink.pull_sample());
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        )
        .build()
        .upcast()
}

impl Player {
    /// Read the file at `path`, and stand paused at its start.
    ///
    /// # Errors
    ///
    /// When `GStreamer` or a part of it that is needed is not there.
    pub fn open(path: &Path, video: bool, sound: Sound) -> Result<Self, String> {
        gst::init().map_err(|error| said(&error))?;
        let uri = gst::glib::filename_to_uri(path, None).map_err(|error| said(&error))?;
        let pipeline = gst::ElementFactory::make("playbin")
            .property("uri", uri.as_str())
            .build()
            .map_err(|error| said(&error))?;
        let shown = Shown::default();
        if video {
            pipeline.set_property_from_str("flags", "video+audio+soft-volume+deinterlace");
            pipeline.set_property("video-sink", video_sink(&shown));
        } else {
            // The picture of an album is no video.
            pipeline.set_property_from_str("flags", "audio+soft-volume");
        }
        if sound == Sound::Silent {
            let silent = gst::ElementFactory::make("fakesink")
                .property("sync", true)
                .build()
                .map_err(|error| said(&error))?;
            pipeline.set_property("audio-sink", silent);
        }
        // Keeps the pitch at other speeds; without it they are only higher or lower.
        if let Ok(scale) = gst::ElementFactory::make("scaletempo").build() {
            pipeline.set_property("audio-filter", scale);
        }
        let bus = pipeline.bus().ok_or("GStreamer has no bus")?;
        let failed = pipeline.set_state(gst::State::Paused).is_err();
        Ok(Self {
            pipeline,
            bus,
            shown,
            video,
            run: Run::Paused,
            failed,
            rate: 1.0,
            rate_pending: false,
            wanted: None,
            position: 0.0,
            duration: None,
            size: None,
        })
    }

    /// Whether it is done with what it was last told.
    fn settled(&self) -> bool {
        let (result, _, pending) = self.pipeline.state(gst::ClockTime::ZERO);
        result.is_ok()
            && result != Ok(gst::StateChangeSuccess::Async)
            && pending == gst::State::VoidPending
    }

    pub fn play(&mut self) {
        if self.failed {
            return;
        }
        if self.run == Run::Ended {
            self.seek(0.0);
        }
        self.run = Run::Playing;
        self.failed = self.pipeline.set_state(gst::State::Playing).is_err();
    }

    pub fn pause(&mut self) {
        if self.failed || self.run != Run::Playing {
            return;
        }
        self.run = Run::Paused;
        self.failed = self.pipeline.set_state(gst::State::Paused).is_err();
    }

    fn go(&mut self, seconds: f64) {
        let position = gst::ClockTime::from_nseconds(nanoseconds(seconds));
        let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE;
        let moved = self.pipeline.seek(
            self.rate,
            flags,
            gst::SeekType::Set,
            Some(position),
            gst::SeekType::Set,
            gst::ClockTime::NONE,
        );
        if moved.is_ok() {
            self.rate_pending = false;
        }
    }

    pub fn seek(&mut self, seconds: f64) {
        let seconds = self
            .duration
            .map_or_else(|| seconds.max(0.0), |duration| seconds.clamp(0.0, duration));
        self.wanted = Some(seconds);
        self.position = seconds;
        if self.run == Run::Ended {
            self.run = Run::Paused;
        }
        // Before the file is read it is done once it is.
        if self.settled() {
            self.go(seconds);
        } else {
            self.rate_pending = true;
        }
    }

    pub fn set_rate(&mut self, rate: f64) {
        if rate <= 0.0 || (rate - self.rate).abs() < f64::EPSILON {
            return;
        }
        self.rate = rate;
        let at = self.wanted.unwrap_or(self.position);
        self.wanted = Some(at);
        if self.settled() {
            self.go(at);
        } else {
            self.rate_pending = true;
        }
    }

    pub fn set_volume(&self, volume: f64) {
        self.pipeline.set_property("volume", volume.clamp(0.0, 1.0));
    }

    pub fn set_muted(&self, muted: bool) {
        self.pipeline.set_property("mute", muted);
    }

    fn messages(&mut self) {
        while let Some(message) = self.bus.pop() {
            match message.view() {
                gst::MessageView::Error(_) => self.failed = true,
                gst::MessageView::Eos(_) => {
                    self.run = Run::Ended;
                    let _ = self.pipeline.set_state(gst::State::Paused);
                }
                _ => {}
            }
        }
    }

    pub fn state(&mut self) -> State {
        self.messages();
        let settled = !self.failed && self.settled();
        let mut seekable = false;
        if settled {
            if let Some(duration) = self.pipeline.query_duration::<gst::ClockTime>() {
                self.duration = Some(seconds(duration));
            }
            if self.rate_pending {
                let at = self.wanted.unwrap_or(self.position);
                self.go(at);
            } else {
                self.wanted = None;
                if self.run == Run::Ended {
                    self.position = self.duration.unwrap_or(self.position);
                } else if let Some(position) = self.pipeline.query_position::<gst::ClockTime>() {
                    self.position = seconds(position);
                }
            }
            if self.video && self.size.is_none() {
                // A video that shows no picture cannot be decoded here.
                let pads = self
                    .pipeline
                    .emit_by_name::<Option<gst::Pad>>("get-video-pad", &[&0_i32]);
                let caps = pads.and_then(|pad| pad.current_caps());
                self.size = caps
                    .and_then(|caps| gstreamer_video::VideoInfo::from_caps(&caps).ok())
                    .map(|info| (info.width(), info.height()));
                self.failed = self.size.is_none();
            }
        }
        let mut query = gst::query::Seeking::new(gst::Format::Time);
        if settled && self.pipeline.query(&mut query) {
            seekable = query.result().0;
        }
        State {
            position: self.position,
            duration: self.duration,
            run: if self.failed { Run::Failed } else { self.run },
            seekable,
            size: self.size,
            ready: !self.failed && (self.duration.is_some() || settled),
            settling: !self.failed && (!settled || self.rate_pending || self.wanted.is_some()),
        }
    }

    /// The picture to show, when there is a newer one than the one taken before.
    pub fn frame(&self) -> Option<Frame> {
        self.shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

const fn seconds(time: gst::ClockTime) -> f64 {
    std::time::Duration::from_nanos(time.nseconds()).as_secs_f64()
}

fn nanoseconds(seconds: f64) -> u64 {
    u64::try_from(std::time::Duration::from_secs_f64(seconds.max(0.0)).as_nanos())
        .unwrap_or(u64::MAX)
}
