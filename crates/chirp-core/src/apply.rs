//! One update run: fetch, download, set, remember.
//!
//! When no new picture can be loaded, nothing on screen is changed: the
//! picture already set stays. On a reset machine that is the baseline picture
//! saved while the machine was prepared. The reason is stored in the state, so
//! the front ends can tell the user what happened.

use crate::config::{Config, Layout, Resolution};
use crate::paths::Paths;
use crate::picture::Picture;
use crate::state::{read_picture, write_json, State};
use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// What a platform must be able to do.
pub trait Platform {
    fn set_desktop(&self, image: &Path, layout: &Layout) -> Result<()>;
    fn set_lockscreen(&self, image: &Path) -> Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Desktop,
    LockScreen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// A new picture was set.
    Updated {
        picture: Picture,
        warnings: Vec<(Target, String)>,
    },
    /// Today's picture was already in use; it was set again.
    AlreadyCurrent {
        picture: Picture,
        warnings: Vec<(Target, String)>,
    },
    /// Nothing changes until the computer restarts ("from the next restart").
    Held,
    /// Updates are paused.
    Paused { until: String },
    /// No new picture could be loaded; the screen was left as it is.
    Unchanged {
        reason: String,
        kept: Option<Picture>,
    },
}

/// Fetch function: `(market, resolution) -> picture metadata`.
pub type FetchFn<'a> = &'a dyn Fn(&str, Resolution) -> Result<Picture>;
/// Download function: `(url, destination file)`.
pub type DownloadFn<'a> = &'a dyn Fn(&str, &Path) -> Result<()>;

/// How an update was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// Hourly or start-up check: only a new picture of the day changes the
    /// screen, so a picture the user chose from the history stays.
    Automatic,
    /// "Update now": set today's picture in any case.
    Manual,
}

/// Run one update with the configured source and real downloads.
pub fn apply(
    cfg: &Config,
    paths: &Paths,
    platform: &dyn Platform,
    market: &str,
    trigger: Trigger,
) -> Result<Outcome> {
    let agent = crate::bing::agent();
    let download = |url: &str, dest: &Path| -> Result<()> {
        let mut file = std::fs::File::create(dest)?;
        crate::bing::download(&agent, url, &mut file).map(|_| ())
    };
    apply_with(
        cfg,
        paths,
        platform,
        market,
        &crate::today(),
        trigger,
        match cfg.source {
            crate::Source::Edge => &crate::edge::fetch_latest,
            // Own picture and colour need no download (see `apply_with`).
            _ => &crate::bing::fetch_latest,
        },
        &download,
    )
}

/// Run one update with injected network functions (used by tests).
#[allow(clippy::too_many_arguments)]
pub fn apply_with(
    cfg: &Config,
    paths: &Paths,
    platform: &dyn Platform,
    market: &str,
    today: &str,
    trigger: Trigger,
    fetch: FetchFn,
    download: DownloadFn,
) -> Result<Outcome> {
    let mut state = State::load(&paths.state_file());

    if cfg.is_paused(today) {
        return Ok(Outcome::Paused {
            until: cfg.paused_until.clone().unwrap_or_default(),
        });
    }

    if cfg.is_held(crate::boot_time()) {
        return Ok(Outcome::Held);
    }

    state.last_attempt = Some(crate::now_rfc3339());

    if !cfg.source.is_daily() {
        return apply_local(cfg, paths, platform, today, trigger, state);
    }

    let picture = match fetch(market, cfg.resolution) {
        Ok(p) => p,
        Err(e) => return unchanged(cfg, paths, platform, &mut state, e),
    };

    // This picture of the day was set before: an automatic check leaves the
    // screen alone (the user may have chosen another one from the history).
    let seen = state.daily_id.as_deref() == Some(picture.id.as_str())
        && state.current_file.as_deref().is_some_and(is_usable);
    if trigger == Trigger::Automatic && seen {
        state.last_success = state.last_attempt.clone();
        state.last_error = None;
        state.offline = false;
        state.save(&paths.state_file())?;
        let shown = state.current.clone().unwrap_or(picture);
        return Ok(Outcome::AlreadyCurrent {
            picture: shown,
            warnings: Vec::new(),
        });
    }
    let already = state.current.as_ref().is_some_and(|c| c.id == picture.id);
    let file = match ensure_image(paths, &picture, download) {
        Ok(f) => f,
        Err(e) => return unchanged(cfg, paths, platform, &mut state, e),
    };
    write_json(&paths.meta_file(&picture), &picture)?;

    let shown = display_image(cfg, paths, &picture, &file);
    let warnings = set_screens(cfg, platform, &shown);
    let enabled = usize::from(cfg.desktop) + usize::from(cfg.lockscreen);
    if enabled > 0 && warnings.len() == enabled {
        // Nothing could be set at all: report it like a failed update.
        let reason = warnings[0].1.clone();
        return unchanged(cfg, paths, platform, &mut state, Error::Platform(reason));
    }

    state.current = Some(picture.clone());
    state.current_file = Some(file.clone());
    state.daily_id = Some(picture.id.clone());
    state.last_success = state.last_attempt.clone();
    state.last_error = None;
    state.offline = false;
    state.save(&paths.state_file())?;
    prune(paths, cfg.keep_days, &file);
    if cfg.save_copies && !already {
        let _ = save_copy(&picture, &file);
    }

    Ok(if already {
        Outcome::AlreadyCurrent { picture, warnings }
    } else {
        Outcome::Updated { picture, warnings }
    })
}

