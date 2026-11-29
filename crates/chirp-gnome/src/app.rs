use adw::prelude::*;
use chirp_core::{
    history, CachedPicture, Config, Corner, Fit, Outcome, Paths, Picture, Resolution, State,
};
use chirp_native::{platform, ui, Localizer, NativePlatform};
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub const APP_ID: &str = "io.github.wi_wissen.ChirpWallpaper";
const WEBSITE: &str = "https://chirp-wallpaper.wi7.net/";
const SOURCE: &str = "https://github.com/wi-wissen/chirp-wallpaper";

const CSS: &str = "
.chirp-picture { border-radius: 12px; }
.chirp-thumb { border-radius: 8px; }
";

thread_local! {
    static HOLD: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
}

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let window: Rc<RefCell<Option<Rc<Ui>>>> = Rc::default();

    {
        let window = window.clone();
        app.connect_startup(move |app| {
            let provider = gtk::CssProvider::new();
            provider.load_from_string(CSS);
            if let Some(display) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            let ui = Ui::build(app);
            ui.refresh();
            set_hold(app, autostart_enabled());
            // First check shortly after start, then every hour.
            // CHIRP_DEMO=1 shows the stored pictures without loading new ones (screenshots).
            if std::env::var_os("CHIRP_DEMO").is_none() {
                let first = ui.clone();
                // Without any picture yet, start right away so the user sees it loading.
                let delay = if State::load(&paths().state_file()).current.is_some() {
                    3000
                } else {
                    300
                };
                glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
                    first.update(false)
                });
                // Every minute: check when a new day began, after sleep or
                // hibernation, or when the last check is an hour old.
                let ticker = ui.clone();
                let schedule =
                    RefCell::new(chirp_core::Schedule::new(std::time::SystemTime::now()));
                glib::timeout_add_seconds_local(60, move || {
                    if schedule.borrow_mut().tick(std::time::SystemTime::now()) {
                        ticker.update(false);
                    }
                    glib::ControlFlow::Continue
                });
            }
            *window.borrow_mut() = Some(ui);
        });
    }

    app.connect_command_line(move |_app, cmdline| {
        let background = cmdline.arguments().iter().any(|a| a == "--background");
        if !background {
            if let Some(ui) = window.borrow().as_ref() {
                ui.window.present();
            }
        }
        glib::ExitCode::SUCCESS
    });

    app.run()
}

fn set_hold(app: &adw::Application, hold: bool) {
    HOLD.with(|h| {
        let mut h = h.borrow_mut();
        if hold && h.is_none() {
            *h = Some(app.hold());
        } else if !hold {
            *h = None;
        }
    });
}

fn autostart_enabled() -> bool {
    if crate::portal::in_flatpak() {
        crate::portal::autostart_enabled()
    } else {
        platform::autostart_command(false).is_some_and(|c| c.contains("--background"))
    }
}

/// gsettings outside a Flatpak, the wallpaper portal inside.
fn native_platform() -> Box<dyn chirp_core::Platform> {
    if crate::portal::in_flatpak() {
        Box::new(crate::portal::PortalPlatform)
    } else {
        Box::new(NativePlatform::new(false))
    }
}

