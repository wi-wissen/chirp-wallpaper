//! Helpers shared by the Windows and the GNOME app: region list, pause
//! options and the texts shown for a picture.

use crate::Localizer;
use chirp_core::{Config, Picture, State};

/// Bing regions with their own pictures, named in their own language.
pub const REGIONS: &[(&str, &str)] = &[
    ("de-DE", "Deutsch (Deutschland)"),
    ("en-AU", "English (Australia)"),
    ("en-CA", "English (Canada)"),
    ("en-GB", "English (United Kingdom)"),
    ("en-IN", "English (India)"),
    ("en-US", "English (United States)"),
    ("es-ES", "Español (España)"),
    ("fr-CA", "Français (Canada)"),
    ("fr-FR", "Français (France)"),
    ("it-IT", "Italiano (Italia)"),
    ("ja-JP", "日本語 (日本)"),
    ("pt-BR", "Português (Brasil)"),
    ("zh-CN", "中文 (中国)"),
];

/// Index in the region list (0 = automatic).
pub fn region_index(market: &str) -> i32 {
    REGIONS
        .iter()
        .position(|(code, _)| code.eq_ignore_ascii_case(market))
        .map(|i| i as i32 + 1)
        .unwrap_or(0)
}

pub fn region_code(index: i32) -> &'static str {
    if index <= 0 {
        "auto"
    } else {
        REGIONS
            .get(index as usize - 1)
            .map(|(c, _)| *c)
            .unwrap_or("auto")
    }
}

/// Pause options: 0 = off, 1 = until tomorrow, 2 = one week, 3 = one month.
pub fn pause_until(index: i32, today: &str) -> Option<String> {
    let days = match index {
        1 => 1,
        2 => 7,
        3 => 30,
        _ => return None,
    };
    let fmt = time::macros::format_description!("[year]-[month]-[day]");
    let date = time::Date::parse(today, fmt).ok()?;
    (date + time::Duration::days(days)).format(fmt).ok()
}

/// Which pause option fits a stored pause date best.
pub fn pause_index(until: Option<&str>, today: &str) -> i32 {
    let Some(until) = until.filter(|u| *u >= today) else {
        return 0;
    };
    let fmt = time::macros::format_description!("[year]-[month]-[day]");
    let (Ok(a), Ok(b)) = (time::Date::parse(today, fmt), time::Date::parse(until, fmt)) else {
        return 0;
    };
    match (b - a).whole_days() {
        ..=1 => 1,
        2..=7 => 2,
        _ => 3,
    }
}

/// What can be shown, in the order of the settings: (source, name, description).
pub const SOURCES: &[(chirp_core::Source, &str, &str)] = &[
    (chirp_core::Source::Bing, "source-bing", "source-bing-desc"),
    (chirp_core::Source::Edge, "source-edge", "source-edge-desc"),
    (
        chirp_core::Source::Picture,
        "source-picture",
        "source-picture-desc",
    ),
    (
        chirp_core::Source::Color,
        "source-color",
        "source-color-desc",
    ),
];

/// The colours Windows 11 offers for a solid background.
pub const COLORS: &[&str] = &[
    "#FF8C00", "#E81123", "#D13438", "#C30052", "#BF0077", "#9A0089", "#881798", "#744DA9",
    "#10893E", "#107C10", "#018574", "#2D7D9A", "#0063B1", "#6B69D6", "#8E8CD8", "#8764B8",
    "#038387", "#486860", "#525E54", "#7E735F", "#4C4A48", "#515C6B", "#4A5459", "#000000",
];

pub fn source_index(source: chirp_core::Source) -> i32 {
    SOURCES
        .iter()
        .position(|(s, _, _)| *s == source)
        .unwrap_or(0) as i32
}

pub fn source_from(index: i32) -> chirp_core::Source {
    SOURCES
        .get(index.max(0) as usize)
        .map(|(s, _, _)| *s)
        .unwrap_or_default()
}