/// Own picture or colour: nothing to download.
fn apply_local(
    cfg: &Config,
    paths: &Paths,
    platform: &dyn Platform,
    today: &str,
    trigger: Trigger,
    mut state: State,
) -> Result<Outcome> {
    let (picture, file) = match local_picture(cfg, paths, today) {
        Ok(found) => found,
        Err(e) => return unchanged(cfg, paths, platform, &mut state, e),
    };
    let seen = state.daily_id.as_deref() == Some(picture.id.as_str())
        && state.current_file.as_deref().is_some_and(is_usable);
    if trigger == Trigger::Automatic && seen {
        state.last_success = state.last_attempt.clone();
        state.last_error = None;
        state.offline = false;
        state.save(&paths.state_file())?;
        return Ok(Outcome::AlreadyCurrent {
            picture,
            warnings: Vec::new(),
        });
    }
    let warnings = set_screens(cfg, platform, &file);
    let enabled = usize::from(cfg.desktop) + usize::from(cfg.lockscreen);
    if enabled > 0 && warnings.len() == enabled {
        let reason = warnings[0].1.clone();
        return unchanged(cfg, paths, platform, &mut state, Error::Platform(reason));
    }
    let already = state.current.as_ref().is_some_and(|c| c.id == picture.id);
    state.current = Some(picture.clone());
    state.current_file = Some(file);
    state.daily_id = Some(picture.id.clone());
    state.last_success = state.last_attempt.clone();
    state.last_error = None;
    state.offline = false;
    state.save(&paths.state_file())?;
    Ok(if already {
        Outcome::AlreadyCurrent { picture, warnings }
    } else {
        Outcome::Updated { picture, warnings }
    })
}

/// The own picture or the colour as a picture file in the cache.
pub fn local_picture(cfg: &Config, paths: &Paths, today: &str) -> Result<(Picture, PathBuf)> {
    std::fs::create_dir_all(paths.images_dir())?;
    let (id, source, file) = match cfg.source {
        crate::Source::Color => {
            let [r, g, b] = cfg.rgb();
            let id = format!("color-{r:02X}{g:02X}{b:02X}");
            let file = paths.images_dir().join(format!("{id}.png"));
            if !is_usable(&file) {
                image::RgbImage::from_pixel(1920, 1080, image::Rgb([r, g, b]))
                    .save_with_format(&file, image::ImageFormat::Png)
                    .map_err(|e| Error::Format(e.to_string()))?;
            }
            (id, "color", file)
        }
        _ => {
            let src = cfg
                .picture
                .as_deref()
                .filter(|p| !p.is_empty())
                .ok_or_else(|| Error::Config("no picture chosen".into()))?;
            let meta = std::fs::metadata(src)?;
            let stamp = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            let id = format!(
                "picture-{:016x}",
                fnv(&format!("{src}|{}|{stamp}", meta.len()))
            );
            let file = paths.images_dir().join(format!("{id}.jpg"));
            if !is_usable(&file) {
                let img = image::open(src).map_err(|e| Error::Format(format!("picture: {e}")))?;
                img.to_rgb8()
                    .save_with_format(&file, image::ImageFormat::Jpeg)
                    .map_err(|e| Error::Format(e.to_string()))?;
            }
            (id, "picture", file)
        }
    };
    let picture = Picture {
        id,
        source: source.into(),
        market: String::new(),
        date: today.into(),
        // The apps name it ("Solid colour", "Own picture") in their language.
        title: String::new(),
        caption: String::new(),
        copyright: String::new(),
        description: None,
        info_url: None,
        image_url: String::new(),
        fallback_url: None,
        thumb_url: None,
        note: None,
    };
    Ok((picture, file))
}

/// Copy a chosen picture into `dir/own-picture/` (as JPEG, same name), so it
/// stays even if the original is moved, and every user can read it.
pub fn import_picture(src: &Path, dir: &Path) -> Result<PathBuf> {
    let img = image::open(src).map_err(|e| Error::Format(format!("picture: {e}")))?;
    let folder = dir.join("own-picture");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder)?;
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "picture".into());
    let dest = folder.join(format!("{stem}.jpg"));
    img.to_rgb8()
        .save_with_format(&dest, image::ImageFormat::Jpeg)
        .map_err(|e| Error::Format(e.to_string()))?;
    Ok(dest)
}

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// No new picture: leave the screen as it is. Only an account that has never
/// had a picture (e.g. a new or reset profile that starts offline) gets the
/// newest picture already on this computer, so it does not stay on the
/// system default.
fn unchanged(
    cfg: &Config,
    paths: &Paths,
    platform: &dyn Platform,
    state: &mut State,
    err: Error,
) -> Result<Outcome> {
    let reason = err.to_string();
    state.offline = matches!(err, Error::Network(_));
    state.last_error = Some(reason.clone());
    if state.current.is_none() {
        if let Some((picture, file)) = fallback(paths) {
            let shown = display_image(cfg, paths, &picture, &file);
            let warnings = set_screens(cfg, platform, &shown);
            let enabled = usize::from(cfg.desktop) + usize::from(cfg.lockscreen);
            if enabled == 0 || warnings.len() < enabled {
                state.current = Some(picture);
                state.current_file = Some(file);
            }
        }
    }
    state.save(&paths.state_file())?;
    let kept = state
        .current
        .clone()
        .or_else(|| baseline(paths).map(|(p, _)| p));
    Ok(Outcome::Unchanged { reason, kept })
}

