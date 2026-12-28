use crate::{Frame, Run, Sound, State};
use std::path::Path;

/// No player: every file fails.
#[derive(Debug)]
pub struct Player;

impl Player {
    /// # Errors
    ///
    /// Always.
    pub fn open(_path: &Path, _video: bool, _sound: Sound) -> Result<Self, String> {
        Err("Sound and video are not played on this platform".to_owned())
    }

    pub fn play(&mut self) {}
    pub fn pause(&mut self) {}
    pub fn seek(&mut self, _seconds: f64) {}
    pub fn set_rate(&mut self, _rate: f64) {}
    pub fn set_volume(&self, _volume: f64) {}
    pub fn set_muted(&self, _muted: bool) {}

    pub fn state(&mut self) -> State {
        State {
            run: Run::Failed,
            ..State::default()
        }
    }

    pub fn frame(&self) -> Option<Frame> {
        None
    }
}
