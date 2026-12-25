//! What the person chose, in one JSON file.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::color;
use crate::doc::{Label, Style};
use crate::keys::Keys;
use crate::time::Local;

/// What happens right after an area is picked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum After {
    /// Copy, and show the small card.
    #[default]
    Copy,
    /// Open the editor.
    Edit,
}

/// The block size a capture starts with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    #[default]
    Line,
    Paragraph,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Left,
    #[default]
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Movie {
    #[default]
    Gif,
    Mp4,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Picture {
    #[default]
    Png,
    Jpeg,
}

impl Picture {
    pub fn ext(self) -> &'static str {
        match self {
            Picture::Png => "png",
            Picture::Jpeg => "jpg",
        }
    }
}

impl Movie {
    pub fn ext(self) -> &'static str {
        match self {
            Movie::Gif => "gif",
            Movie::Mp4 => "mp4",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub login: bool,
    /// The icon in the menu bar is there.
    pub icon: bool,
    pub side: Side,
    /// Seconds the card stays; 0 until closed.
    pub stay: u32,
    pub after: After,
    pub unit: Unit,
    pub shadow: bool,
    pub color: color::Format,
    pub movie: Movie,
    pub fps: u32,
    /// Count to three before recording.
    pub lead: bool,
    pub sound: bool,
    pub mic: bool,
    pub folder: PathBuf,
    pub picture: Picture,
    /// Save at half size: a Retina screen is captured at two pixels per point.
    pub half: bool,
    pub name: String,
    /// Take out the line breaks a paragraph only has because it wrapped.
    pub join: bool,
    /// What the editor drew with last: the color, the highlighter's color, the
    /// line width, the strength of a blur, and how shapes looked.
    pub ink: u32,
    pub marker: u32,
    pub thick: f32,
    pub blur: f32,
    pub style: Style,
    pub keys: Keys,
    /// The first-run window was finished once.
    pub started: bool,
}

pub const NAME: &str = "캡처 {날짜} {시각}";

impl Default for Settings {
    fn default() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        Settings {
            login: false,
            icon: true,
            side: Side::Right,
            stay: 5,
            after: After::Copy,
            unit: Unit::Line,
            shadow: false,
            color: color::Format::Hex,
            movie: Movie::Gif,
            fps: 15,
            lead: false,
            sound: false,
            mic: false,
            folder: home.join("Pictures/my-capture"),
            picture: Picture::Png,
            half: false,
            name: NAME.into(),
            join: true,
            ink: 0xf0442e,
            marker: 0xffc53d,
            thick: 3.,
            blur: 8.,
            style: Style {
                label: Label::Bubble,
                ..Style::default()
            },
            keys: Keys::default(),
            started: false,
        }
    }
}

impl Settings {
    /// Falls back to the defaults, and keeps a file it cannot read aside.
    pub fn load(path: &Path) -> Settings {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Settings::default();
        };
        serde_json::from_str(&text).unwrap_or_else(|err| {
            eprintln!("[capture] settings: {err}");
            let _ = std::fs::rename(path, path.with_extension("bad.json"));
            Settings::default()
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_whole(path, text.as_bytes())
    }

    /// The name of a file saved at `at`, without a folder in it.
    pub fn file_name(&self, at: Local, ext: &str) -> String {
        let name = if self.name.trim().is_empty() {
            NAME
        } else {
            self.name.trim()
        };
        let day = format!("{:04}-{:02}-{:02}", at.year, at.month, at.day);
        let time = format!("{:02}.{:02}.{:02}", at.hour, at.minute, at.second);
        let name = name.replace("{날짜}", &day).replace("{시각}", &time);
        // `/` and `:` cannot be in a file name, and a leading dot hides it.
        let name = name.replace(['/', ':'], "-");
        format!("{}.{ext}", name.trim_start_matches('.'))
    }
}

/// Writes next to the file and swaps it in, so a crash never leaves half a file.
pub fn write_whole(path: &Path, data: &[u8]) -> Result<(), String> {
    let part = path.with_extension("part");
    std::fs::write(&part, data)
        .and_then(|_| std::fs::rename(&part, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// `name.png`, or `name 2.png` and so on while the name is taken.
pub fn free_path(folder: &Path, name: &str) -> PathBuf {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    (1..)
        .map(|n| match n {
            1 => folder.join(name),
            n => folder.join(format!("{stem} {n}.{ext}")),
        })
        .find(|p| !p.exists())
        .expect("some number is free")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Act;

    const AT: Local = Local {
        year: 2026,
        month: 1,
        day: 5,
        hour: 9,
        minute: 3,
        second: 7,
    };

    #[test]
    fn names_files() {
        let mut s = Settings::default();
        assert_eq!(s.file_name(AT, "png"), "캡처 2026-01-05 09.03.07.png");
        s.name = " ../a:b {시각}".into();
        assert_eq!(s.file_name(AT, "gif"), "-a-b 09.03.07.gif");
        s.name = "  ".into();
        assert_eq!(s.file_name(AT, "png"), "캡처 2026-01-05 09.03.07.png");
    }

    #[test]
    fn keeps_settings_and_survives_a_broken_file() {
        let dir = std::env::temp_dir().join(format!("mc-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        assert_eq!(Settings::load(&path), Settings::default());
        let mut s = Settings {
            stay: 0,
            ..Settings::default()
        };
        s.keys.set(Act::Image, "shift-cmd-1").unwrap();
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        // A file from an older version lacks fields; they get their defaults.
        std::fs::write(&path, r#"{"fps": 30}"#).unwrap();
        assert_eq!(Settings::load(&path).fps, 30);
        std::fs::write(&path, "{").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        assert!(dir.join("settings.bad.json").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn does_not_overwrite_a_saved_file() {
        let dir = std::env::temp_dir().join(format!("mc-free-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_path(&dir, "a.png"), dir.join("a.png"));
        std::fs::write(dir.join("a.png"), "").unwrap();
        std::fs::write(dir.join("a 2.png"), "").unwrap();
        assert_eq!(free_path(&dir, "a.png"), dir.join("a 3.png"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