/// The newest picture available without internet: the computer's shared
/// picture (downloaded by the start-up task or kept in the frozen image),
/// otherwise the baseline.
fn fallback(paths: &Paths) -> Option<(Picture, PathBuf)> {
    if paths.machine_data_dir != paths.data_dir {
        let machine = State::load(&paths.machine_data_dir.join("state.json"));
        if let (Some(p), Some(f)) = (machine.current, machine.current_file) {
            if is_usable(&f) {
                return Some((p, f));
            }
        }
    }
    baseline(paths)
}

/// Part of the file name of pictures with a caption; changed whenever the
/// caption's look changes, so older renderings are not reused.
const CAPTION_STYLE: &str = "caption3";

/// The file to put on screen: the picture itself, or a copy with its title
/// written into it when that is switched on (falls back to the picture).
fn display_image(cfg: &Config, paths: &Paths, picture: &Picture, file: &Path) -> PathBuf {
    if !cfg.caption || picture.title.is_empty() {
        return file.to_path_buf();
    }
    let corner = match cfg.caption_position {
        crate::Corner::BottomRight => "br",
        crate::Corner::BottomLeft => "bl",
        crate::Corner::TopRight => "tr",
        crate::Corner::TopLeft => "tl",
    };
    let out = paths.images_dir().join(format!(
        "{}.{CAPTION_STYLE}-{corner}.jpg",
        picture.file_stem()
    ));
    if is_usable(&out) || crate::caption::render(file, &out, picture, cfg.caption_position).is_ok()
    {
        out
    } else {
        file.to_path_buf()
    }
}

/// Folder for kept copies: Pictures/Chirp Wallpaper.
pub fn copies_dir() -> PathBuf {
    dirs::picture_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Pictures")))
        .unwrap_or_else(std::env::temp_dir)
        .join("Chirp Wallpaper")
}

/// Keep a copy as "2026-11-22 Title.jpg".
fn save_copy(picture: &Picture, file: &Path) -> Result<PathBuf> {
    let dir = copies_dir();
    std::fs::create_dir_all(&dir)?;
    let title: String = picture
        .title
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let title = match title.trim() {
        "" => picture.file_stem(),
        t => t.to_string(),
    };
    let name = format!("{} {title}.jpg", picture.date);
    let dest = dir.join(name);
    if !dest.exists() {
        std::fs::copy(file, &dest)?;
    }
    Ok(dest)
}

fn set_screens(cfg: &Config, platform: &dyn Platform, file: &Path) -> Vec<(Target, String)> {
    let mut warnings = Vec::new();
    if cfg.desktop {
        if let Err(e) = platform.set_desktop(file, &cfg.layout()) {
            warnings.push((Target::Desktop, e.to_string()));
        }
    }
    if cfg.lockscreen {
        if let Err(e) = platform.set_lockscreen(file) {
            warnings.push((Target::LockScreen, e.to_string()));
        }
    }
    warnings
}

/// Make sure the picture is on disk: reuse own or machine cache, else download.
fn ensure_image(paths: &Paths, picture: &Picture, download: DownloadFn) -> Result<PathBuf> {
    let file = paths.image_file(picture);
    if is_usable(&file) {
        return Ok(file);
    }
    std::fs::create_dir_all(paths.images_dir())?;
    let shared = paths.shared_image_file(picture);
    if shared != file && is_usable(&shared) {
        std::fs::copy(&shared, &file)?;
        return Ok(file);
    }
    let part = file.with_extension("jpg.part");
    let mut result = download(&picture.image_url, &part);
    if result.is_err() {
        if let Some(fallback) = &picture.fallback_url {
            result = download(fallback, &part);
        }
    }
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    if !looks_like_image(&part) {
        let _ = std::fs::remove_file(&part);
        return Err(Error::Format("downloaded file is not a picture".into()));
    }
    std::fs::rename(&part, &file)?;
    Ok(file)
}

/// Download missing history previews. Called after a picture was set, so a
/// slow connection never delays the new picture itself.
pub fn complete_history(paths: &Paths) {
    let agent = crate::bing::agent();
    let download = |url: &str, dest: &Path| -> Result<()> {
        let mut file = std::fs::File::create(dest)?;
        crate::bing::download(&agent, url, &mut file).map(|_| ())
    };
    complete_history_with(paths, &download);
}

pub fn complete_history_with(paths: &Paths, download: DownloadFn) {
    for item in history(paths) {
        fetch_thumb(paths, &item.picture, download);
    }
}

/// Download the small preview; failures only mean the gallery shows the big picture.
fn fetch_thumb(paths: &Paths, picture: &Picture, download: DownloadFn) {
    let Some(url) = &picture.thumb_url else {
        return;
    };
    let file = paths.thumb_file(picture);
    if is_usable(&file) {
        return;
    }
    let part = file.with_extension("part");
    if download(url, &part).is_ok() && looks_like_image(&part) {
        let _ = std::fs::rename(&part, &file);
    } else {
        let _ = std::fs::remove_file(&part);
    }
}

/// One picture in the local history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedPicture {
    pub picture: Picture,
    pub image: PathBuf,
    /// Small preview if available, otherwise the image itself.
    pub thumb: PathBuf,
}

