//! The installed version (Inno Setup): set up for all users, the SYSTEM task
//! and machine-wide picture settings.
//!
//! The installer runs `--setup-machine` after copying the program: it writes
//! what is shown into the machine-wide settings, registers a start-up task
//! running as SYSTEM (`--apply-machine`: download into ProgramData, set the
//! lock screen for everyone) and starts the app hidden at every user's
//! sign-in (`--background`). Uninstalling runs `--remove-machine`.
//! Changing what is shown later runs `--save-machine` with administrator rights.

use chirp_core::apply::seal;
use chirp_core::{Config, Paths, Resolution, Source, PICTURE_KEYS};
use chirp_native::{platform, NativePlatform};

/// Run by the SYSTEM task. Returns the process exit code.
pub fn apply_machine() -> i32 {
    let paths = Paths::machine();
    let Ok(mut cfg) = Config::load(&paths.config_files) else {
        return 1;
    };
    cfg.desktop = false;
    let market = cfg.resolved_market(sys_locale::get_locale().as_deref());
    match chirp_core::apply(
        &cfg,
        &paths,
        &NativePlatform::new(true),
        &market,
        chirp_core::Trigger::Automatic,
    ) {
        Ok(chirp_core::Outcome::Unchanged { .. }) => 2,
        Ok(_) => 0,
        Err(_) => 1,
    }
}

/// The value after `name` on the command line.
fn value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// Command line for what is shown: `--source`, `--market`, `--resolution`,
/// `--color`, `--picture`, `--hold`. Used by the installer and the app.
pub fn picture_args(cfg: &Config, picture: Option<&str>, hold: bool) -> Vec<String> {
    let mut args = vec![
        "--source".to_string(),
        cfg.source.name().to_string(),
        "--market".to_string(),
        cfg.market.clone(),
        "--resolution".to_string(),
        match cfg.resolution {
            Resolution::Uhd => "uhd".into(),
            Resolution::FullHd => "1080p".into(),
        },
        "--color".to_string(),
        cfg.color.clone(),
    ];
    if let Some(p) = picture {
        args.push("--picture".into());
        args.push(p.into());
    }
    if hold {
        args.push("--hold".into());
    }
    args
}

/// Write what is shown into the machine-wide settings.
fn write_picture_settings(args: &[String]) -> Result<Config, String> {
    let paths = Paths::machine();
    let mut cfg = Config::load(&[&paths.config_file]).unwrap_or_default();
    if let Some(s) = value(args, "--source") {
        cfg.source = Source::from_name(&s).ok_or_else(|| format!("unknown source {s}"))?;
    }
    if let Some(m) = value(args, "--market") {
        cfg.market = m;
    }
    if let Some(r) = value(args, "--resolution") {
        cfg.resolution = if r == "1080p" {
            Resolution::FullHd
        } else {
            Resolution::Uhd
        };
    }
    if let Some(c) = value(args, "--color") {
        if chirp_core::config::parse_color(&c).is_none() {
            return Err(format!("unknown colour {c}"));
        }
        cfg.color = c;
    }
    if let Some(p) = value(args, "--picture") {
        let dir = paths.config_file.parent().unwrap_or(&paths.data_dir);
        let kept = chirp_core::import_picture(p.as_ref(), dir).map_err(|e| e.to_string())?;
        cfg.picture = Some(kept.to_string_lossy().to_string());
    }
    cfg.hold_boot = if args.iter().any(|a| a == "--hold") {
        chirp_core::boot_time()
    } else {
        None
    };
    cfg.save_keys(&paths.config_file, PICTURE_KEYS)
        .map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// Set the lock screen for everyone from the machine settings (unless held).
fn apply_lockscreen(cfg: &Config, trigger: chirp_core::Trigger) {
    let mut run_cfg = Config::load(&Paths::machine().config_files).unwrap_or_else(|_| cfg.clone());
    run_cfg.desktop = false;
    let market = run_cfg.resolved_market(sys_locale::get_locale().as_deref());
    let _ = chirp_core::apply(
        &run_cfg,
        &Paths::machine(),
        &NativePlatform::new(true),
        &market,
        trigger,
    );
}

fn report(result: Result<(), String>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => {
            let _ = std::fs::write(std::env::temp_dir().join("chirp-setup-error.txt"), e);
            1
        }
    }
}

