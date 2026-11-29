//! Configuration.
//!
//! Settings are read from several TOML files and merged key by key, later
//! files winning: built-in defaults → machine-wide file → portable file next
//! to the program → the user's own file. On reset ("frozen") school machines
//! the machine-wide file is written once while the image is prepared.

use crate::markets;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Resolution {
    /// The largest version Bing offers, usually 3840×2160 (4K) or more.
    #[default]
    Uhd,
    /// 1920×1080.
    #[serde(rename = "1080p")]
    FullHd,
}

/// What desktop and lock screen show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The Bing picture of the day, with title and description.
    #[default]
    Bing,
    /// A landscape from the Microsoft Edge new tab page, a new one every day.
    Edge,
    /// A picture of the user's choice (`picture`).
    Picture,
    /// A solid colour (`color`).
    Color,
}

impl Source {
    /// Whether pictures are downloaded (a new one every day).
    pub fn is_daily(self) -> bool {
        matches!(self, Source::Bing | Source::Edge)
    }

    /// The name used in the config file and on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Source::Bing => "bing",
            Source::Edge => "edge",
            Source::Picture => "picture",
            Source::Color => "color",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Source::Bing, Source::Edge, Source::Picture, Source::Color]
            .into_iter()
            .find(|s| s.name().eq_ignore_ascii_case(name.trim()))
    }
}

/// Settings that decide what is shown. When the computer is set up for all
/// users, the machine file's values win over the users' own files.
pub const PICTURE_KEYS: &[&str] = &[
    "source",
    "picture",
    "color",
    "market",
    "resolution",
    "hold_boot",
];

/// Windows blue, the first colour offered.
pub const DEFAULT_COLOR: &str = "#0063B1";

/// How the picture fills the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// Cover the screen, cutting off what does not fit.
    #[default]
    Fill,
    /// Show the whole picture, with bars if needed.
    Fit,
    /// Stretch to the screen size.
    Stretch,
    /// Original size in the middle.
    Center,
    /// One picture across all screens.
    Span,
}

/// Which screens get the picture (Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Screens {
    #[default]
    All,
    Primary,
}

/// Corner for the description written into the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    #[default]
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

/// How the desktop picture is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Layout {
    pub fit: Fit,
    pub screens: Screens,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// What desktop and lock screen show.
    pub source: Source,
    /// Own picture (a copy kept by the app), for `source = "picture"`.
    pub picture: Option<String>,
    /// Colour as `#RRGGBB`, for `source = "color"`.
    pub color: String,
    /// Leave the screen alone until the computer restarts: the start time
    /// (seconds since 1970) of the session in which this was saved.
    pub hold_boot: Option<i64>,
    /// Bing market such as `de-DE`, or `auto` to follow the system language.
    pub market: String,
    /// Picture size to download.
    pub resolution: Resolution,
    /// Set the desktop background.
    pub desktop: bool,
    /// Set the lock screen as well.
    pub lockscreen: bool,
    /// How many days downloaded pictures stay in the cache.
    pub keep_days: u32,
    /// Do not change the picture until this day (`YYYY-MM-DD`), inclusive.
    pub paused_until: Option<String>,
    /// How the picture fills the screen.
    pub fit: Fit,
    /// All screens or only the main screen.
    pub screens: Screens,
    /// Write title and copyright into the picture.
    pub caption: bool,
    /// Where to write them.
    pub caption_position: Corner,
    /// Keep a copy of every new picture in the Pictures folder.
    pub save_copies: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            source: Source::Bing,
            picture: None,
            color: DEFAULT_COLOR.into(),
            hold_boot: None,
            market: "auto".into(),
            resolution: Resolution::Uhd,
            desktop: true,
            lockscreen: true,
            keep_days: 14,
            paused_until: None,
            fit: Fit::Fill,
            screens: Screens::All,
            caption: false,
            caption_position: Corner::BottomRight,
            save_copies: false,
        }
    }
}

