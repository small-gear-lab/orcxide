// The sounds of the notifications (assets/sounds) and their names are those of Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   resources/notification-sounds
//   src/renderer/src/components/notifications/notification-sound-options.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The sound of a notification: that of the desktop, none, one that comes with orcxide or a file of one's own.

use std::io;
use std::path::{Path, PathBuf};

use crate::config::NotificationsConfig;

/// Every choice of `notifications.sound_id`, with the name it is shown by.
pub const CHOICES: &[(&str, &str)] = &[
    ("system", "System Default"),
    ("none", "Silent"),
    ("two-tone", "Two Tone"),
    ("bong", "Bong"),
    ("thump", "Thump"),
    ("blip", "Blip"),
    ("sonar", "Sonar"),
    ("blop", "Blop"),
    ("ding", "Ding"),
    ("clack", "Clack"),
    ("beep", "Beep"),
    ("custom", "Custom file"),
];

macro_rules! built_in {
    ($($name:literal)*) => {
        &[$(($name, include_bytes!(concat!("../assets/sounds/", $name, ".mp3")).as_slice())),*]
    };
}

const BUILT_IN: &[(&str, &[u8])] =
    built_in!("two-tone" "bong" "thump" "blip" "sonar" "blop" "ding" "clack" "beep");

/// The choice that holds: while none was made, a file that is named sounds, and else the desktop's own.
pub fn chosen(settings: &NotificationsConfig) -> &str {
    match settings.sound_id.as_str() {
        "" if settings.sound.is_some() => "custom",
        "" => "system",
        chosen => chosen,
    }
}

/// The file that orcxide plays for a notification, none when the sound is left to the desktop or there is none.
/// The sounds that come with orcxide are written into `directory` for the program that plays them.
pub fn file(settings: &NotificationsConfig, directory: &Path) -> io::Result<Option<PathBuf>> {
    let id = chosen(settings);
    if id == "custom" {
        return Ok(settings.sound.clone());
    }
    let Some((name, bytes)) = BUILT_IN.iter().find(|(name, _)| *name == id) else {
        return Ok(None);
    };
    let file = directory.join(format!("{name}.mp3"));
    if std::fs::metadata(&file).map_or(true, |found| found.len() != bytes.len() as u64) {
        std::fs::create_dir_all(directory)?;
        std::fs::write(&file, bytes)?;
    }
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use super::{BUILT_IN, CHOICES, chosen, file};
    use crate::config::NotificationsConfig;

    #[test]
    fn each_sound_that_is_offered_can_be_played() {
        let directory = std::env::temp_dir().join(format!("orcxide-sounds-{}", std::process::id()));
        let mut settings = NotificationsConfig::default();
        assert_eq!(file(&settings, &directory).expect("system"), None);
        for &(id, _) in CHOICES {
            id.clone_into(&mut settings.sound_id);
            let found = file(&settings, &directory).expect("written");
            let comes = BUILT_IN.iter().any(|(name, _)| *name == id);
            assert_eq!(found.as_ref().is_some_and(|f| f.is_file()), comes, "{id}");
        }
        settings.sound_id.clear();
        settings.sound = Some("/own.oga".into());
        assert_eq!(chosen(&settings), "custom");
        let own = file(&settings, &directory).expect("own");
        assert_eq!(own, Some("/own.oga".into()));
        // The file is kept for later, while another is chosen.
        "system".clone_into(&mut settings.sound_id);
        assert_eq!(chosen(&settings), "system");
        let _ = std::fs::remove_dir_all(&directory);
    }
}
