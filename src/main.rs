#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
// `allow`, not `expect`: on macOS the tests use some of these items and not
// others, so whether any is unused depends on the build.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "file associations are registered on Windows only")
)]
mod associations;
mod audio;
mod autostart;
mod config;
mod eq;
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "the Explorer menu is Windows only")
)]
mod explorer;
mod format;
mod hotkeys;
mod icon;
mod inbox;
mod instance;
mod lookup;
mod media;
mod placement;
mod playlist;
mod plays;
mod reopen;
mod resume;
mod reveal;
#[cfg(debug_assertions)]
mod scenario;
#[cfg(all(test, windows))]
mod scratch_registry;
mod settings;
mod skill;
mod system_media;
mod tags;
mod text;
mod trash;
mod tray;
mod ui;
mod update;
mod vis;
mod window_frame;

use anyhow::Result;
use gpui_kit::*;
use inbox::{Playback, Request};
use instance::Open;
use settings::Settings;
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use system_media::SystemMedia;
use tray_icon::TrayIconEvent;
use tray_icon::menu::MenuEvent;
use ui::card::{self, Card, CardText};
use ui::from_outside::Callers;
use ui::picture::{self, Picture};
use ui::{Player, platform, theme};
use window_frame::{Frame, Opening};

/// How long `--quit` waits.
const QUIT_WAIT: Duration = Duration::from_secs(20);
/// How long the player waits to quit when a caller asks: its answer goes
/// out first.
const QUIT_AFTER_ANSWER: Duration = Duration::from_millis(300);

/// How often the main loop looks at the tray, the hotkeys, the media keys, a
/// second launch and `--quit`, while the tray icon stands still.
const POLL: Duration = Duration::from_millis(100);

/// The log file is rotated (one previous file kept) once it passes this size.
const LOG_ROTATE_BYTES: u64 = 1024 * 1024;

/// The opened window and its player view, shared with the tray loop so a
/// tray click or a second launch can bring the window back.
type WindowSlot = Rc<RefCell<Option<(AnyWindowHandle, Entity<Player>)>>>;

/// Append-only log file that rotates itself to `<name>.1` once it passes
/// [`LOG_ROTATE_BYTES`], so even a long-running instance stays bounded.
struct RotatingLog {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

impl RotatingLog {
    fn open(path: PathBuf) -> std::io::Result<RotatingLog> {
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata()?.len();
        Ok(RotatingLog {
            path,
            file: Some(file),
            written,
        })
    }

    fn rotate(&mut self) {
        // Close first: Windows cannot rename a file that is still open.
        self.file = None;
        let _ = std::fs::rename(&self.path, self.path.with_extension("log.1"));
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .ok();
        self.written = self
            .file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
    }
}

impl Write for RotatingLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.written >= LOG_ROTATE_BYTES {
            self.rotate();
        }
        match &mut self.file {
            Some(f) => {
                let n = f.write(buf)?;
                self.written += n as u64;
                Ok(n)
            }
            // Logging must never take the app down: drop the line instead.
            None => Ok(buf.len()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match &mut self.file {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }
}

/// Debug builds log to the console. Release builds have no console (Windows)
/// or a detached one (started at login), so they log to `bitstream.log` in the
/// data folder, keeping the previous file as `bitstream.log.1`.
fn init_logging(data_dir: &Path) {
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    if !cfg!(debug_assertions) {
        let path = config::log_path(data_dir);
        match RotatingLog::open(path.clone()) {
            Ok(log) => {
                builder.target(env_logger::Target::Pipe(Box::new(log)));
            }
            Err(e) => eprintln!("bitstream: cannot open log file {}: {e}", path.display()),
        }
    }
    builder.init();
    // Release builds abort on panic; record why before the process dies.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("panic: {info}");
        default_hook(info);
    }));
}