fn set_autostart(enable: bool, reason: &str) -> Result<(), String> {
    if crate::portal::in_flatpak() {
        return crate::portal::request_autostart(enable, reason);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let cmd = platform::command_line(&exe, "--background");
    platform::set_autostart(false, enable.then_some(cmd.as_str())).map_err(|e| e.to_string())
}

fn paths() -> Paths {
    Paths::detect(false)
}

fn user_config() -> Config {
    Config::load(&[paths().config_file]).unwrap_or_default()
}

fn effective_config() -> Config {
    Config::load_for(&paths()).unwrap_or_default()
}

/// Raw RGB pixels decoded off the main thread.
struct Pixels {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl Pixels {
    fn texture(self) -> gdk::Texture {
        let stride = self.width as usize * 3;
        gdk::MemoryTexture::new(
            self.width as i32,
            self.height as i32,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(self.data),
            stride,
        )
        .upcast()
    }
}

fn decode(file: &Path, max: u32) -> Option<Pixels> {
    let img = image::open(file).ok()?;
    let img = if img.width() > max || img.height() > max {
        img.thumbnail(max, max)
    } else {
        img
    };
    let rgb = img.to_rgb8();
    Some(Pixels {
        width: rgb.width(),
        height: rgb.height(),
        data: rgb.into_raw(),
    })
}

struct Loaded {
    state: State,
    picture: Option<Pixels>,
    baseline: Option<Picture>,
    history: Vec<(CachedPicture, Option<Pixels>)>,
}

fn load(paths: &Paths) -> Loaded {
    let state = State::load(&paths.state_file());
    let picture = state.current_file.as_deref().and_then(|f| decode(f, 1600));
    let baseline = chirp_core::apply::baseline(paths).map(|(p, _)| p);
    let history = history(paths)
        .into_iter()
        .take(30)
        .map(|c| {
            let t = decode(&c.thumb, 480);
            (c, t)
        })
        .collect();
    Loaded {
        state,
        picture,
        baseline,
        history,
    }
}

pub struct Ui {
    l: Localizer,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    banner: adw::Banner,
    picture: gtk::Picture,
    spinner_box: gtk::Box,
    spinner_label: gtk::Label,
    waiting: RefCell<bool>,
    /// Whether this run has finished a check; earlier results are not shown before.
    checked: RefCell<bool>,
    retries: RefCell<usize>,
    has_current: RefCell<bool>,
    meta: gtk::Label,
    title: gtk::Label,
    caption: gtk::Label,
    copyright: gtk::Label,
    description: gtk::Label,
    baseline: gtk::Label,
    update_button: gtk::Button,
    more_button: gtk::Button,
    history: gtk::FlowBox,
    history_empty: gtk::Label,
    autostart: adw::SwitchRow,
    desktop: adw::SwitchRow,
    choices: Vec<gtk::CheckButton>,
    region: adw::ComboRow,
    resolution: adw::ComboRow,
    pause: adw::ComboRow,
    fit: adw::ComboRow,
    caption_switch: adw::SwitchRow,
    corner: adw::ComboRow,
    save_copies: adw::SwitchRow,
    picture_row: adw::ActionRow,
    color_row: adw::ActionRow,
    color_button: gtk::ColorDialogButton,
    save_status: gtk::Label,
    save_buttons: (gtk::Button, gtk::Button),
    /// A picture chosen in the settings, not saved yet.
    chosen_picture: RefCell<Option<PathBuf>>,
    current: RefCell<Option<Picture>>,
    current_file: RefCell<Option<PathBuf>>,
    items: RefCell<Vec<CachedPicture>>,
    busy: RefCell<bool>,
    loading: RefCell<bool>,
}

fn label(classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .css_classes(classes.iter().map(|c| c.to_string()).collect::<Vec<_>>())
        .build();
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l
}

impl Ui {
    fn build(app: &adw::Application) -> Rc<Ui> {
        let l = Localizer::new(None);
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Chirp Wallpaper")
            .icon_name(APP_ID)
            .default_width(window_size().0)
            .default_height(window_size().1)
            .build();

        let stack = adw::ViewStack::new();
        let header = adw::HeaderBar::new();
        let switcher = adw::ViewSwitcher::builder()
            .stack(&stack)
            .policy(adw::ViewSwitcherPolicy::Wide)
            .build();
        header.set_title_widget(Some(&switcher));
        let menu = gio::Menu::new();
        menu.append(Some(&l.t("nav-about", &[])), Some("app.about"));
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .primary(true)
            .build();
        header.pack_end(&menu_button);

        let banner = adw::Banner::new("");
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&stack));
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&banner);
        toolbar.set_content(Some(&toasts));
        window.set_content(Some(&toolbar));

        // Today
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .height_request(340)
            .css_classes(["chirp-picture", "card"])
            .build();
        picture.set_overflow(gtk::Overflow::Hidden);
        let meta = label(&["dim-label", "caption"]);
        let title = label(&["title-1"]);
        let caption = label(&[]);
        let copyright = label(&["dim-label", "caption"]);
        let description = label(&["body"]);
        for l in [&title, &caption, &copyright, &description] {
            l.set_selectable(true);
        }
        let baseline = label(&["dim-label", "caption"]);
        let update_button = gtk::Button::builder()
            .label(l.t("today-update", &[]))
            .css_classes(["pill", "suggested-action"])
            .build();
        let more_button = gtk::Button::builder()
            .label(l.t("label-more", &[]))
            .css_classes(["pill"])
            .build();
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        for b in [&update_button, &more_button] {
            buttons.append(b);
        }
        let today = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        let spinner = gtk::Spinner::builder()
            .spinning(true)
            .width_request(32)
            .height_request(32)
            .build();
        let spinner_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .height_request(340)
            .valign(gtk::Align::Center)
            .css_classes(["card"])
            .visible(false)
            .build();
        let spinner_label = gtk::Label::builder()
            .label(l.t("today-loading", &[]))
            .css_classes(["dim-label"])
            .build();
        spinner.set_vexpand(true);
        spinner.set_valign(gtk::Align::End);
        spinner_label.set_vexpand(true);
        spinner_label.set_valign(gtk::Align::Start);
        spinner_box.append(&spinner);
        spinner_box.append(&spinner_label);
        today.append(&spinner_box);
        today.append(&picture);
        let gap = gtk::Box::new(gtk::Orientation::Vertical, 0);
        gap.set_height_request(6);
        today.append(&gap);
        for w in [&meta, &title, &caption, &copyright] {
            today.append(w);
        }
        buttons.set_margin_top(8);
        buttons.set_margin_bottom(8);
        today.append(&buttons);
        today.append(&description);
        today.append(&baseline);
        stack.add_titled_with_icon(
            &scrolled(&clamp(&today, 860)),
            Some("today"),
            &l.t("nav-today", &[]),
            "image-x-generic-symbolic",
        );

        // History
        let history = gtk::FlowBox::builder()
            .max_children_per_line(3)
            .min_children_per_line(1)
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .row_spacing(12)
            .column_spacing(12)
            .build();
        let history_empty = gtk::Label::builder()
            .label(l.t("history-empty", &[]))
            .css_classes(["dim-label"])
            .build();
        let history_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        history_box.append(&history_empty);
        history_box.append(&history);
        stack.add_titled_with_icon(
            &scrolled(&clamp(&history_box, 1000)),
            Some("history"),
            &l.t("nav-history", &[]),
            "document-open-recent-symbolic",
        );

        // Settings
        let autostart = adw::SwitchRow::builder()
            .title(l.t("settings-autostart", &[]))
            .subtitle(l.t("settings-autostart-desc-gnome", &[]))
            .build();
        let desktop = adw::SwitchRow::builder()
            .title(l.t("settings-desktop", &[]))
            .build();
        let general = adw::PreferencesGroup::builder()
            .title(l.t("settings-general", &[]))
            .build();
        general.add(&autostart);
        general.add(&desktop);
        let mut region_names = vec![l.t("settings-region-auto", &[])];
        region_names.extend(ui::REGIONS.iter().map(|(_, n)| n.to_string()));
        let region = combo(
            &l.t("settings-region", &[]),
            &l.t("settings-region-desc", &[]),
            &region_names,
        );
        let resolution = combo(
            &l.t("settings-resolution", &[]),
            "",
            &["4K (UHD)".into(), "Full HD (1080p)".into()],
        );
        let pauses: Vec<String> = ["pause-off", "pause-day", "pause-week", "pause-month"]
            .iter()
            .map(|k| l.t(k, &[]))
            .collect();
        let pause = combo(
            &l.t("settings-pause", &[]),
            &l.t("settings-pause-desc", &[]),
            &pauses,
        );
        general.add(&pause);
        // What is shown: four choices, kept until "Save".
        let picture_group = adw::PreferencesGroup::builder()
            .title(l.t("settings-picture", &[]))
            .description(l.t("settings-show-desc", &[]))
            .build();
        let mut choices: Vec<gtk::CheckButton> = Vec::new();
        for (_, name, desc) in ui::SOURCES {
            let check = gtk::CheckButton::new();
            if let Some(first) = choices.first() {
                check.set_group(Some(first));
            }
            let row = adw::ActionRow::builder()
                .title(l.t(name, &[]))
                .subtitle(l.t(desc, &[]))
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            picture_group.add(&row);
            choices.push(check);
        }
        picture_group.add(&region);
        picture_group.add(&resolution);
        let picture_row = adw::ActionRow::builder()
            .title(l.t("picture-none", &[]))
            .build();
        let choose_button = gtk::Button::builder()
            .label(l.t("picture-choose", &[]))
            .valign(gtk::Align::Center)
            .build();
        picture_row.add_suffix(&choose_button);
        picture_group.add(&picture_row);
        let color_row = adw::ActionRow::builder()
            .title(l.t("color-choose", &[]))
            .build();
        let color_button = gtk::ColorDialogButton::new(Some(
            gtk::ColorDialog::builder()
                .title(l.t("color-choose", &[]))
                .with_alpha(false)
                .build(),
        ));
        color_button.set_valign(gtk::Align::Center);
        color_row.add_suffix(&color_button);
        color_row.set_activatable_widget(Some(&color_button));
        picture_group.add(&color_row);
        let save_button = gtk::Button::builder()
            .label(l.t("save", &[]))
            .css_classes(["suggested-action"])
            .build();
        let later_button = gtk::Button::builder().label(l.t("save-later", &[])).build();
        let buttons = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(12)
            .build();
        buttons.append(&save_button);
        buttons.append(&later_button);
        let save_status = label(&[]);
        save_status.set_margin_top(6);
        save_status.set_visible(false);
        let later_desc = label(&["dim-label", "caption"]);
        later_desc.set_text(&l.t("save-later-desc", &[]));
        later_desc.set_margin_top(6);
        let below = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        below.append(&buttons);
        below.append(&save_status);
        below.append(&later_desc);
        picture_group.add(&below);
        let prefs = adw::PreferencesPage::new();
        prefs.add(&general);
        prefs.add(&picture_group);
        let fit = combo(
            &l.t("settings-fit", &[]),
            "",
            &[
                "fit-fill",
                "fit-fit",
                "fit-stretch",
                "fit-center",
                "fit-span",
            ]
            .iter()
            .map(|k| l.t(k, &[]))
            .collect::<Vec<_>>(),
        );
        let caption_switch = adw::SwitchRow::builder()
            .title(l.t("settings-caption", &[]))
            .subtitle(l.t("settings-caption-desc", &[]))
            .build();
        let corner = combo(
            &l.t("settings-caption-position", &[]),
            "",
            &[
                "pos-bottom-right",
                "pos-bottom-left",
                "pos-top-right",
                "pos-top-left",
            ]
            .iter()
            .map(|k| l.t(k, &[]))
            .collect::<Vec<_>>(),
        );
        let folder = chirp_core::copies_dir().display().to_string();
        let save_copies = adw::SwitchRow::builder()
            .title(l.t("settings-save", &[]))
            .subtitle(l.t("settings-save-desc", &[("folder", &folder)]))
            .build();
        let appearance = adw::PreferencesGroup::builder()
            .title(l.t("settings-appearance", &[]))
            .build();
        appearance.add(&fit);
        appearance.add(&caption_switch);
        appearance.add(&corner);
        appearance.add(&save_copies);
        prefs.add(&appearance);
        stack.add_titled_with_icon(
            &prefs,
            Some("settings"),
            &l.t("nav-settings", &[]),
            "emblem-system-symbolic",
        );
        // CHIRP_PAGE opens a page directly (screenshots and UI tests).
        if let Some(page) = std::env::var("CHIRP_PAGE")
            .ok()
            .and_then(|p| p.parse::<usize>().ok())
        {
            if let Some(name) = ["today", "history", "settings"].get(page) {
                stack.set_visible_child_name(name);
            }
        }

        let ui = Rc::new(Ui {
            l,
            window,
            toasts,
            banner,
            picture,
            spinner_box,
            spinner_label,
            waiting: RefCell::new(false),
            checked: RefCell::new(false),
            retries: RefCell::new(0),
            has_current: RefCell::new(false),
            meta,
            title,
            caption,
            copyright,
            description,
            baseline,
            update_button,
            more_button,
            history,
            history_empty,
            autostart,
            desktop,
            choices,
            region,
            resolution,
            pause,
            fit,
            caption_switch,
            corner,
            save_copies,
            picture_row,
            color_row,
            color_button,
            save_status,
            save_buttons: (save_button, later_button),
            chosen_picture: RefCell::default(),
            current: RefCell::default(),
            current_file: RefCell::default(),
            items: RefCell::default(),
            busy: RefCell::new(false),
            loading: RefCell::new(false),
        });
        ui.load_settings();
        ui.connect(app);
        {
            let ui2 = ui.clone();
            choose_button.connect_clicked(move |_| ui2.choose_picture());
        }
        // Start with the main button focused, not inside a selectable text.
        GtkWindowExt::set_focus(&ui.window, Some(&ui.update_button));
        ui
    }

    fn connect(self: &Rc<Self>, app: &adw::Application) {
        let about = gio::SimpleAction::new("about", None);
        {
            let ui = self.clone();
            about.connect_activate(move |_, _| ui.show_about());
        }
        app.add_action(&about);

        {
            let ui = self.clone();
            let app = app.clone();
            self.window.connect_close_request(move |w| {
                if ui.autostart.is_active() {
                    // Keep running in the background; starting the app again shows the window.
                    w.set_visible(false);
                } else {
                    app.quit();
                }
                glib::Propagation::Stop
            });
        }
        {
            let ui = self.clone();
            self.update_button.connect_clicked(move |_| ui.update(true));
        }
        {
            let ui = self.clone();
            self.more_button.connect_clicked(move |_| {
                if let Some(url) = ui
                    .current
                    .borrow()
                    .as_ref()
                    .and_then(|p| p.info_url.clone())
                {
                    gtk::UriLauncher::new(&url).launch(
                        Some(&ui.window),
                        gio::Cancellable::NONE,
                        |_| {},
                    );
                }
            });
        }
        {
            let ui = self.clone();
            let app = app.clone();
            self.autostart.connect_active_notify(move |row| {
                if *ui.loading.borrow() {
                    return;
                }
                let reason = ui.l.t("settings-autostart-desc-gnome", &[]);
                let active = row.is_active();
                let ui2 = ui.clone();
                let app2 = app.clone();
                glib::spawn_future_local(async move {
                    let result = gio::spawn_blocking(move || set_autostart(active, &reason)).await;
                    if let Ok(Err(e)) = result {
                        ui2.toast(&ui2.l.t("error", &[("reason", &e)]));
                    }
                    set_hold(&app2, autostart_enabled());
                });
            });
        }
        {
            let ui = self.clone();
            self.desktop
                .connect_active_notify(move |_| ui.save_settings());
        }
        for check in &self.choices {
            let ui = self.clone();
            check.connect_toggled(move |_| ui.show_choice_rows());
        }
        {
            let ui = self.clone();
            self.save_buttons
                .0
                .connect_clicked(move |_| ui.save_picture(false));
            let ui = self.clone();
            self.save_buttons
                .1
                .connect_clicked(move |_| ui.save_picture(true));
        }
        for row in [&self.fit, &self.corner] {
            let ui = self.clone();
            row.connect_selected_notify(move |_| ui.display_changed());
        }
        {
            let ui = self.clone();
            self.caption_switch
                .connect_active_notify(move |_| ui.display_changed());
        }
        {
            let ui = self.clone();
            self.save_copies
                .connect_active_notify(move |_| ui.save_settings());
        }
        {
            let ui = self.clone();
            self.pause.connect_selected_notify(move |row| {
                if *ui.loading.borrow() {
                    return;
                }
                let mut cfg = user_config();
                cfg.paused_until = ui::pause_until(row.selected() as i32, &chirp_core::today());
                let _ = cfg.save(&paths().config_file);
                ui.refresh();
            });
        }
    }

    fn load_settings(&self) {
        *self.loading.borrow_mut() = true;
        let cfg = effective_config();
        self.autostart.set_active(autostart_enabled());
        self.desktop.set_active(cfg.desktop);
        self.load_picture_settings(&cfg);
        self.pause.set_selected(
            ui::pause_index(cfg.paused_until.as_deref(), &chirp_core::today()) as u32,
        );
        self.fit.set_selected(fit_index(cfg.fit));
        self.caption_switch.set_active(cfg.caption);
        self.corner.set_selected(corner_index(cfg.caption_position));
        self.corner.set_visible(cfg.caption);
        self.save_copies.set_active(cfg.save_copies);
        *self.loading.borrow_mut() = false;
    }

    fn save_settings(&self) {
        if *self.loading.borrow() {
            return;
        }
        let mut cfg = user_config();
        cfg.desktop = self.desktop.is_active();
        cfg.fit = FITS[(self.fit.selected() as usize).min(FITS.len() - 1)];
        cfg.caption = self.caption_switch.is_active();
        cfg.caption_position = CORNERS[(self.corner.selected() as usize).min(CORNERS.len() - 1)];
        cfg.save_copies = self.save_copies.is_active();
        self.corner.set_visible(cfg.caption);
        let _ = cfg.save(&paths().config_file);
    }

    /// Show the picture section as saved.
    fn load_picture_settings(&self, cfg: &Config) {
        let index = ui::source_index(cfg.source) as usize;
        if let Some(check) = self.choices.get(index) {
            check.set_active(true);
        }
        self.region
            .set_selected(ui::region_index(&cfg.market) as u32);
        self.resolution.set_selected(match cfg.resolution {
            Resolution::Uhd => 0,
            Resolution::FullHd => 1,
        });
        let [r, g, b] = cfg.rgb();
        self.color_button.set_rgba(&gdk::RGBA::new(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            1.0,
        ));
        *self.chosen_picture.borrow_mut() = None;
        let name = cfg
            .picture
            .as_deref()
            .and_then(|p| Path::new(p).file_name())
            .map(|n| n.to_string_lossy().to_string());
        self.picture_row
            .set_title(&name.unwrap_or_else(|| self.l.t("picture-none", &[])));
        self.show_choice_rows();
    }

    fn chosen_source(&self) -> chirp_core::Source {
        let index = self.choices.iter().position(|c| c.is_active()).unwrap_or(0);
        ui::source_from(index as i32)
    }

    /// Only the rows that belong to the chosen source.
    fn show_choice_rows(&self) {
        let source = self.chosen_source();
        self.region.set_visible(source.is_daily());
        self.resolution.set_visible(source.is_daily());
        self.picture_row
            .set_visible(source == chirp_core::Source::Picture);
        self.color_row
            .set_visible(source == chirp_core::Source::Color);
    }

    fn choose_picture(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.add_mime_type("image/jpeg");
        filter.add_mime_type("image/png");
        filter.set_name(Some(&self.l.t("source-picture", &[])));
        let dialog = gtk::FileDialog::builder()
            .title(self.l.t("picture-choose", &[]).trim_end_matches(" …"))
            .default_filter(&filter)
            .modal(true)
            .build();
        let ui = self.clone();
        dialog.open(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |result| {
                if let Some(path) = result.ok().and_then(|f| f.path()) {
                    if let Some(name) = path.file_name() {
                        ui.picture_row.set_title(&name.to_string_lossy());
                    }
                    *ui.chosen_picture.borrow_mut() = Some(path);
                }
            },
        );
    }

    /// "Save" (`later` = false) or "From the next restart" (`later` = true).
    fn save_picture(self: &Rc<Self>, later: bool) {
        let paths = paths();
        let mut cfg = user_config();
        cfg.source = self.chosen_source();
        cfg.market = ui::region_code(self.region.selected() as i32).to_string();
        cfg.resolution = if self.resolution.selected() == 1 {
            Resolution::FullHd
        } else {
            Resolution::Uhd
        };
        let rgba = self.color_button.rgba();
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        cfg.color = format!(
            "#{:02X}{:02X}{:02X}",
            byte(rgba.red()),
            byte(rgba.green()),
            byte(rgba.blue())
        );
        let chosen = self.chosen_picture.borrow().clone();
        let show = |text: String| {
            self.save_status.set_text(&text);
            self.save_status.set_visible(true);
        };
        if cfg.source == chirp_core::Source::Picture && chosen.is_none() && cfg.picture.is_none() {
            show(self.l.t("picture-none", &[]));
            return;
        }
        if let Some(src) = chosen {
            let dir = paths
                .config_file
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| paths.data_dir.clone());
            match chirp_core::import_picture(&src, &dir) {
                Ok(kept) => cfg.picture = Some(kept.to_string_lossy().to_string()),
                Err(e) => {
                    show(self.l.t("error", &[("reason", &e.to_string())]));
                    return;
                }
            }
        }
        cfg.hold_boot = if later { chirp_core::boot_time() } else { None };
        if let Err(e) = cfg.save(&paths.config_file) {
            show(self.l.t("error", &[("reason", &e.to_string())]));
            return;
        }
        trace(&format!("save source={} later={later}", cfg.source.name()));
        show(self.l.t(if later { "saved-later" } else { "saved" }, &[]));
        self.load_picture_settings(&cfg);
        if later {
            self.refresh();
        } else {
            self.update(true);
        }
    }

    /// Save, then show the new placement or caption on the current picture.
    fn display_changed(&self) {
        if *self.loading.borrow() {
            return;
        }
        self.save_settings();
        gio::spawn_blocking(|| {
            let _ = chirp_core::reapply(&effective_config(), &paths(), native_platform().as_ref());
        });
    }

    fn toast(&self, text: &str) {
        trace(&format!("toast={text}"));
        self.toasts.add_toast(adw::Toast::new(text));
    }

    fn show_about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name("Chirp Wallpaper")
            .application_icon(APP_ID)
            .version(env!("CARGO_PKG_VERSION"))
            .comments(self.l.t("about-text", &[]))
            .website(WEBSITE)
            .issue_url(format!("{SOURCE}/issues"))
            .license_type(gtk::License::MitX11)
            .build();
        about.add_link(&self.l.t("about-source", &[]), SOURCE);
        about.present(Some(&self.window));
    }

    /// Load state and pictures in a worker thread, then show them.
    fn refresh(self: &Rc<Self>) {
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let Ok(data) = gio::spawn_blocking(|| load(&paths())).await else {
                return;
            };
            ui.show(data);
        });
    }

    fn show(self: &Rc<Self>, data: Loaded) {
        let cfg = effective_config();
        let state = &data.state;
        let has = state.current.is_some();
        *self.has_current.borrow_mut() = has;
        match &state.current {
            Some(p) => {
                self.meta.set_text(&ui::meta_line(p));
                self.title.set_text(&ui::title(&self.l, p));
                self.caption
                    .set_text(if p.caption != p.title { &p.caption } else { "" });
                self.copyright.set_text(&p.copyright);
                self.description
                    .set_text(p.description.as_deref().unwrap_or_default());
                self.more_button.set_visible(p.info_url.is_some());
            }
            None => {
                self.meta.set_text("");
                self.title.set_text(&self.l.t("today-empty", &[]));
                self.caption.set_text("");
                self.copyright.set_text("");
                self.description.set_text("");
                self.more_button.set_visible(false);
            }
        }
        for w in [
            &self.caption,
            &self.copyright,
            &self.description,
            &self.meta,
        ] {
            w.set_visible(!w.text().is_empty());
        }
        self.picture.set_visible(data.picture.is_some());
        let busy = *self.busy.borrow();
        let waiting = *self.waiting.borrow();
        self.spinner_box
            .set_visible((busy || waiting) && data.picture.is_none());
        self.spinner_label.set_text(&self.l.t(
            if busy {
                "today-loading"
            } else {
                "today-waiting"
            },
            &[],
        ));
        if (busy || waiting) && data.picture.is_none() {
            self.title.set_visible(false);
            trace(if busy {
                "spinner=loading"
            } else {
                "spinner=waiting"
            });
        }
        if let Some(px) = data.picture {
            self.picture.set_paintable(Some(&px.texture()));
        }
        let seen = ui::session_state(state, *self.checked.borrow());
        let (status, problem) = ui::status_line(&self.l, &cfg, &seen, &chirp_core::today());
        trace(&format!(
            "snapshot has_picture={} status={status:?} error={problem}",
            state.current.is_some()
        ));
        // No banner while checking, nor while waiting for the very first picture.
        let show_banner = !status.is_empty() && !busy && (has || !waiting);
        self.banner.set_title(&status);
        self.banner.set_revealed(show_banner);
        if problem {
            self.banner.add_css_class("warning");
        } else {
            self.banner.remove_css_class("warning");
        }
        let base = data
            .baseline
            .as_ref()
            .map(|p| {
                format!(
                    "{}: {} ({})",
                    self.l.t("label-baseline", &[]),
                    ui::title(&self.l, p),
                    p.date
                )
            })
            .unwrap_or_default();
        self.baseline.set_visible(!base.is_empty());
        self.baseline.set_text(&base);

        self.history.remove_all();
        self.history_empty.set_visible(data.history.is_empty());
        let mut items = Vec::new();
        for (i, (item, thumb)) in data.history.into_iter().enumerate() {
            self.history.append(&self.history_tile(i, &item, thumb));
            items.push(item);
        }
        *self.items.borrow_mut() = items;
        *self.current.borrow_mut() = state.current.clone();
        *self.current_file.borrow_mut() = state.current_file.clone();
        *self.loading.borrow_mut() = true;
        self.pause.set_selected(
            ui::pause_index(cfg.paused_until.as_deref(), &chirp_core::today()) as u32,
        );
        *self.loading.borrow_mut() = false;
    }

    fn history_tile(
        self: &Rc<Self>,
        index: usize,
        item: &CachedPicture,
        thumb: Option<Pixels>,
    ) -> gtk::Widget {
        let pic = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .height_request(150)
            .css_classes(["chirp-thumb"])
            .build();
        pic.set_overflow(gtk::Overflow::Hidden);
        if let Some(t) = thumb {
            pic.set_paintable(Some(&t.texture()));
        }
        let title = gtk::Label::builder()
            .label(ui::title(&self.l, &item.picture))
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let date = gtk::Label::builder()
            .label(&item.picture.date)
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build();
        let use_button = gtk::Button::builder()
            .label(self.l.t("history-use", &[]))
            .valign(gtk::Align::Center)
            .build();
        {
            let ui = self.clone();
            use_button.connect_clicked(move |_| ui.use_history(index));
        }
        let open_button = gtk::Button::builder()
            .icon_name("image-x-generic-symbolic")
            .tooltip_text(self.l.t("history-open", &[]))
            .valign(gtk::Align::Center)
            .build();
        open_button.update_property(&[gtk::accessible::Property::Label(
            &self.l.t("history-open", &[]),
        )]);
        {
            let file = item.image.clone();
            let window = self.window.clone();
            open_button.connect_clicked(move |_| {
                gtk::FileLauncher::new(Some(&gio::File::for_path(&file))).launch(
                    Some(&window),
                    gio::Cancellable::NONE,
                    |_| {},
                );
            });
        }
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.set_hexpand(true);
        texts.append(&title);
        texts.append(&date);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_margin_start(12);
        row.set_margin_end(8);
        row.set_margin_top(8);
        row.set_margin_bottom(8);
        row.append(&texts);
        row.append(&open_button);
        row.append(&use_button);
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["card"])
            .overflow(gtk::Overflow::Hidden)
            .build();
        card.append(&pic);
        card.append(&row);
        card.upcast()
    }

    fn use_history(self: &Rc<Self>, index: usize) {
        let Some(item) = self.items.borrow().get(index).cloned() else {
            return;
        };
        let cfg = effective_config();
        match chirp_core::use_cached(&cfg, &paths(), native_platform().as_ref(), &item) {
            Ok(_) => {
                let title = ui::title(&self.l, &item.picture);
                self.toast(&self.l.t("history-used", &[("title", &title)]));
            }
            Err(e) => self.toast(&self.l.t("error", &[("reason", &e.to_string())])),
        }
        self.refresh();
    }

    /// After a check without connection, try again after 10 s, 20 s, 40 s,
    /// 1 min, 2 min, then every 5 min; a successful check stops this.
    fn schedule_retry(self: &Rc<Self>, offline: bool) {
        const DELAYS: [u32; 6] = [10, 20, 40, 60, 120, 300];
        if !offline {
            *self.retries.borrow_mut() = 0;
            *self.waiting.borrow_mut() = false;
            trace("waiting=false");
            return;
        }
        let n = *self.retries.borrow();
        *self.retries.borrow_mut() = n + 1;
        *self.waiting.borrow_mut() = true;
        let delay = DELAYS[n.min(DELAYS.len() - 1)];
        trace(&format!("waiting=true retry_in={delay}s"));
        let ui = self.clone();
        glib::timeout_add_seconds_local_once(delay, move || ui.update(false));
    }

    /// Check for a new picture in a worker thread.
    fn update(self: &Rc<Self>, manual: bool) {
        if *self.busy.borrow() {
            return;
        }
        *self.busy.borrow_mut() = true;
        trace(&format!("busy=true manual={manual}"));
        self.banner.set_revealed(false);
        self.update_button.set_sensitive(false);
        self.update_button
            .set_label(&self.l.t("today-updating", &[]));
        if !*self.has_current.borrow() {
            // First start: show that today's picture is on its way.
            self.spinner_label.set_text(&self.l.t("today-loading", &[]));
            self.spinner_box.set_visible(true);
            self.title.set_visible(false);
            trace("spinner=loading");
        }
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let cfg = effective_config();
                let market = cfg.resolved_market(sys_locale::get_locale().as_deref());
                chirp_core::apply(
                    &cfg,
                    &paths(),
                    native_platform().as_ref(),
                    &market,
                    if manual {
                        chirp_core::Trigger::Manual
                    } else {
                        chirp_core::Trigger::Automatic
                    },
                )
                .map_err(|e| e.to_string())
            })
            .await;
            *ui.busy.borrow_mut() = false;
            *ui.checked.borrow_mut() = true;
            trace("busy=false");
            ui.update_button.set_sensitive(true);
            ui.update_button.set_label(&ui.l.t("today-update", &[]));
            ui.spinner_box.set_visible(false);
            ui.title.set_visible(true);
            // No connection (e.g. right after sign-in): wait and retry instead of an error.
            let offline = matches!(result, Ok(Ok(Outcome::Unchanged { .. })))
                && State::load(&paths().state_file()).offline;
            ui.schedule_retry(offline);
            if offline && !manual {
                ui.refresh();
                return;
            }
            // A new picture is always announced, also from the hourly check.
            let announce = manual || matches!(result, Ok(Ok(Outcome::Updated { .. })));
            if announce {
                let l = &ui.l;
                let msg = match result {
                    Ok(Ok(Outcome::Updated { picture, .. })) => {
                        l.t("updated", &[("title", &ui::title(l, &picture))])
                    }
                    Ok(Ok(Outcome::AlreadyCurrent { picture, .. })) => {
                        l.t("already-current", &[("title", &ui::title(l, &picture))])
                    }
                    Ok(Ok(Outcome::Paused { until })) => l.t("paused", &[("date", &until)]),
                    Ok(Ok(Outcome::Held)) => l.t("held", &[]),
                    Ok(Ok(Outcome::Unchanged { reason, .. })) => {
                        l.t("unchanged", &[("reason", &reason)])
                    }
                    Ok(Err(reason)) => l.t("error", &[("reason", &reason)]),
                    Err(_) => l.t("error", &[("reason", "internal")]),
                };
                ui.toast(&msg);
            }
            ui.refresh();
            // History previews only after the picture is shown.
            let _ = gio::spawn_blocking(|| chirp_core::complete_history(&paths())).await;
            trace("history-complete");
            ui.refresh();
        });
    }
}