/// The title to show: pictures without one (Edge) are named after their source.
pub fn title(l: &Localizer, p: &Picture) -> String {
    if !p.title.is_empty() {
        p.title.clone()
    } else if p.source == "edge" {
        l.t("edge-title", &[])
    } else if p.source == "picture" {
        l.t("source-picture", &[])
    } else if p.source == "color" {
        l.t("source-color", &[])
    } else {
        p.date.clone()
    }
}

/// "Bing · de-DE · 2026-11-22"
pub fn meta_line(p: &Picture) -> String {
    let source = match p.source.as_str() {
        "bing" => "Bing",
        "edge" => "Microsoft Edge",
        "custom" | "picture" | "color" => "",
        other => other,
    };
    [source, p.market.as_str(), p.date.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The state as far as this app run has seen it: the result of a check from
/// an earlier run (maybe days ago, another version, before the network was
/// up) is not reported until this run has checked itself.
pub fn session_state(state: &State, checked_this_run: bool) -> State {
    let mut state = state.clone();
    if !checked_this_run {
        state.last_error = None;
        state.offline = false;
    }
    state
}

/// Status line under the picture: (text, is it a problem?).
pub fn status_line(l: &Localizer, cfg: &Config, state: &State, today: &str) -> (String, bool) {
    if cfg.is_paused(today) {
        let until = cfg.paused_until.clone().unwrap_or_default();
        return (l.t("paused", &[("date", &until)]), false);
    }
    if cfg.is_held(chirp_core::boot_time()) {
        return (l.t("held", &[]), false);
    }
    if state.offline {
        // Not an error: the apps try again by themselves.
        return (l.t("status-offline", &[]), false);
    }
    if let Some(reason) = &state.last_error {
        return (l.t("unchanged", &[("reason", reason)]), true);
    }
    (String::new(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_round_trip() {
        assert_eq!(region_index("auto"), 0);
        assert_eq!(region_code(0), "auto");
        let i = region_index("de-DE");
        assert_eq!(region_code(i), "de-DE");
        assert_eq!(region_code(99), "auto");
    }

    #[test]
    fn old_errors_wait_for_a_check_of_this_run() {
        let state = State {
            last_error: Some("network error: dns".into()),
            offline: true,
            ..State::default()
        };
        assert!(session_state(&state, false).last_error.is_none());
        assert!(!session_state(&state, false).offline);
        assert_eq!(session_state(&state, true), state);
    }

    #[test]
    fn edge_pictures_are_named_after_their_source() {
        let l = Localizer::new(Some("de"));
        let p = Picture {
            id: "edge-X".into(),
            source: "edge".into(),
            market: "de-DE".into(),
            date: "2026-11-26".into(),
            title: String::new(),
            caption: String::new(),
            copyright: "© Getty Images".into(),
            description: None,
            info_url: None,
            image_url: String::new(),
            fallback_url: None,
            thumb_url: None,
            note: None,
        };
        assert_eq!(title(&l, &p), "Hintergrund aus Microsoft Edge");
        assert_eq!(meta_line(&p), "Microsoft Edge · de-DE · 2026-11-26");
        assert_eq!(
            source_from(source_index(chirp_core::Source::Edge)),
            chirp_core::Source::Edge
        );
        assert_eq!(source_from(9), chirp_core::Source::Bing);
        let colour = Picture {
            source: "color".into(),
            id: "color-0063B1".into(),
            market: String::new(),
            ..p
        };
        assert_eq!(title(&l, &colour), "Volltonfarbe");
        assert_eq!(meta_line(&colour), "2026-11-26");
    }

    #[test]
    fn pause_dates() {
        assert_eq!(pause_until(0, "2026-11-22"), None);
        assert_eq!(pause_until(1, "2026-11-22").as_deref(), Some("2026-11-23"));
        assert_eq!(pause_until(2, "2026-11-28").as_deref(), Some("2026-12-05"));
        assert_eq!(pause_index(Some("2026-11-29"), "2026-11-22"), 2);
        assert_eq!(pause_index(Some("2026-11-21"), "2026-11-22"), 0);
        assert_eq!(pause_index(None, "2026-11-22"), 0);
    }
}