/// Pictures in the cache, newest first.
pub fn history(paths: &Paths) -> Vec<CachedPicture> {
    let Ok(entries) = std::fs::read_dir(paths.images_dir()) else {
        return Vec::new();
    };
    let mut list: Vec<CachedPicture> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|meta| {
            let picture = read_picture(&meta)?;
            let image = paths.image_file(&picture);
            if !is_usable(&image) {
                return None;
            }
            let thumb = paths.thumb_file(&picture);
            let thumb = if is_usable(&thumb) {
                thumb
            } else {
                image.clone()
            };
            Some(CachedPicture {
                picture,
                image,
                thumb,
            })
        })
        .collect();
    list.sort_by(|a, b| {
        b.picture
            .date
            .cmp(&a.picture.date)
            .then(a.picture.id.cmp(&b.picture.id))
    });
    list
}

/// Set the current picture again, e.g. after changing placement or caption.
pub fn reapply(
    cfg: &Config,
    paths: &Paths,
    platform: &dyn Platform,
) -> Result<Vec<(Target, String)>> {
    let state = State::load(&paths.state_file());
    let (Some(picture), Some(file)) = (state.current, state.current_file) else {
        return Ok(Vec::new());
    };
    let shown = display_image(cfg, paths, &picture, &file);
    Ok(set_screens(cfg, platform, &shown))
}

/// Set a picture from the history and remember it as current.
pub fn use_cached(
    cfg: &Config,
    paths: &Paths,
    platform: &dyn Platform,
    item: &CachedPicture,
) -> Result<Vec<(Target, String)>> {
    let shown = display_image(cfg, paths, &item.picture, &item.image);
    let warnings = set_screens(cfg, platform, &shown);
    let enabled = usize::from(cfg.desktop) + usize::from(cfg.lockscreen);
    if enabled > 0 && warnings.len() == enabled {
        return Err(Error::Platform(warnings[0].1.clone()));
    }
    let mut state = State::load(&paths.state_file());
    state.current = Some(item.picture.clone());
    state.current_file = Some(item.image.clone());
    state.save(&paths.state_file())?;
    Ok(warnings)
}

fn is_usable(file: &Path) -> bool {
    std::fs::metadata(file).is_ok_and(|m| m.len() > 0)
}

/// JPEG, PNG or WebP magic bytes.
fn looks_like_image(file: &Path) -> bool {
    let mut head = [0u8; 12];
    let Ok(mut f) = std::fs::File::open(file) else {
        return false;
    };
    if std::io::Read::read_exact(&mut f, &mut head).is_err() {
        return false;
    }
    head.starts_with(&[0xFF, 0xD8, 0xFF])
        || head.starts_with(&[0x89, b'P', b'N', b'G'])
        || (head.starts_with(b"RIFF") && &head[8..12] == b"WEBP")
}

/// Delete cached pictures older than `keep_days`, never the current one.
fn prune(paths: &Paths, keep_days: u32, current: &Path) {
    let Ok(entries) = std::fs::read_dir(paths.images_dir()) else {
        return;
    };
    let limit = Duration::from_secs(u64::from(keep_days.max(1)) * 86_400);
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if !name.ends_with(".jpg")
            || name.ends_with(".thumb.jpg")
            || name.contains(".caption")
            || path == current
        {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > limit);
        if old {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(path.with_extension("json"));
            let _ = std::fs::remove_file(path.with_extension("thumb.jpg"));
            for style in ["caption", "caption2", CAPTION_STYLE] {
                for corner in ["br", "bl", "tr", "tl"] {
                    let _ =
                        std::fs::remove_file(path.with_extension(format!("{style}-{corner}.jpg")));
                }
            }
        }
    }
}

/// The baseline picture and its file, if one was saved.
pub fn baseline(paths: &Paths) -> Option<(Picture, PathBuf)> {
    paths
        .baseline_candidates()
        .into_iter()
        .find_map(|(img, meta)| {
            let pic = read_picture(&meta)?;
            is_usable(&img).then_some((pic, img))
        })
}

/// Save the current picture as baseline ("seal" while preparing a machine).
pub fn seal(paths: &Paths) -> Result<Picture> {
    let state = State::load(&paths.state_file());
    let (Some(picture), Some(file)) = (state.current, state.current_file) else {
        return Err(Error::Config("no picture has been set yet".into()));
    };
    std::fs::create_dir_all(&paths.data_dir)?;
    std::fs::copy(&file, paths.baseline_image())?;
    write_json(&paths.baseline_meta(), &picture)?;
    Ok(picture)
}