fn clamp(child: &impl IsA<gtk::Widget>, width: i32) -> adw::Clamp {
    adw::Clamp::builder()
        .maximum_size(width)
        .child(child)
        .build()
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(child)
        .build()
}

fn combo(title: &str, subtitle: &str, items: &[String]) -> adw::ComboRow {
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&refs))
        .build();
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    // The inline choice may report less width than its text needs and then
    // gets cut off next to a long subtitle: reserve the selected text's width.
    if let Some(view) = find_inline_view(row.upcast_ref()) {
        let items = items.to_vec();
        let fit = move |row: &adw::ComboRow| {
            let text = items
                .get(row.selected() as usize)
                .cloned()
                .unwrap_or_default();
            let (width, _) = row.create_pango_layout(Some(&text)).pixel_size();
            view.set_size_request(width + 12, -1);
            unlimit_labels(&view);
        };
        fit(&row);
        row.connect_map(fit.clone());
        row.connect_selected_notify(fit);
    }
    row
}

/// Labels in the inline choice are limited to a few characters by default.
fn unlimit_labels(widget: &gtk::Widget) {
    let mut child = widget.first_child();
    while let Some(w) = child {
        if let Some(label) = w.downcast_ref::<gtk::Label>() {
            label.set_max_width_chars(-1);
        }
        unlimit_labels(&w);
        child = w.next_sibling();
    }
}

