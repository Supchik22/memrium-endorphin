//! What the user chose in the settings menu, kept in `settings.toml` beside the library.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// the desktop's light or dark
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// of the library (a playing picture or record is always on black)
    pub theme: Theme,
    /// the player bar is glass over the list (off: a plain plate under it)
    pub glass_bar: bool,
    /// the song list shows covers
    pub covers: bool,
    /// the playing screen of music: the record, or the plain picture
    pub record: bool,
    /// the play button, the seek line and the record take the colour of the cover (off: the accent)
    pub cover_button: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { theme: Theme::System, glass_bar: true, covers: true, record: true, cover_button: false }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        std::fs::read_to_string(dir.join("settings.toml")).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        let _ = std::fs::create_dir_all(dir);
        if let Ok(t) = toml::to_string_pretty(self) {
            let _ = std::fs::write(dir.join("settings.toml"), t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_kept_and_a_missing_file_gives_the_usual_ones() {
        let dir = std::env::temp_dir().join(format!("endorphin-settings-{}", std::process::id()));
        assert_eq!(Settings::load(&dir), Settings::default());
        let s = Settings { theme: Theme::Dark, glass_bar: false, ..Settings::default() };
        s.save(&dir);
        assert_eq!(Settings::load(&dir), s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
