//! Platform-independent core of Chirp Wallpaper.
//!
//! The core knows how to find today's picture, download it into a cache,
//! remember what happened and decide what to do when the network is gone.
//! Setting the desktop or lock screen is left to a [`Platform`] implementation
//! supplied by the front end (CLI, Windows app, GNOME app).

pub mod apply;
pub mod bing;
pub mod caption;
pub mod config;
pub mod edge;
pub mod markets;
pub mod paths;
pub mod picture;
pub mod schedule;
pub mod state;

pub use apply::{
    apply, complete_history, copies_dir, history, import_picture, reapply, use_cached,
    CachedPicture, Outcome, Platform, Target, Trigger,
};
pub use config::{
    Config, Corner, Fit, Layout, Resolution, Screens, Source, DEFAULT_COLOR, PICTURE_KEYS,
};
pub use paths::{Paths, Scope};
pub use picture::Picture;
pub use schedule::Schedule;
pub use state::State;

/// Errors the core can report.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No connection (no network, DNS or connection failure, timeout).
    #[error("network error: {0}")]
    Network(String),
    /// The server answered, but not with what was asked for (e.g. blocked by a filter).
    #[error("the server answered HTTP {0}")]
    Http(u16),
    #[error("unexpected answer from the picture service: {0}")]
    Format(String),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("configuration error: {0}")]
    Config(String),
    #[error("{0}")]
    Platform(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Today's date as `YYYY-MM-DD` (UTC is precise enough for a daily picture).
pub fn today() -> String {
    let now = time::OffsetDateTime::now_utc();
    now.date()
        .format(time::macros::format_description!("[year]-[month]-[day]"))
        .unwrap_or_default()
}

/// When the computer was started, in seconds since 1970 (a few seconds
/// exact). Used for "leave the screen alone until the next restart".
pub fn boot_time() -> Option<i64> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetTickCount64() -> u64;
        }
        // SAFETY: GetTickCount64 has no arguments and cannot fail.
        let up = unsafe { GetTickCount64() } / 1000;
        Some(now - up as i64)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = now;
        std::fs::read_to_string("/proc/stat")
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix("btime "))
            .and_then(|v| v.trim().parse().ok())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = now;
        None
    }
}

/// The current time as RFC 3339, used for timestamps in the state file.
pub fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}