fn find_inline_view(widget: &gtk::Widget) -> Option<gtk::Widget> {
    let mut child = widget.first_child();
    while let Some(w) = child {
        if w.is::<gtk::ListView>() && w.has_css_class("inline") {
            return Some(w);
        }
        if let Some(found) = find_inline_view(&w) {
            return Some(found);
        }
        child = w.next_sibling();
    }
    None
}

const FITS: [Fit; 5] = [Fit::Fill, Fit::Fit, Fit::Stretch, Fit::Center, Fit::Span];
const CORNERS: [Corner; 4] = [
    Corner::BottomRight,
    Corner::BottomLeft,
    Corner::TopRight,
    Corner::TopLeft,
];

fn fit_index(fit: Fit) -> u32 {
    FITS.iter().position(|f| *f == fit).unwrap_or(0) as u32
}

fn corner_index(corner: Corner) -> u32 {
    CORNERS.iter().position(|c| *c == corner).unwrap_or(0) as u32
}

/// With CHIRP_TRACE=<file>, write what the window shows, for automated tests.
fn trace(event: &str) {
    thread_local! {
        static START: std::time::Instant = std::time::Instant::now();
    }
    let Some(file) = std::env::var_os("CHIRP_TRACE") else {
        return;
    };
    let ms = START.with(|s| s.elapsed().as_millis());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = std::io::Write::write_all(&mut f, format!("{ms} {event}\n").as_bytes());
    }
}

/// Window size, `CHIRP_WINDOW=WxH` for screenshots and UI tests.
fn window_size() -> (i32, i32) {
    std::env::var("CHIRP_WINDOW")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((920, 720))
}