/// Polls the single-instance lock until the running Bitstream has released
/// it, that is, until the process has exited. False when `timeout` runs out
/// first.
fn wait_for_exit(instance_id: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(probe) = single_instance::SingleInstance::new(instance_id)
            && probe.is_single()
        {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// What the tray, a second launch, `--quit`, the macOS reopen event, the
/// hotkeys, the media keys and the track-change card asked for since the
/// last look.
#[derive(Default)]
struct Requests {
    show: bool,
    quit: bool,
    /// The quit came from the tray's menu, so the player may ask about
    /// unsaved changes first.
    quit_by_user: bool,
    /// Playback commands, in order.
    playback: Vec<Playback>,
    /// Where the system media panel's slider was let go, the last time.
    seek: Option<f64>,
    open: Vec<Open>,
}

impl Requests {
    fn add(&mut self, request: Request) {
        match request {
            Request::Show => self.show = true,
            Request::Quit => {
                self.quit = true;
                self.quit_by_user = true;
            }
            Request::Playback(playback) => self.playback.push(playback),
            Request::Seek(secs) => self.seek = Some(secs),
            Request::Open(open) => self.open.push(open),
        }
    }
}

impl Requests {
    /// A quit nobody can answer a question about: `bitstream --quit` waits
    /// for the player to be gone.
    fn quits_at_once(&self) -> bool {
        self.quit && !self.quit_by_user
    }
}

fn take_requests(tray: Option<&tray::Tray>, show_request: &Path, quit_request: &Path) -> Requests {
    let mut requests = Requests {
        show: std::fs::remove_file(show_request).is_ok(),
        quit: std::fs::remove_file(quit_request).is_ok(),
        ..Requests::default()
    };
    if requests.quit {
        log::info!("asked to quit by `bitstream --quit`");
    }
    if reopen::take_request() {
        log::info!("Bitstream was opened again; showing the window");
        requests.show = true;
    }
    if let Some(tray) = tray {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some(request) = tray.request(event.id()) {
                requests.add(request);
            }
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            // Only left clicks; the right click opens the menu.
            if let TrayIconEvent::Click { button, .. } = event
                && button == tray_icon::MouseButton::Left
            {
                requests.show = true;
            }
        }
    }
    requests
}

/// A GPUI rectangle as the placement code's.
fn area(bounds: Bounds<Pixels>) -> placement::Rect {
    placement::Rect::new(
        f64::from(f32::from(bounds.origin.x)),
        f64::from(f32::from(bounds.origin.y)),
        f64::from(f32::from(bounds.size.width)),
        f64::from(f32::from(bounds.size.height)),
    )
}

/// Where the window opens (spec 2): where it was left, on the same monitor,
/// or in the middle of the primary one.
fn opening(settings: &Settings, cx: &App) -> Opening {
    let size = ui::window_size(settings);
    let left = settings.window_position.map(|(x, y)| Frame {
        x,
        y,
        width: size.width.into(),
        height: size.height.into(),
        monitor: settings.window_monitor,
        ..Frame::default()
    });
    Opening::new(left, size, cx)
}

/// Open the track-change card by the tray (spec 2, BS9).
fn open_card(
    text: CardText,
    cover: Option<Picture>,
    scale: f32,
    cx: &mut App,
) -> Task<Result<WindowHandle<Card>>> {
    let (width, height) = card::size(&text, cover.is_some());
    let size_units = (f64::from(width * scale), f64::from(height * scale));
    let display = cx.primary_display();
    let origin = display.as_ref().map_or((0., 0.), |display| {
        let work = area(display.visible_bounds());
        // The macOS menu bar, with its icons, is at the top of the screen.
        let side = if cfg!(target_os = "macos") {
            placement::Side::Top
        } else {
            placement::taskbar_side(area(display.bounds()), work)
        };
        placement::card_origin(
            work,
            side,
            size_units,
            placement::CARD_MARGIN * f64::from(scale),
        )
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(origin.0 as f32), px(origin.1 as f32)),
            size(px(size_units.0 as f32), px(size_units.1 as f32)),
        ))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        // The background is slightly see-through (BS32).
        window_background: WindowBackgroundAppearance::Transparent,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: display.map(|display| display.id()),
        ..Default::default()
    };
    cx.open_window(options, move |_, cx| {
        cx.new(|_| Card { text, cover, scale })
    })
}