impl Config {
    /// Merge the given files (missing files are skipped) over the defaults.
    pub fn load(files: &[impl AsRef<Path>]) -> Result<Self> {
        let mut merged =
            toml::Table::try_from(Config::default()).map_err(|e| Error::Config(e.to_string()))?;
        for file in files {
            let file = file.as_ref();
            let text = match std::fs::read_to_string(file) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let table: toml::Table = text
                .parse()
                .map_err(|e| Error::Config(format!("{}: {e}", file.display())))?;
            merged.extend(table);
        }
        merged
            .try_into()
            .map_err(|e: toml::de::Error| Error::Config(e.to_string()))
    }

    /// Merge the files of `paths`. When the machine file decides what is
    /// shown (set up for all users), the users' own files cannot override it.
    pub fn load_for(paths: &crate::Paths) -> Result<Self> {
        let machine = paths.machine_config_file();
        let machine_decides = std::fs::read_to_string(&machine)
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .is_some_and(|t| t.contains_key("source"));
        let mut merged =
            toml::Table::try_from(Config::default()).map_err(|e| Error::Config(e.to_string()))?;
        for file in &paths.config_files {
            let text = match std::fs::read_to_string(file) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let mut table: toml::Table = text
                .parse()
                .map_err(|e| Error::Config(format!("{}: {e}", file.display())))?;
            if machine_decides && *file != machine {
                for key in PICTURE_KEYS {
                    table.remove(*key);
                }
            }
            merged.extend(table);
        }
        if machine_decides {
            // The machine file comes first in the list; apply it again on top.
            if let Ok(text) = std::fs::read_to_string(&machine) {
                if let Ok(table) = text.parse::<toml::Table>() {
                    for key in PICTURE_KEYS {
                        if let Some(v) = table.get(*key) {
                            merged.insert(key.to_string(), v.clone());
                        }
                    }
                }
            }
        }
        merged
            .try_into()
            .map_err(|e: toml::de::Error| Error::Config(e.to_string()))
    }

    /// Write only `keys` into `file`, keeping everything else in it.
    pub fn save_keys(&self, file: &Path, keys: &[&str]) -> Result<()> {
        let mut table: toml::Table = std::fs::read_to_string(file)
            .ok()
            .and_then(|t| t.parse().ok())
            .unwrap_or_default();
        let mine = toml::Table::try_from(self).map_err(|e| Error::Config(e.to_string()))?;
        for key in keys {
            match mine.get(*key) {
                Some(v) => {
                    table.insert(key.to_string(), v.clone());
                }
                None => {
                    table.remove(*key);
                }
            }
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(&table).map_err(|e| Error::Config(e.to_string()))?;
        std::fs::write(file, text)?;
        Ok(())
    }

    /// Whether the screen is to be left alone in the session started at `boot`.
    pub fn is_held(&self, boot: Option<i64>) -> bool {
        match (self.hold_boot, boot) {
            // Start times computed from the uptime vary by a few seconds.
            (Some(held), Some(now)) => (held - now).abs() <= 120,
            _ => false,
        }
    }

    /// The colour as RGB (Windows blue if it cannot be read).
    pub fn rgb(&self) -> [u8; 3] {
        parse_color(&self.color).unwrap_or([0x00, 0x63, 0xB1])
    }

    /// Write this configuration as TOML.
    pub fn save(&self, file: &Path) -> Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| Error::Config(e.to_string()))?;
        std::fs::write(file, text)?;
        Ok(())
    }

    /// The market to request, resolving `auto` with the system locale.
    pub fn resolved_market(&self, system_locale: Option<&str>) -> String {
        if self.market.trim().is_empty() || self.market.eq_ignore_ascii_case("auto") {
            markets::market_for_locale(system_locale.unwrap_or("")).to_string()
        } else {
            self.market.trim().to_string()
        }
    }

    /// Placement of the desktop picture.
    pub fn layout(&self) -> Layout {
        Layout {
            fit: self.fit,
            screens: self.screens,
        }
    }

    /// Whether updates are paused on `today` (`YYYY-MM-DD`).
    pub fn is_paused(&self, today: &str) -> bool {
        self.paused_until
            .as_deref()
            .is_some_and(|until| today <= until)
    }
}