/// Run by the installer (as administrator) after copying the program.
pub fn setup_machine(args: &[String]) -> i32 {
    report(setup(args))
}

fn setup(args: &[String]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let cfg = write_picture_settings(args)?;
    platform::register_machine_tasks(&platform::command_line(&exe, "--apply-machine"))
        .map_err(|e| e.to_string())?;
    platform::set_autostart(true, Some(&platform::command_line(&exe, "--background")))
        .map_err(|e| e.to_string())?;
    // Set the lock screen now and keep the picture for days without internet.
    apply_lockscreen(&cfg, chirp_core::Trigger::Manual);
    let _ = seal(&Paths::machine());
    Ok(())
}

/// Run with administrator rights from the app: change what is shown for everyone.
pub fn save_machine(args: &[String]) -> i32 {
    report(write_picture_settings(args).map(|cfg| {
        if cfg.hold_boot.is_none() {
            apply_lockscreen(&cfg, chirp_core::Trigger::Manual);
        }
    }))
}

/// Whether the installed version is set up on this computer.
pub fn is_set_up() -> bool {
    platform::autostart_command(true).is_some()
}

/// Run by the uninstaller: undo [`setup_machine`].
pub fn remove_machine() -> i32 {
    let _ = platform::remove_machine_tasks();
    let _ = platform::set_autostart(true, None);
    let _ = platform::remove_machine_lockscreen();
    let _ = std::fs::remove_dir_all(Paths::machine().data_dir);
    i32::from(is_set_up())
}

/// Remove everything this app stored for the signed-in user: pictures,
/// history, settings and autostart. The current background stays, Windows
/// keeps its own copy of it.
pub fn clear_user_data() {
    let paths = Paths::detect(false);
    let _ = platform::set_autostart(false, None);
    let _ = platform::remove_user_task();
    let _ = std::fs::remove_dir_all(&paths.data_dir);
    let _ = std::fs::remove_file(&paths.config_file);
    if let Some(dir) = paths.config_file.parent() {
        // Only removes the folder when it is empty, i.e. our own folder.
        let _ = std::fs::remove_dir(dir);
    }
}

/// Change what is shown for all users: asks for administrator rights.
/// Returns whether it worked.
pub fn save_elevated(args: &[String]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut all = vec!["--save-machine"];
    all.extend(args.iter().map(String::as_str));
    run_elevated(&exe, &all)
}

#[cfg(windows)]
fn run_elevated(exe: &std::path::Path, args: &[&str]) -> bool {
    runas::Command::new(exe)
        .args(args)
        .gui(true)
        .show(false)
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(windows))]
fn run_elevated(_exe: &std::path::Path, _args: &[&str]) -> bool {
    false
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn clear_user_data_removes_everything_of_this_user() {
        // A private home, so the test never touches real files.
        let home = std::env::temp_dir().join(format!("chirp-clear-{}", std::process::id()));
        let data = home.join("data");
        let config = home.join("config");
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_DATA_HOME", &data);
        std::env::set_var("XDG_CONFIG_HOME", &config);

        let paths = Paths::user();
        std::fs::create_dir_all(paths.images_dir()).unwrap();
        std::fs::write(paths.images_dir().join("x.jpg"), b"x").unwrap();
        std::fs::write(paths.state_file(), b"{}").unwrap();
        Config::default().save(&paths.config_file).unwrap();
        platform::set_autostart(false, Some("chirp --background")).unwrap();
        assert!(platform::autostart_command(false).is_some());

        clear_user_data();

        assert!(!paths.data_dir.exists());
        assert!(!paths.config_file.exists());
        assert!(platform::autostart_command(false).is_none());
        std::fs::remove_dir_all(home).unwrap();
    }
}
