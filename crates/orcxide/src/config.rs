//! The settings of the user: `$XDG_CONFIG_HOME/orcxide/config.toml`.

use std::io;
use std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font: FontConfig,
}

/// The font of the terminal.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontConfig {
    /// The monospace font of the theme when absent.
    pub family: Option<String>,
    /// Tried in this order for the characters the family does not have.
    pub fallbacks: Vec<String>,
    /// In pixels.
    pub size: f32,
    /// The height of a line, as a multiple of the size.
    pub line_height: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: None,
            // The icons that prompts and agent CLIs draw, and colored emoji.
            fallbacks: vec![
                "Symbols Nerd Font Mono".to_owned(),
                "Noto Color Emoji".to_owned(),
            ],
            size: 14.0,
            line_height: 1.35,
        }
    }
}

impl Config {
    /// Read the settings; the defaults when there is no file.
    ///
    /// # Errors
    ///
    /// When the file cannot be read, is not valid, or holds a size out of range.
    pub fn load() -> Result<Self, String> {
        let Some(path) = path(
            std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
            std::env::var_os("HOME").map(PathBuf::from),
        ) else {
            return Ok(Self::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).map_err(|error| format!("{}: {error}", path.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        if !(4.0..=200.0).contains(&config.font.size) {
            return Err("font.size must be between 4 and 200".to_owned());
        }
        if !(0.8..=3.0).contains(&config.font.line_height) {
            return Err("font.line_height must be between 0.8 and 3".to_owned());
        }
        Ok(config)
    }
}

/// A relative `XDG_CONFIG_HOME` is to be ignored, says the XDG specification.
fn path(config_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    config_home
        .filter(|directory| directory.is_absolute())
        .or_else(|| home.map(|home| home.join(".config")))
        .map(|directory| directory.join("orcxide/config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_set_keeps_its_default() {
        let config = Config::parse("[font]\nfamily = \"Mono\"\nsize = 18").expect("valid");
        assert_eq!(config.font.family.as_deref(), Some("Mono"));
        assert!((config.font.size - 18.0).abs() < f32::EPSILON);
        assert_eq!(config.font.fallbacks, FontConfig::default().fallbacks);
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(Config::parse("[font]\nsiez = 18").is_err());
        assert!(Config::parse("[font]\nsize = 0").is_err());
        assert!(Config::parse("[font]\nline_height = nan").is_err());
    }

    #[test]
    fn the_file_follows_the_xdg_directories() {
        let home = Some(PathBuf::from("/home/u"));
        assert_eq!(
            path(Some("/cfg".into()), home.clone()),
            Some("/cfg/orcxide/config.toml".into())
        );
        assert_eq!(
            path(Some("relative".into()), home),
            Some("/home/u/.config/orcxide/config.toml".into())
        );
    }
}