/// `#0063B1` or `0063b1` → RGB.
pub fn parse_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_files_win_key_by_key() {
        let dir = std::env::temp_dir().join(format!("chirp-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let machine = dir.join("machine.toml");
        let user = dir.join("user.toml");
        std::fs::write(&machine, "market = \"de-DE\"\nlockscreen = false\n").unwrap();
        std::fs::write(&user, "resolution = \"1080p\"\n").unwrap();
        let cfg = Config::load(&[machine, dir.join("missing.toml"), user]).unwrap();
        assert_eq!(cfg.market, "de-DE");
        assert!(!cfg.lockscreen);
        assert!(cfg.desktop);
        assert_eq!(cfg.resolution, Resolution::FullHd);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unknown_keys_are_reported() {
        let dir = std::env::temp_dir().join(format!("chirp-cfg-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("c.toml");
        std::fs::write(&f, "markt = \"de-DE\"\n").unwrap();
        assert!(Config::load(&[f]).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn auto_market_follows_locale() {
        let cfg = Config::default();
        assert_eq!(cfg.resolved_market(Some("de-AT")), "de-DE");
        assert_eq!(cfg.resolved_market(None), "en-US");
        let fixed = Config {
            market: "fr-FR".into(),
            ..Config::default()
        };
        assert_eq!(fixed.resolved_market(Some("de-DE")), "fr-FR");
    }

    #[test]
    fn new_settings_round_trip() {
        let dir = std::env::temp_dir().join(format!("chirp-cfg-rt-{}", std::process::id()));
        let f = dir.join("c.toml");
        let cfg = Config {
            fit: Fit::Span,
            screens: Screens::Primary,
            caption: true,
            caption_position: Corner::TopLeft,
            save_copies: true,
            source: Source::Edge,
            ..Config::default()
        };
        cfg.save(&f).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("source = \"edge\""));
        assert!(text.contains("fit = \"span\""));
        assert!(text.contains("caption_position = \"top-left\""));
        assert_eq!(Config::load(&[&f]).unwrap(), cfg);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hold_lasts_for_the_session_it_was_saved_in() {
        let cfg = Config {
            hold_boot: Some(1_000_000),
            ..Config::default()
        };
        assert!(cfg.is_held(Some(1_000_000)));
        assert!(cfg.is_held(Some(1_000_030)));
        assert!(!cfg.is_held(Some(1_090_000)));
        assert!(!cfg.is_held(None));
        assert!(!Config::default().is_held(Some(1_000_000)));
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#0063B1"), Some([0, 0x63, 0xB1]));
        assert_eq!(parse_color("ff8c00"), Some([0xFF, 0x8C, 0]));
        assert_eq!(parse_color("blue"), None);
        let cfg = Config {
            color: "nonsense".into(),
            ..Config::default()
        };
        assert_eq!(cfg.rgb(), [0, 0x63, 0xB1]);
    }

    #[test]
    fn machine_decides_what_is_shown_once_set_up() {
        let dir = std::env::temp_dir().join(format!("chirp-cfg-machine-{}", std::process::id()));
        let paths = crate::Paths::in_dir_with_machine(&dir);
        // The user chose Edge and a fit earlier.
        Config {
            source: Source::Edge,
            fit: Fit::Center,
            ..Config::default()
        }
        .save(&paths.config_file)
        .unwrap();
        assert_eq!(Config::load_for(&paths).unwrap().source, Source::Edge);
        // Set up for all users with a blue screen.
        Config {
            source: Source::Color,
            color: "#0063B1".into(),
            ..Config::default()
        }
        .save_keys(&paths.machine_config_file(), PICTURE_KEYS)
        .unwrap();
        let cfg = Config::load_for(&paths).unwrap();
        assert_eq!(cfg.source, Source::Color);
        // The user's other settings stay theirs.
        assert_eq!(cfg.fit, Fit::Center);
        let machine = std::fs::read_to_string(paths.machine_config_file()).unwrap();
        assert!(machine.contains("source"));
        assert!(!machine.contains("fit"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pause_is_inclusive() {
        let cfg = Config {
            paused_until: Some("2026-11-30".into()),
            ..Config::default()
        };
        assert!(cfg.is_paused("2026-11-22"));
        assert!(cfg.is_paused("2026-11-30"));
        assert!(!cfg.is_paused("2026-12-01"));
    }
}