/// The main loop's view of the tray animation, the card and the media panel.
#[derive(Default)]
struct Outside {
    meter: tray::Meter,
    /// The tray icon animated on the last look, and when its last frame was.
    animating: bool,
    last_frame: Option<Instant>,
    /// The track on the last look, and a track that changed while the
    /// window was out of sight and waits to play for its card.
    last_track: Option<u64>,
    card_for: Option<u64>,
    card: Option<(WindowHandle<Card>, CardText, Instant)>,
    /// The track whose album number was looked up last (G9).
    number_read: Option<u64>,
    batch: instance::Batch,
}

fn main() -> Result<()> {
    let started = std::time::SystemTime::now();
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // A debug build opens a prepared state with `--scenario <name>`
    // (spec 13), on data of its own.
    #[cfg(debug_assertions)]
    let args = match scenario::take(args) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("bitstream: {e:#}");
            std::process::exit(2);
        }
    };
    let launch = instance::parse_args(args);
    // The installer registers the file types and the uninstaller takes them
    // and the Explorer menu away (spec 8); nothing else runs.
    if launch.register_file_types {
        #[cfg(windows)]
        {
            let exe = std::env::current_exe()?;
            associations::install(&exe)?;
            explorer::refresh(&exe)?;
        }
        return Ok(());
    }
    // The guide for AI agents, for the installer and the uninstaller
    // (spec 8.1, BS64).
    if launch.register_skill || launch.remove_skill {
        if let (Some(home), Some(program)) = (outside::skill::home(), skill::program()) {
            if launch.remove_skill {
                // The uninstaller removes the file types and the menu in the
                // same run: a guide that can't go doesn't keep them.
                if let Err(e) = skill::put(false, &home, &program) {
                    log::warn!("cannot remove the guide for AI agents: {e}");
                }
            } else {
                let dirs = config::project_dirs()?;
                let settings_path = config::settings_path(&config::data_dir(&dirs)?);
                let mut settings = Settings::load(&settings_path);
                skill::keep(&mut settings, &home, &program, true);
                settings.save(&settings_path)?;
            }
        }
        if !(launch.remove_file_types || launch.remove_explorer_menu) {
            return Ok(());
        }
    }
    if launch.remove_file_types || launch.remove_explorer_menu {
        #[cfg(windows)]
        {
            if launch.remove_file_types {
                associations::remove()?;
            }
            if launch.remove_explorer_menu {
                explorer::remove()?;
            }
        }
        return Ok(());
    }
    let dirs = config::project_dirs()?;
    let data_dir = config::data_dir(&dirs)?;
    let show_request = config::show_request_path(&data_dir);
    let quit_request = config::quit_request_path(&data_dir);

    // Only one Bitstream at a time. A second launch with files hands them to
    // the running one (spec 8, BS25); one without asks it to show its window
    // (a duplicate login launch stays silent); `--quit` asks it to quit and
    // waits until it has. A debug scenario runs beside it, unlocked.
    let _instance = if config::sandboxed() {
        None
    } else {
        let instance_id = config::single_instance_id(&data_dir);
        let instance = single_instance::SingleInstance::new(&instance_id)?;
        if !instance.is_single() {
            if launch.quit {
                std::fs::write(&quit_request, b"")?;
                drop(instance);
                if !wait_for_exit(&instance_id, QUIT_WAIT) {
                    anyhow::bail!("Bitstream did not quit within {}s", QUIT_WAIT.as_secs());
                }
            } else if !launch.open.files.is_empty() {
                instance::send(&data_dir, &launch.open)?;
            } else if !launch.minimized {
                let _ = std::fs::write(&show_request, b"");
            }
            return Ok(());
        }
        Some(instance)
    };
    if launch.quit {
        // Nothing is running, so there is nothing to quit.
        return Ok(());
    }
    // Requests left from before this instance started are stale.
    let _ = std::fs::remove_file(&show_request);
    let _ = std::fs::remove_file(&quit_request);
    instance::drop_stale(&data_dir, started);

    init_logging(&data_dir);
    let ffmpeg = audio::ffmpeg::Libraries::loaded();
    log::info!(
        "FFmpeg {} ({})",
        ffmpeg.version,
        ffmpeg.licenses.first().map_or("", String::as_str)
    );
    if !ffmpeg.is_lgpl() {
        log::error!("this FFmpeg build is not LGPL: {}", ffmpeg.configuration);
    }
    // Commands from agents, scripts and other programs (spec 8.1). Without
    // the channel the player works as ever, only out of their reach.
    let door = if config::sandboxed() {
        None
    } else {
        outside::Door::open(commands::APP.id)
            .inspect_err(|e| log::error!("cannot take commands from outside: {e}"))
            .ok()
    };
    let settings_path = config::settings_path(&data_dir);
    let mut settings = Settings::load(&settings_path);
    // A copy that no installer set up writes the guide for AI agents on its
    // first start; a debug build or a scenario never does.
    if !cfg!(debug_assertions)
        && !config::sandboxed()
        && let (Some(home), Some(program)) = (outside::skill::home(), skill::program())
        && skill::keep(&mut settings, &home, &program, false)
        && let Err(e) = settings.save(&settings_path)
    {
        log::warn!("cannot save the settings: {e:#}");
    }

    // The launch check (spec 12), only with its switch on; it runs once the
    // window is there.
    let update_check = settings.update_check;

    #[cfg(debug_assertions)]
    let minimized = launch.minimized || scenario::running().is_some_and(|stage| stage.hidden);
    #[cfg(not(debug_assertions))]
    let minimized = launch.minimized;
    let open = launch.open;
    // Files given at launch play instead of the track the player stopped on.
    let files_to_play = open.play && !open.files.is_empty();
    let application = gpui_kit::application().with_assets(assets::Assets);
    // macOS hands files opened from Finder to the app as an event, on the
    // first launch as well as later ones (spec 8).
    application.on_open_urls(|urls| {
        let files = instance::files_from_urls(&urls);
        if !files.is_empty() {
            inbox::send(Request::Open(Open { files, play: true }));
        }
    });
    application.run(move |cx| {
        gpui_kit::init(cx);
        // English only (spec 11), whatever the system's language.
        gpui_kit::component::set_locale("en");
        // Closing the window leaves the player in the tray; only Quit ends it.
        cx.set_quit_mode(QuitMode::Explicit);
        ui::app::bind_keys(cx);
        ui::settings_window::bind_keys(cx);
        #[cfg(target_os = "macos")]
        ui::app::install_menus(cx);
        theme::apply(cx);

        // The tray icon owns the main-thread message loop, so it is created
        // here, once the application event loop is running.
        let tray = match tray::Tray::build() {
            Ok(tray) => Some(tray),
            Err(e) => {
                log::error!("cannot create the tray icon: {e}");
                None
            }
        };
        let has_tray = tray.is_some();
        // The global hotkeys reach the main thread's message loop (spec 7);
        // the Settings window changes them through the global.
        if !config::sandboxed() {
            match hotkeys::Registry::start(&settings.hotkeys) {
                Ok(registry) => cx.set_global(registry),
                Err(e) => log::error!("cannot register the global hotkeys: {e}"),
            }
        }
        let always_on_top = settings.always_on_top;

        let opening = opening(&settings, cx);
        let options = WindowOptions {
            window_bounds: Some(opening.bounds),
            display_id: opening.display,
            // The title strip is drawn by the player (spec BS5); the title
            // still names the window to the taskbar and the Window menu.
            titlebar: Some(TitlebarOptions {
                title: Some(config::PRODUCT_NAME.into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            app_owns_titlebar_drag: true,
            is_resizable: false,
            // The visualization keeps the display's frame rate while
            // another app has the focus.
            inactive_frame_interval: None,
            // Started at login: stay hidden in the tray, unless there is no
            // tray to come back from.
            show: !minimized || !has_tray,
            ..Default::default()
        };
        // Commands that start the player come before its first look at the
        // window: they hear how it opened.
        let starts_hidden = !options.show;

        let window_slot: WindowSlot = Rc::new(RefCell::new(None));
        let media: Rc<RefCell<Option<SystemMedia>>> = Rc::new(RefCell::new(None));
        let slot = window_slot.clone();
        let media_slot = media.clone();
        let task = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| {
                let mut player = Player::new(
                    window,
                    cx,
                    settings,
                    data_dir.clone(),
                    has_tray,
                    files_to_play,
                );
                player.out_of_sight = starts_hidden;
                player
            })
        });
        cx.spawn(async move |cx: &mut AsyncApp| match task.await {
            Ok((handle, player)) => {
                if let Ok(native) = handle.update(cx, |_, window, _| platform::native(window)) {
                    platform::make_square(native);
                    platform::snap_while_dragged(native);
                    if always_on_top {
                        platform::set_always_on_top(native, true);
                    }
                    // The media keys and the system media panel (spec 7).
                    if !config::sandboxed() {
                        match SystemMedia::start(platform::hwnd(native)) {
                            Ok(started) => *media_slot.borrow_mut() = Some(started),
                            Err(e) => log::error!("cannot join the system media controls: {e}"),
                        }
                    }
                }
                #[cfg(debug_assertions)]
                if let Some(stage) = scenario::running() {
                    let _ = handle.update(cx, |_, window, cx| {
                        player.update(cx, |player, cx| player.begin_scenario(stage, window, cx));
                    });
                }
                if update_check {
                    let player = player.clone();
                    cx.spawn(async move |cx: &mut AsyncApp| {
                        let found = cx
                            .background_spawn(async {
                                let feed = update::Feed::official();
                                update::check_at_launch(&feed, true, env!("CARGO_PKG_VERSION"))
                            })
                            .await;
                        if let Some(found) = found {
                            log::info!("Bitstream {} is out", found.version);
                            player.update(cx, |player, _| player.update_found = Some(found));
                        }
                    })
                    .detach();
                }
                *slot.borrow_mut() = Some((handle, player));
            }
            Err(e) => {
                log::error!("cannot open the window: {e}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();

        // The tray, a second launch, `bitstream --quit`, the macOS "reopen"
        // event, the hotkeys and the media keys, all handled on the main
        // thread; the animated tray icon, the track-change card and the
        // media panel follow the player.
        let data_dir = config::data_dir(&dirs).unwrap_or_default();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let mut started = false;
            let mut outside = Outside::default();
            // This launch's own files join the batch first: Explorer starts
            // one process per selected file, and the others' files reach the
            // batch as requests (spec 8), so all of them are gathered into one
            // and the first selected plays.
            let mut launch_files = Some(open).filter(|open| !open.files.is_empty());
            let mut callers = Callers::default();
            // A show the window couldn't take at the last look.
            let mut show_held = false;
            // A caller asked the player to quit: after its answer is out.
            let mut quit_at: Option<Instant> = None;
            loop {
                let wait = if outside.animating { tray::FRAME } else { POLL };
                cx.background_executor().timer(wait).await;
                if !started {
                    // AppKit registers its default reopen handler while
                    // launching; ours has to replace it once the loop runs.
                    started = true;
                    reopen::install();
                }
                let mut requests = take_requests(tray.as_ref(), &show_request, &quit_request);
                for request in inbox::take() {
                    requests.add(request);
                }
                let now = Instant::now();
                for open in launch_files
                    .take()
                    .into_iter()
                    .chain(instance::take(&data_dir))
                    .chain(requests.open.drain(..))
                {
                    outside.batch.push(open, now);
                }
                if requests.quits_at_once() || quit_at.is_some_and(|at| Instant::now() >= at) {
                    cx.update(|cx| cx.quit());
                    break;
                }
                if requests.quit_by_user {
                    cx.update(ui::app::request_quit);
                }
                let Some((handle, player)) = window_slot.borrow().clone() else {
                    continue;
                };
                let calls = door.as_ref().map_or_else(Vec::new, outside::Door::calls);
                let wants = callers.serve_through(handle, &player, calls, cx);
                requests.show |= wants.show;
                requests.show |= std::mem::take(&mut show_held);
                if wants.quit {
                    quit_at = Some(Instant::now() + QUIT_AFTER_ANSWER);
                }
                // A window the system holds (its menu, a drag of its frame)
                // comes up at the next look.
                if requests.show && !platform::bring_up(handle, cx) {
                    show_held = true;
                }
                let opened = outside.batch.ready(now);
                let state = cx.update(|cx| {
                    player.update(cx, |player, cx| {
                        for playback in requests.playback {
                            player.playback(playback, cx);
                        }
                        if let Some(secs) = requests.seek {
                            player.seek_in_track(secs, cx);
                        }
                        if let Some(open) = opened {
                            player.open(open, cx);
                        }
                        player.outside()
                    })
                });
                let out_of_sight = handle
                    .update(cx, |_, window, _| platform::native(window))
                    .is_ok_and(platform::is_out_of_sight);
                // The window's own display and the audio tap work only when
                // something shows them (BS47).
                let tray_moves =
                    tray::animates(state.playing, state.tray_animation, state.reduce_motion);
                cx.update(|cx| {
                    player.update(cx, |player, pcx| {
                        // Coming back into sight: the parts that draw each
                        // frame start again.
                        if player.out_of_sight && !out_of_sight {
                            player.left_view.update(pcx, |_, cx| cx.notify());
                            player.right_view.update(pcx, |_, cx| cx.notify());
                        }
                        player.out_of_sight = out_of_sight;
                        player.engine.set_tap_wanted(vis::spectrum_wanted(
                            out_of_sight,
                            player.settings.vis.mode,
                            tray_moves,
                        ));
                    })
                });

                if let Some(tray) = &tray {
                    tray.show(&state.tooltip, state.playing);
                    animate_tray(tray, &mut outside, &state, &player, cx);
                }
                show_card(&mut outside, &state, out_of_sight, &player, cx).await;
                if let Some(media) = media.borrow_mut().as_mut() {
                    media.show(&state.now_playing);
                }
            }
        })
        .detach();
    });
    Ok(())
}

/// The tray icon follows the spectrum while music plays, with the window
/// open or not (BS22, BS47); otherwise it is the still logo.
fn animate_tray(
    tray: &tray::Tray,
    outside: &mut Outside,
    state: &ui::integration::Outside,
    player: &Entity<Player>,
    cx: &mut AsyncApp,
) {
    let animate = tray::animates(state.playing, state.tray_animation, state.reduce_motion);
    if animate {
        let now = Instant::now();
        let dt = outside
            .last_frame
            .map_or(0., |last| now.duration_since(last).as_secs_f32().min(0.1));
        outside.last_frame = Some(now);
        let meter = &mut outside.meter;
        let rate = cx.update(|cx| {
            let engine = &player.read(cx).engine;
            engine.latest_samples(meter.samples());
            engine.output_rate()
        });
        tray.show_frame(meter.next(rate, dt, state.bar_falloff, state.peak_falloff));
    } else if outside.animating {
        outside.meter.reset();
        outside.last_frame = None;
        tray.show_frame(icon::Frame::STILL);
    }
    outside.animating = animate;
}

/// How long the track-change card stays: a debug scenario keeps it up for
/// its screenshot.
fn card_time() -> Duration {
    #[cfg(debug_assertions)]
    if scenario::running().is_some() {
        return scenario::CARD_STAYS;
    }
    card::SHOWN_FOR
}

/// The track-change card (spec 2, BS9): shown when a track that changed while
/// the window was out of sight starts playing, for a few seconds; its words
/// follow the track, so an album number read late still shows.
async fn show_card(
    outside: &mut Outside,
    state: &ui::integration::Outside,
    out_of_sight: bool,
    player: &Entity<Player>,
    cx: &mut AsyncApp,
) {
    if state.track != outside.last_track {
        outside.last_track = state.track;
        outside.card_for = state.track.filter(|_| state.track_card.shows(out_of_sight));
    }
    let due = outside.card_for.is_some() && outside.card_for == state.track && state.playing;
    if let (true, Some(text)) = (due, state.card.clone()) {
        outside.card_for = None;
        let until = Instant::now() + card_time();
        let cover = match state.cover_file.clone() {
            Some(file) => {
                cx.background_spawn(async move {
                    media::cover(&file)
                        .and_then(|bytes| picture::decode(&bytes, picture::CARD_PIXELS))
                })
                .await
            }
            None => None,
        };
        // A card up already takes the new words in place when its size
        // stays; otherwise a new one opens.
        let size = card::size(&text, cover.is_some());
        let fits = |card: &Card| card::size(&card.text, card.cover.is_some()) == size;
        match outside.card.take() {
            Some((handle, _, _)) if handle.update(cx, |card, _, _| fits(card)).unwrap_or(false) => {
                let (shown, picture) = (text.clone(), cover);
                let _ = handle.update(cx, |card, _, cx| {
                    card.text = shown;
                    card.cover = picture;
                    cx.notify();
                });
                outside.card = Some((handle, text, until));
            }
            replaced => {
                if let Some((handle, _, _)) = replaced {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                let task = cx.update(|cx| open_card(text.clone(), cover, state.scale, cx));
                match task.await {
                    Ok(handle) => {
                        if let Ok(native) =
                            handle.update(cx, |_, window, _| platform::native(window))
                        {
                            platform::make_card(native);
                            platform::place_card(
                                native,
                                placement::CARD_MARGIN * f64::from(state.scale),
                            );
                        }
                        outside.card = Some((handle, text, until));
                    }
                    Err(e) => log::warn!("cannot show the track card: {e}"),
                }
            }
        }
    }
    // A track the playlist kept from before album numbers were stored: read
    // its number once for the card (G9).
    if let (Some(id), Some(file), Some(_)) = (state.track, &state.number_file, &outside.card)
        && outside.number_read != Some(id)
    {
        outside.number_read = Some(id);
        let file = file.clone();
        let read = cx.background_spawn(async move { media::read(&file).track });
        if let Some(number) = read.await {
            cx.update(|cx| player.update(cx, |player, _| player.set_track_number(id, number)));
        }
    }
    if let Some((handle, shown, until)) = outside.card.take() {
        let keep = state.track_card.shows(out_of_sight) && Instant::now() < until;
        if !keep {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        } else if let Some(text) = state.card.clone().filter(|text| *text != shown) {
            let updated = handle.update(cx, |card, _, cx| {
                card.text = text.clone();
                cx.notify();
            });
            if updated.is_ok() {
                outside.card = Some((handle, text, until));
            }
        } else if handle.update(cx, |_, _, _| ()).is_ok() {
            outside.card = Some((handle, shown, until));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LOG_ROTATE_BYTES, Open, Playback, Request, Requests, RotatingLog, Settings, card_time,
        open_card, opening, take_requests, wait_for_exit,
    };
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::Duration;

    /// A lock id of its own per test, so tests never meet a real Bitstream.
    fn test_instance_id(name: &str) -> String {
        let id = format!("net.burakov.bitstream-test-{name}-{}", std::process::id());
        if cfg!(target_os = "macos") {
            std::env::temp_dir().join(id).to_string_lossy().into_owned()
        } else {
            id
        }
    }

    #[test]
    fn quit_waits_until_the_running_instance_lets_go() {
        let id = test_instance_id("exit");
        let running = single_instance::SingleInstance::new(&id).unwrap();
        assert!(running.is_single());
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(running);
        });
        assert!(wait_for_exit(&id, Duration::from_secs(5)));
        releaser.join().unwrap();
    }

    #[test]
    fn quit_gives_up_on_an_instance_that_stays() {
        let id = test_instance_id("stays");
        let running = single_instance::SingleInstance::new(&id).unwrap();
        assert!(running.is_single());
        assert!(!wait_for_exit(&id, Duration::from_millis(300)));
        drop(running);
    }

    #[test]
    fn a_second_launch_and_quit_are_taken_once() {
        let dir = std::env::temp_dir().join(format!("bitstream-requests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (show, quit) = (dir.join("show"), dir.join("quit"));
        std::fs::write(&show, b"").unwrap();
        std::fs::write(&quit, b"").unwrap();
        let first = take_requests(None, &show, &quit);
        let second = take_requests(None, &show, &quit);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(first.show && first.quit);
        assert!(first.quits_at_once(), "`--quit` is waited for");
        assert!(
            !second.show && !second.quit,
            "each request file is consumed"
        );
    }

    #[test]
    fn requests_from_the_inbox_are_sorted_by_kind_in_order() {
        let mut requests = Requests::default();
        requests.add(Request::Playback(Playback::Next));
        requests.add(Request::Show);
        requests.add(Request::Playback(Playback::Stop));
        let open = Open {
            files: vec![PathBuf::from("a.mp3")],
            play: true,
        };
        requests.add(Request::Open(open.clone()));
        assert!(requests.show && !requests.quit);
        assert_eq!(requests.playback, [Playback::Next, Playback::Stop]);
        assert_eq!(requests.open, [open]);
        assert!(!requests.quits_at_once(), "nothing asked to quit");
        requests.add(Request::Quit);
        assert!(requests.quit);
        assert!(
            !requests.quits_at_once(),
            "the tray's Quit may be asked about"
        );
        requests.add(Request::Seek(12.));
        requests.add(Request::Seek(40.5));
        assert_eq!(
            requests.seek,
            Some(40.5),
            "the last place the slider was let go"
        );
    }

    #[test]
    fn log_file_rotates_while_running() {
        let dir = std::env::temp_dir().join(format!("bitstream-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bitstream.log");
        let mut log = RotatingLog::open(path.clone()).unwrap();
        let line = [b'x'; 1024];
        for _ in 0..(LOG_ROTATE_BYTES / 1024 + 10) {
            log.write_all(&line).unwrap();
        }
        log.flush().unwrap();
        let rotated = std::fs::metadata(path.with_extension("log.1"))
            .unwrap()
            .len();
        let current = std::fs::metadata(&path).unwrap().len();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(rotated >= LOG_ROTATE_BYTES, "the full file moved aside");
        assert!(
            current < LOG_ROTATE_BYTES,
            "writing continues in a fresh file"
        );
    }

    #[test]
    fn the_window_opens_where_it_was_left_or_centred_and_the_card_by_the_tray() {
        use gpui_kit::{TestAppContext, WindowBounds};
        let app = TestAppContext::single();
        app.update(|cx| {
            gpui_kit::init(cx);
            crate::ui::theme::apply(cx);
            let left = Settings {
                window_position: Some((120., 80.)),
                ..Settings::default()
            };
            let WindowBounds::Windowed(placed) = opening(&left, cx).bounds else {
                panic!("a window, not a maximized one");
            };
            assert_eq!(f32::from(placed.origin.x), 120.);
            // Left on no screen: centred on the screen there is.
            let lost = Settings {
                window_position: Some((-5000., 300.)),
                ..Settings::default()
            };
            assert!(matches!(
                opening(&lost, cx).bounds,
                WindowBounds::Windowed(bounds) if f32::from(bounds.origin.x) >= 0.
            ));
        });
        let text = crate::ui::card::card_text(
            Some(3),
            12,
            &crate::media::TrackMeta::default(),
            None,
            "Steppe Run.flac",
        );
        let task = app.update(|cx| open_card(text, None, 1., cx));
        app.run_until_parked();
        let card = app
            .foreground_executor()
            .block_test(task)
            .expect("the card opens");
        let title = card
            .read_with(&app, |card, _| card.text.title.clone())
            .expect("the card is open");
        assert_eq!(title, "Steppe Run.flac");
        assert!(card_time() > std::time::Duration::from_secs(1));
    }
}