/// Use a picture of one's own as baseline (e.g. a school logo).
pub fn seal_custom(paths: &Paths, image: &Path, title: &str) -> Result<Picture> {
    if !looks_like_image(image) {
        return Err(Error::Format(format!(
            "{} is not a JPEG, PNG or WebP picture",
            image.display()
        )));
    }
    std::fs::create_dir_all(&paths.data_dir)?;
    std::fs::copy(image, paths.baseline_image())?;
    let picture = Picture {
        id: format!("custom-{}", crate::today()),
        source: "custom".into(),
        market: String::new(),
        date: crate::today(),
        title: title.into(),
        caption: String::new(),
        copyright: String::new(),
        description: None,
        info_url: None,
        image_url: String::new(),
        fallback_url: None,
        thumb_url: None,
        note: None,
    };
    write_json(&paths.baseline_meta(), &picture)?;
    Ok(picture)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const JPEG: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F', 0, 1, 1,
    ];

    #[derive(Default)]
    struct FakePlatform {
        desktop: RefCell<Vec<PathBuf>>,
        lock: RefCell<Vec<PathBuf>>,
        fail_lock: bool,
    }

    impl Platform for FakePlatform {
        fn set_desktop(&self, image: &Path, _layout: &Layout) -> Result<()> {
            self.desktop.borrow_mut().push(image.into());
            Ok(())
        }
        fn set_lockscreen(&self, image: &Path) -> Result<()> {
            if self.fail_lock {
                return Err(Error::Platform("lock screen blocked by policy".into()));
            }
            self.lock.borrow_mut().push(image.into());
            Ok(())
        }
    }

    fn sample(date: &str) -> Picture {
        Picture {
            id: format!("bing-de-DE-{date}"),
            source: "bing".into(),
            market: "de-DE".into(),
            date: date.into(),
            title: "Möwen über den Hügeln".into(),
            caption: "Hügel".into(),
            copyright: "© Beispiel".into(),
            description: None,
            info_url: None,
            image_url: "https://example.invalid/uhd.jpg".into(),
            fallback_url: Some("https://example.invalid/fhd.jpg".into()),
            thumb_url: None,
            note: None,
        }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("chirp-apply-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_jpeg(_url: &str, dest: &Path) -> Result<()> {
        std::fs::write(dest, JPEG)?;
        Ok(())
    }

    #[test]
    fn sets_new_picture_and_remembers_it() {
        let dir = temp("new");
        let paths = Paths::in_dir(&dir);
        let platform = FakePlatform::default();
        let fetch = |_: &str, _: Resolution| Ok(sample("2026-11-22"));
        let out = apply_with(
            &Config::default(),
            &paths,
            &platform,
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &fetch,
            &write_jpeg,
        )
        .unwrap();
        assert!(matches!(out, Outcome::Updated { .. }));
        assert_eq!(platform.desktop.borrow().len(), 1);
        assert_eq!(platform.lock.borrow().len(), 1);
        let state = State::load(&paths.state_file());
        assert_eq!(state.current.unwrap().id, "bing-de-DE-2026-11-22");
        assert!(state.last_error.is_none());
        assert!(paths.meta_file(&sample("2026-11-22")).is_file());

        let again = apply_with(
            &Config::default(),
            &paths,
            &platform,
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &fetch,
            &write_jpeg,
        )
        .unwrap();
        assert!(matches!(again, Outcome::AlreadyCurrent { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn offline_keeps_current_picture() {
        let dir = temp("offline");
        let paths = Paths::in_dir(&dir);
        let platform = FakePlatform::default();
        let ok = |_: &str, _: Resolution| Ok(sample("2026-11-21"));
        apply_with(
            &Config::default(),
            &paths,
            &platform,
            "de-DE",
            "2026-11-21",
            Trigger::Manual,
            &ok,
            &write_jpeg,
        )
        .unwrap();

        let offline = |_: &str, _: Resolution| Err(Error::Network("dns error".into()));
        let out = apply_with(
            &Config::default(),
            &paths,
            &platform,
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &offline,
            &write_jpeg,
        )
        .unwrap();
        match out {
            Outcome::Unchanged { reason, kept } => {
                assert!(reason.contains("dns error"));
                assert_eq!(kept.unwrap().date, "2026-11-21");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(platform.desktop.borrow().len(), 1, "screen must not change");
        let state = State::load(&paths.state_file());
        assert!(state.last_error.is_some());
        assert!(state.offline, "a network error marks the state as offline");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn offline_on_fresh_machine_reports_baseline() {
        let dir = temp("baseline");
        let paths = Paths::in_dir(&dir);
        std::fs::create_dir_all(&paths.machine_data_dir).unwrap();
        std::fs::write(paths.machine_data_dir.join("baseline.jpg"), JPEG).unwrap();
        write_json(
            &paths.machine_data_dir.join("baseline.json"),
            &sample("2026-09-01"),
        )
        .unwrap();
        let offline = |_: &str, _: Resolution| Err(Error::Network("timeout".into()));
        let out = apply_with(
            &Config::default(),
            &paths,
            &FakePlatform::default(),
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &offline,
            &write_jpeg,
        )
        .unwrap();
        match out {
            Outcome::Unchanged { kept, .. } => assert_eq!(kept.unwrap().date, "2026-09-01"),
            other => panic!("unexpected {other:?}"),
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_account_offline_gets_the_computers_picture() {
        let dir = temp("freshuser");
        let paths = Paths::in_dir(&dir);
        // The start-up task (machine scope) downloaded a picture earlier.
        let machine_img = paths.machine_data_dir.join("images/m.jpg");
        std::fs::create_dir_all(machine_img.parent().unwrap()).unwrap();
        std::fs::write(&machine_img, JPEG).unwrap();
        let machine_state = State {
            current: Some(sample("2026-11-20")),
            current_file: Some(machine_img.clone()),
            ..State::default()
        };
        machine_state
            .save(&paths.machine_data_dir.join("state.json"))
            .unwrap();

        let platform = FakePlatform::default();
        let offline = |_: &str, _: Resolution| Err(Error::Network("offline".into()));
        let out = apply_with(
            &Config::default(),
            &paths,
            &platform,
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &offline,
            &write_jpeg,
        )
        .unwrap();
        match out {
            Outcome::Unchanged { kept, .. } => assert_eq!(kept.unwrap().date, "2026-11-20"),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(platform.desktop.borrow().as_slice(), [machine_img]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn edge(id: &str, date: &str) -> Picture {
        Picture {
            id: format!("edge-{id}"),
            source: "edge".into(),
            title: String::new(),
            caption: String::new(),
            copyright: "© Getty Images".into(),
            ..sample(date)
        }
    }

    #[test]
    fn edge_picture_changes_only_when_edge_shows_another_one() {
        let dir = temp("edge-daily");
        let paths = Paths::in_dir(&dir);
        let cfg = Config {
            source: crate::Source::Edge,
            ..Config::default()
        };
        let platform = FakePlatform::default();
        let run = |id: &'static str, date: &'static str| {
            let fetch = move |_: &str, _: Resolution| Ok(edge(id, date));
            apply_with(
                &cfg,
                &paths,
                &platform,
                "de-DE",
                date,
                Trigger::Automatic,
                &fetch,
                &write_jpeg,
            )
            .unwrap()
        };
        assert!(matches!(run("A", "2026-11-26"), Outcome::Updated { .. }));
        // Next day, Edge still shows the same picture: nothing changes.
        assert!(matches!(
            run("A", "2026-11-27"),
            Outcome::AlreadyCurrent { .. }
        ));
        assert_eq!(platform.desktop.borrow().len(), 1);
        // Edge shows a new one: it is set.
        assert!(matches!(run("B", "2026-11-28"), Outcome::Updated { .. }));
        assert_eq!(platform.desktop.borrow().len(), 2);
        let state = State::load(&paths.state_file());
        assert_eq!(state.current.unwrap().id, "edge-B");
        assert_eq!(history(&paths).len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn untitled_pictures_get_no_caption() {
        let dir = temp("edge-caption");
        let paths = Paths::in_dir(&dir);
        let cfg = Config {
            caption: true,
            save_copies: false,
            ..Config::default()
        };
        let platform = FakePlatform::default();
        let fetch = |_: &str, _: Resolution| Ok(edge("A", "2026-11-26"));
        apply_with(
            &cfg,
            &paths,
            &platform,
            "de-DE",
            "2026-11-26",
            Trigger::Manual,
            &fetch,
            &write_jpeg,
        )
        .unwrap();
        let shown = platform.desktop.borrow()[0].clone();
        assert!(shown.to_string_lossy().ends_with("edge-A.jpg"), "{shown:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn colour_needs_no_download() {
        let dir = temp("colour");
        let paths = Paths::in_dir(&dir);
        let cfg = Config {
            source: crate::Source::Color,
            color: "#0063B1".into(),
            ..Config::default()
        };
        let platform = FakePlatform::default();
        let fetch = |_: &str, _: Resolution| -> Result<Picture> { panic!("must not fetch") };
        let no_dl = |_: &str, _: &Path| -> Result<()> { panic!("must not download") };
        let out = apply_with(
            &cfg,
            &paths,
            &platform,
            "de-DE",
            "2026-11-29",
            Trigger::Manual,
            &fetch,
            &no_dl,
        )
        .unwrap();
        assert!(matches!(out, Outcome::Updated { .. }));
        let shown = platform.desktop.borrow()[0].clone();
        let img = image::open(&shown).unwrap().to_rgb8();
        assert_eq!(img.get_pixel(10, 10).0, [0x00, 0x63, 0xB1]);
        assert_eq!(platform.lock.borrow()[0], shown);
        // An hourly check leaves it alone.
        let again = apply_with(
            &cfg,
            &paths,
            &platform,
            "de-DE",
            "2026-11-30",
            Trigger::Automatic,
            &fetch,
            &no_dl,
        )
        .unwrap();
        assert!(matches!(again, Outcome::AlreadyCurrent { .. }));
        assert_eq!(platform.desktop.borrow().len(), 1);
        // Back to Bing: the next check sets the picture of the day.
        let bing = Config::default();
        let today = |_: &str, _: Resolution| Ok(sample("2026-11-30"));
        let out = apply_with(
            &bing,
            &paths,
            &platform,
            "de-DE",
            "2026-11-30",
            Trigger::Automatic,
            &today,
            &write_jpeg,
        )
        .unwrap();
        assert!(matches!(out, Outcome::Updated { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn own_picture_is_copied_and_set() {
        let dir = temp("own");
        let paths = Paths::in_dir(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("logo.png");
        image::RgbImage::from_pixel(64, 36, image::Rgb([200, 10, 10]))
            .save(&original)
            .unwrap();
        let kept = import_picture(&original, &dir.join("conf")).unwrap();
        std::fs::remove_file(&original).unwrap();
        let cfg = Config {
            source: crate::Source::Picture,
            picture: Some(kept.to_string_lossy().to_string()),
            caption: true,
            ..Config::default()
        };
        let platform = FakePlatform::default();
        let fetch = |_: &str, _: Resolution| -> Result<Picture> { panic!("must not fetch") };
        let out = apply_with(
            &cfg,
            &paths,
            &platform,
            "de-DE",
            "2026-11-29",
            Trigger::Manual,
            &fetch,
            &write_jpeg,
        )
        .unwrap();
        let Outcome::Updated { picture, .. } = out else {
            panic!("{out:?}")
        };
        assert_eq!(picture.source, "picture");
        // No caption: the picture has no title.
        let shown = platform.desktop.borrow()[0].clone();
        assert!(!shown.to_string_lossy().contains("caption"));
        assert!(image::open(&shown).unwrap().to_rgb8().get_pixel(5, 5).0[0] > 180);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_own_picture_changes_nothing() {
        let dir = temp("own-missing");
        let paths = Paths::in_dir(&dir);
        let cfg = Config {
            source: crate::Source::Picture,
            picture: Some(dir.join("gone.jpg").to_string_lossy().to_string()),
            ..Config::default()
        };
        let platform = FakePlatform::default();
        let fetch = |_: &str, _: Resolution| -> Result<Picture> { panic!("must not fetch") };
        let out = apply_with(
            &cfg,
            &paths,
            &platform,
            "de-DE",
            "2026-11-29",
            Trigger::Manual,
            &fetch,
            &write_jpeg,
        )
        .unwrap();
        assert!(matches!(out, Outcome::Unchanged { .. }));
        assert!(platform.desktop.borrow().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn held_until_restart_changes_nothing() {
        let dir = temp("held");
        let paths = Paths::in_dir(&dir);
        let boot = crate::boot_time();
        assert!(
            boot.is_some(),
            "the start time must be known on Linux and Windows"
        );
        let cfg = Config {
            hold_boot: boot,
            ..Config::default()
        };
        let platform = FakePlatform::default();
        let fetch = |_: &str, _: Resolution| -> Result<Picture> { panic!("must not fetch") };
        for trigger in [Trigger::Automatic, Trigger::Manual] {
            let out = apply_with(
                &cfg,
                &paths,
                &platform,
                "de-DE",
                "2026-11-29",
                trigger,
                &fetch,
                &write_jpeg,
            )
            .unwrap();
            assert_eq!(out, Outcome::Held);
        }
        assert!(platform.desktop.borrow().is_empty());
        // After a restart (another start time) it works again.
        let restarted = Config {
            hold_boot: boot.map(|b| b - 86_400),
            ..Config::default()
        };
        let today = |_: &str, _: Resolution| Ok(sample("2026-11-29"));
        let out = apply_with(
            &restarted,
            &paths,
            &platform,
            "de-DE",
            "2026-11-29",
            Trigger::Automatic,
            &today,
            &write_jpeg,
        )
        .unwrap();
        assert!(matches!(out, Outcome::Updated { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn caption_is_written_into_a_copy() {
        let dir = temp("caption");
        let paths = Paths::in_dir(&dir);
        let real_jpeg = |_: &str, dest: &Path| -> Result<()> {
            image::RgbImage::from_pixel(640, 360, image::Rgb([120, 160, 200]))
                .save_with_format(dest, image::ImageFormat::Jpeg)
                .map_err(|e| Error::Format(e.to_string()))
        };
        let cfg = Config {
            caption: true,
            ..Config::default()
        };
        let platform = FakePlatform::default();
        let fetch = |_: &str, _: Resolution| Ok(sample("2026-11-22"));
        apply_with(
            &cfg,
            &paths,
            &platform,
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &fetch,
            &real_jpeg,
        )
        .unwrap();
        let shown = platform.desktop.borrow()[0].clone();
        assert!(
            shown.to_string_lossy().ends_with(".caption3-br.jpg"),
            "{shown:?}"
        );
        // The app keeps showing the original picture.
        let state = State::load(&paths.state_file());
        assert!(state
            .current_file
            .unwrap()
            .to_string_lossy()
            .ends_with("2026-11-22.jpg"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hourly_check_keeps_a_picture_chosen_from_history() {
        let dir = temp("keepchoice");
        let paths = Paths::in_dir(&dir);
        let platform = FakePlatform::default();
        for d in ["2026-11-21", "2026-11-22"] {
            let fetch = move |_: &str, _: Resolution| Ok(sample(d));
            apply_with(
                &Config::default(),
                &paths,
                &platform,
                "de-DE",
                d,
                Trigger::Automatic,
                &fetch,
                &write_jpeg,
            )
            .unwrap();
        }
        let older = history(&paths)
            .into_iter()
            .find(|c| c.picture.date == "2026-11-21")
            .unwrap();
        use_cached(&Config::default(), &paths, &platform, &older).unwrap();
        let set_before = platform.desktop.borrow().len();

        // Hourly check, same picture of the day: the chosen picture stays.
        let today = |_: &str, _: Resolution| Ok(sample("2026-11-22"));
        let out = apply_with(
            &Config::default(),
            &paths,
            &platform,
            "de-DE",
            "2026-11-22",
            Trigger::Automatic,
            &today,
            &write_jpeg,
        )
        .unwrap();
        assert!(matches!(out, Outcome::AlreadyCurrent { .. }));
        assert_eq!(platform.desktop.borrow().len(), set_before);
        assert_eq!(
            State::load(&paths.state_file()).current.unwrap().date,
            "2026-11-21"
        );

        // "Update now" brings today's picture back.
        apply_with(
            &Config::default(),
            &paths,
            &platform,
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &today,
            &write_jpeg,
        )
        .unwrap();
        assert_eq!(
            State::load(&paths.state_file()).current.unwrap().date,
            "2026-11-22"
        );

        // The next day's picture replaces the choice automatically.
        let tomorrow = |_: &str, _: Resolution| Ok(sample("2026-11-23"));
        let out = apply_with(
            &Config::default(),
            &paths,
            &platform,
            "de-DE",
            "2026-11-23",
            Trigger::Automatic,
            &tomorrow,
            &write_jpeg,
        )
        .unwrap();
        assert!(matches!(out, Outcome::Updated { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn falls_back_to_full_hd() {
        let dir = temp("fallback");
        let paths = Paths::in_dir(&dir);
        let fetch = |_: &str, _: Resolution| Ok(sample("2026-11-22"));
        let tried = RefCell::new(Vec::new());
        let dl = |url: &str, dest: &Path| -> Result<()> {
            tried.borrow_mut().push(url.to_string());
            if url.contains("uhd") {
                return Err(Error::Network("HTTP 404".into()));
            }
            write_jpeg(url, dest)
        };
        let out = apply_with(
            &Config::default(),
            &paths,
            &FakePlatform::default(),
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &fetch,
            &dl,
        )
        .unwrap();
        assert!(matches!(out, Outcome::Updated { .. }));
        assert_eq!(tried.borrow().len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_non_images() {
        let dir = temp("html");
        let paths = Paths::in_dir(&dir);
        let fetch = |_: &str, _: Resolution| Ok(sample("2026-11-22"));
        let html = |_: &str, dest: &Path| -> Result<()> {
            std::fs::write(dest, b"<html>captive portal</html>")?;
            Ok(())
        };
        let out = apply_with(
            &Config::default(),
            &paths,
            &FakePlatform::default(),
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &fetch,
            &html,
        )
        .unwrap();
        assert!(matches!(out, Outcome::Unchanged { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn uses_machine_cache_without_download() {
        let dir = temp("shared");
        let paths = Paths::in_dir(&dir);
        let pic = sample("2026-11-22");
        let shared = paths.shared_image_file(&pic);
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        std::fs::write(&shared, JPEG).unwrap();
        let fetch = |_: &str, _: Resolution| Ok(sample("2026-11-22"));
        let no_dl = |_: &str, _: &Path| -> Result<()> { panic!("must not download") };
        let out = apply_with(
            &Config::default(),
            &paths,
            &FakePlatform::default(),
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &fetch,
            &no_dl,
        )
        .unwrap();
        assert!(matches!(out, Outcome::Updated { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lock_screen_failure_is_a_warning() {
        let dir = temp("lockfail");
        let paths = Paths::in_dir(&dir);
        let platform = FakePlatform {
            fail_lock: true,
            ..Default::default()
        };
        let fetch = |_: &str, _: Resolution| Ok(sample("2026-11-22"));
        let out = apply_with(
            &Config::default(),
            &paths,
            &platform,
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &fetch,
            &write_jpeg,
        )
        .unwrap();
        match out {
            Outcome::Updated { warnings, .. } => assert_eq!(warnings[0].0, Target::LockScreen),
            other => panic!("unexpected {other:?}"),
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn paused_does_nothing() {
        let dir = temp("paused");
        let paths = Paths::in_dir(&dir);
        let cfg = Config {
            paused_until: Some("2026-12-01".into()),
            ..Config::default()
        };
        let fetch = |_: &str, _: Resolution| -> Result<Picture> { panic!("must not fetch") };
        let out = apply_with(
            &cfg,
            &paths,
            &FakePlatform::default(),
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &fetch,
            &write_jpeg,
        )
        .unwrap();
        assert_eq!(
            out,
            Outcome::Paused {
                until: "2026-12-01".into()
            }
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn history_lists_cached_pictures_newest_first() {
        let dir = temp("history");
        let paths = Paths::in_dir(&dir);
        for date in ["2026-11-20", "2026-11-22", "2026-11-21"] {
            let fetch = move |_: &str, _: Resolution| {
                let mut p = sample(date);
                p.thumb_url = Some("https://example.invalid/thumb.jpg".into());
                Ok(p)
            };
            apply_with(
                &Config::default(),
                &paths,
                &FakePlatform::default(),
                "de-DE",
                date,
                Trigger::Manual,
                &fetch,
                &write_jpeg,
            )
            .unwrap();
        }
        complete_history_with(&paths, &write_jpeg);
        let list = history(&paths);
        let dates: Vec<&str> = list.iter().map(|c| c.picture.date.as_str()).collect();
        assert_eq!(dates, ["2026-11-22", "2026-11-21", "2026-11-20"]);
        assert!(list[0].thumb.to_string_lossy().ends_with(".thumb.jpg"));

        let platform = FakePlatform::default();
        use_cached(&Config::default(), &paths, &platform, &list[2]).unwrap();
        assert_eq!(
            State::load(&paths.state_file()).current.unwrap().date,
            "2026-11-20"
        );
        assert_eq!(platform.desktop.borrow().len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn seal_copies_current_picture() {
        let dir = temp("seal");
        let paths = Paths::in_dir(&dir);
        let fetch = |_: &str, _: Resolution| Ok(sample("2026-11-22"));
        apply_with(
            &Config::default(),
            &paths,
            &FakePlatform::default(),
            "de-DE",
            "2026-11-22",
            Trigger::Manual,
            &fetch,
            &write_jpeg,
        )
        .unwrap();
        let sealed = seal(&paths).unwrap();
        assert_eq!(sealed.date, "2026-11-22");
        let (pic, img) = baseline(&paths).unwrap();
        assert_eq!(pic.id, sealed.id);
        assert!(img.is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
