//! The window shell: the player's actions and keys, the macOS menu bar, the
//! refresh loop, and the stack of sections under the title strip.

use super::equalizer::PresetAction;
use super::live::{Piece, PlayerPiece};
use super::playlist_ops::{Insert, ListAction};
use super::tag_window::Leave;
use super::theme::{BODY, TEXT, hsla};
use super::vis_menu::SetVis;
use super::{Bar, Player, platform};
use crate::audio::{Engine, Status};
use crate::eq::Equalizer;
use crate::playlist::{Advance, Playlist, store};
use crate::settings::{DEFAULT_SCALE, Settings, step_scale};
use crate::vis::{Analyzer, Bars, FFT_SIZE};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How often the window looks at the engine while nothing is drawn every
/// frame: a finished track, a failed file, an expiring readout.
const TICK: Duration = Duration::from_millis(100);
/// How often the system's reduce motion setting is read again.
const MOTION_CHECK: Duration = Duration::from_secs(5);
/// The key context of the player window, so its one-letter keys never fire
/// in a text field of another window.
const KEY_CONTEXT: &str = "Player";
/// The same window while a question is open: none of its keys fire.
const ASKING_CONTEXT: &str = "PlayerAsking";

actions!(
    bitstream,
    [
        /// Title bar menu: keep the window above the others (spec BS7).
        ToggleAlwaysOnTop,
        /// Title bar menu: the Settings window (spec 11).
        OpenSettings,
        /// Title bar menu, tray, Cmd+Q: end the player.
        Quit,
        /// The close button and Cmd+W: hide to the tray, the music plays on.
        HideWindow,
        /// The minimize button and Cmd+M.
        MinimizeWindow,
        // The window's keys (spec 7).
        Previous,
        Play,
        Pause,
        Stop,
        Next,
        PlayPause,
        SeekBack,
        SeekForward,
        VolumeUp,
        VolumeDown,
        OpenFiles,
        CycleRepeat,
        ToggleShuffle,
        ScaleUp,
        ScaleDown,
        ScaleReset,
        // The playlist's keys (spec 6, 7).
        FindTrack,
        QueueTracks,
        RemoveTracks,
        SelectAllTracks,
        OpenUrl,
        /// Esc: the typing row; in the File info window, its close.
        CloseBar,
        /// Alt+3: the File info window for the selected tracks.
        OpenFileInfo
    ]
);

/// The window's one-letter keys and Space. While a text field has the
/// cursor they type into it instead.
pub(crate) const LETTER_KEYS: [&str; 11] =
    ["z", "x", "c", "v", "b", "j", "q", "l", "r", "s", "space"];

/// The key context of the component library's text fields.
const INPUT_CONTEXT: &str = "Input";

// The macOS menu bar's commands, see `install_menus`.
#[cfg(target_os = "macos")]
actions!(bitstream, [HideApp, HideOtherApps, ShowAllApps]);

/// Install the keys that work in the window (spec 7), and Quit, which every
/// menu reaches.
pub fn bind_keys(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| request_quit(cx));
    cx.bind_keys(window_bindings());
    super::confirm::bind_keys(cx);
}

/// The player, for what reaches the whole program: Quit.
struct CurrentPlayer(WeakEntity<Player>);

impl Global for CurrentPlayer {}

/// Quit as the user asked (menu, Cmd+Q, the tray): File info with typed
/// changes comes up and asks first, as its Close does (spec 6.1).
pub fn request_quit(cx: &mut App) {
    // Deferred: it may be asked from inside the player or the window it is
    // about.
    cx.defer(|cx| {
        let Some(player) = cx
            .try_global::<CurrentPlayer>()
            .and_then(|current| current.0.upgrade())
        else {
            cx.quit();
            return;
        };
        let (open, quit) = {
            let player = player.read(cx);
            (player.tag_window.clone(), player.quit_app)
        };
        let unsaved = open
            .and_then(|(handle, view)| Some((handle, view.upgrade()?)))
            .filter(|(_, view)| view.read(cx).holds_unsaved());
        let Some((handle, view)) = unsaved else {
            quit(cx);
            return;
        };
        cx.activate(true);
        let asked = handle.update(cx, |_, window, cx| {
            window.activate_window();
            view.update(cx, |tags, cx| tags.request_leave(Leave::Quit, window, cx));
        });
        if asked.is_err() {
            quit(cx);
        }
    });
}

/// The window's keys (spec 7). On macOS the Ctrl combinations use Cmd.
pub(super) fn window_bindings() -> Vec<KeyBinding> {
    let mut bindings = vec![
        KeyBinding::new("z", Previous, Some(KEY_CONTEXT)),
        KeyBinding::new("x", Play, Some(KEY_CONTEXT)),
        KeyBinding::new("c", Pause, Some(KEY_CONTEXT)),
        KeyBinding::new("v", Stop, Some(KEY_CONTEXT)),
        KeyBinding::new("b", Next, Some(KEY_CONTEXT)),
        KeyBinding::new("space", PlayPause, Some(KEY_CONTEXT)),
        KeyBinding::new("left", SeekBack, Some(KEY_CONTEXT)),
        KeyBinding::new("right", SeekForward, Some(KEY_CONTEXT)),
        KeyBinding::new("up", VolumeUp, Some(KEY_CONTEXT)),
        KeyBinding::new("down", VolumeDown, Some(KEY_CONTEXT)),
        KeyBinding::new("l", OpenFiles, Some(KEY_CONTEXT)),
        KeyBinding::new("r", CycleRepeat, Some(KEY_CONTEXT)),
        KeyBinding::new("s", ToggleShuffle, Some(KEY_CONTEXT)),
        KeyBinding::new("j", FindTrack, Some(KEY_CONTEXT)),
        KeyBinding::new("q", QueueTracks, Some(KEY_CONTEXT)),
        KeyBinding::new("delete", RemoveTracks, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", CloseBar, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", CloseBar, Some("TagWindow")),
        KeyBinding::new("alt-3", OpenFileInfo, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", CloseBar, Some(INPUT_CONTEXT)),
    ];
    // A field's own keys come first; the window's letters are turned off
    // there, so typing "z" in the search doesn't skip back.
    bindings.extend(
        LETTER_KEYS
            .iter()
            .map(|key| KeyBinding::new(key, NoAction, Some(INPUT_CONTEXT))),
    );
    // Ctrl+F (Cmd+F) opens the search as J does, and works from inside a
    // field too, where J types a letter (spec 6, 7, BS37).
    #[cfg(not(target_os = "macos"))]
    bindings.extend([
        KeyBinding::new("ctrl-f", FindTrack, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-=", ScaleUp, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-+", ScaleUp, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl--", ScaleDown, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-0", ScaleReset, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-a", SelectAllTracks, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-l", OpenUrl, Some(KEY_CONTEXT)),
    ]);
    #[cfg(target_os = "macos")]
    bindings.extend([
        KeyBinding::new("cmd-f", FindTrack, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-=", ScaleUp, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-+", ScaleUp, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd--", ScaleDown, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-0", ScaleReset, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-a", SelectAllTracks, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-l", OpenUrl, Some(KEY_CONTEXT)),
        KeyBinding::new("backspace", RemoveTracks, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", HideWindow, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOtherApps, None),
    ]);
    bindings
}

/// The menu bar every Mac app has, so Cmd+Q, Cmd+H, Cmd+W and Cmd+M work
/// (spec 2) and the app menu isn't empty.
#[cfg(target_os = "macos")]
pub fn install_menus(cx: &mut App) {
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOtherApps, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
    cx.set_menus(menus());
}

/// The app and Window menus.
#[cfg(target_os = "macos")]
fn menus() -> Vec<Menu> {
    let app = crate::config::PRODUCT_NAME;
    vec![
        Menu::new(app).items([
            MenuItem::action("Settings...", OpenSettings),
            MenuItem::separator(),
            MenuItem::action(format!("Hide {app}"), HideApp),
            MenuItem::action("Hide Others", HideOtherApps),
            MenuItem::action("Show All", ShowAllApps),
            MenuItem::separator(),
            MenuItem::action(format!("Quit {app}"), Quit),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", MinimizeWindow),
            MenuItem::action("Close", HideWindow),
        ]),
    ]
}

impl Player {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        settings: Settings,
        data_dir: PathBuf,
        has_tray: bool,
        files_to_play: bool,
    ) -> Self {
        // Alt+F4 and the system menu's Close hide the window like the close
        // button does.
        window.on_window_should_close(cx, move |window, cx| {
            if has_tray {
                platform::hide_window(window, cx);
            } else {
                request_quit(cx);
            }
            // The window stays until the player really quits.
            false
        });
        cx.set_global(CurrentPlayer(cx.weak_entity()));
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        // The refresh loop for what isn't drawn every frame.
        cx.spawn(async move |this: WeakEntity<Player>, cx: &mut AsyncApp| {
            let mut motion_checked = Instant::now();
            loop {
                cx.background_executor().timer(TICK).await;
                let check_motion = motion_checked.elapsed() >= MOTION_CHECK;
                if check_motion {
                    motion_checked = Instant::now();
                }
                if this
                    .update(cx, |this, cx| this.tick(check_motion, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        // The playlist is written a moment after each change; whatever is
        // still waiting is written as the player quits, with the track to
        // resume and the window's place.
        cx.on_app_quit(|this: &mut Player, _| {
            this.flush_pending_tags();
            this.save_playlist_now();
            this.save_resume();
            if this.moved.take().is_some() {
                this.save_settings();
            }
            async {}
        })
        .detach();
        cx.observe_window_bounds(window, |this: &mut Player, window, cx| {
            this.window_moved(window, cx)
        })
        .detach();
        cx.observe_window_display(window, |this: &mut Player, window, cx| {
            this.window_moved(window, cx)
        })
        .detach();

        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find a track"));
        let url_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Address of an internet radio stream")
        });
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Preset name"));
        cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.refresh_view(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.play_found(window, cx),
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &url_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_typed_url(window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &name_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.name_entered(window, cx);
                }
            },
        )
        .detach();

        let playlist_path = crate::config::playlist_path(&data_dir);
        let eq_path = crate::config::equalizer_path(&data_dir);
        let plays_path = crate::config::plays_path(&data_dir);
        let mut playlist = Playlist::default();
        let (entries, round) = store::load_with_round(&playlist_path);
        playlist.append(entries);
        playlist.restore_round(&round);
        let view = (0..playlist.len()).collect();
        let engine = Engine::start(
            settings.volume,
            settings.balance,
            settings.output_device.clone(),
        );
        engine.set_replay_gain(settings.replay_gain);
        #[cfg(windows)]
        engine.set_exclusive(settings.exclusive_mode);
        let resume = settings.resume;
        let weak = cx.weak_entity();
        let mut player = Player {
            settings,
            settings_path: crate::config::settings_path(&data_dir),
            window_handle: Some(window.window_handle()),
            settings_window: None,
            moved: None,
            resume_path: crate::config::resume_path(&data_dir),
            resume_saved: Instant::now(),
            data_dir,
            focus_handle,
            has_tray,
            strip_pressed: false,
            engine,
            playlist,
            playlist_path,
            playlist_writer: Default::default(),
            playlist_changed: None,
            track: None,
            track_came: Advance::User,
            failures: 0,
            view,
            list_scroll: UniformListScrollHandle::new(),
            bar: None,
            search_input,
            url_input,
            name_input,
            tag_window: None,
            adding: None,
            reader: crate::playlist::reader::Reader::new(),
            read_buffer: Vec::new(),
            read_throttle: Default::default(),
            read_total: 0,
            reading: None,
            reader_dirty: true,
            reader_view: Vec::new(),
            notice: None,
            start_notices: Default::default(),
            eq: Equalizer::load(&eq_path),
            eq_path,
            eq_sent: None,
            error: None,
            stream_title: None,
            link: None,
            plays: crate::plays::Plays::load(&plays_path),
            plays_path,
            listening: None,
            loading: None,
            next_sent: None,
            shuffle_draw: fastrand::u64(..),
            analyzer: Analyzer::new(),
            bars: Bars::default(),
            samples: vec![0.; FFT_SIZE],
            last_frame: None,
            last_title_frame: None,
            out_of_sight: false,
            hand_pick: false,
            title_cover: None,
            title_cover_loading: None,
            cover_hover: false,
            window_title: String::new(),
            lookup_client: None,
            lookup_pacing: None,
            lookup_sound: None,
            lookup_covers: None,
            seek_hold: None,
            reveal: crate::reveal::show,
            home: outside::skill::home(),
            found: Vec::new(),
            update_feed: crate::update::Feed::official(),
            update_found: None,
            to_bin: crate::trash::move_to_bin,
            binning: Vec::new(),
            write_tags: crate::tags::write,
            quit_app: |cx| cx.quit(),
            pending_tags: Vec::new(),
            tags_retry_at: None,
            position_drawn: None,
            left_view: cx.new(|_| PlayerPiece::new(weak.clone(), Piece::Left)),
            right_view: cx.new(|_| PlayerPiece::new(weak.clone(), Piece::Right)),
            main_view: cx.new(|_| PlayerPiece::new(weak.clone(), Piece::Main)),
            playlist_view: cx.new(|_| PlayerPiece::new(weak.clone(), Piece::Playlist)),
            question: None,
            status_seen: Status::Stopped,
            wheel: 0.,
            next_draw: None,
            row_moves: false,
            title_offset: 0.,
            title_scrolling: false,
            drag: None,
            readout: None,
            refusal: None,
            row_pointer: None,
            title_hold: None,
            reduce_motion: platform::reduce_motion(),
            read_reduce_motion: platform::reduce_motion,
            epoch: Instant::now(),
            skip_shown: None,
            live_kbps: None,
            live_read: None,
        };
        // Files from the command line play instead of the last track; they
        // come through the main loop's batch with those of the processes
        // Explorer started beside this one.
        if resume && !files_to_play {
            player.resume_last();
        }
        player.fill_about(cx);
        player.tell_damaged_files();
        player
    }

    pub(crate) fn tick(&mut self, check_motion: bool, cx: &mut Context<Self>) {
        self.take_engine_events(cx);
        // Play, Pause and Stop are carried out on the engine's thread and
        // report nothing: the redraw right after the press can read the old
        // status, so the lit button is drawn again once it has changed.
        let status = self.engine.status();
        if status != self.status_seen {
            self.status_seen = status;
            self.main_view.update(cx, |_, cx| cx.notify());
            self.left_view.update(cx, |_, cx| cx.notify());
        }
        self.send_equalizer();
        self.keep_plays(cx);
        // Playing a track moves the shuffle round on: saved with the list
        // (spec 3, BS32).
        if self.playlist.take_round_change() {
            self.playlist_changed();
        }
        self.save_playlist_if_due(cx);
        self.save_resume_if_due();
        self.save_position_if_due();
        if self.adding.is_some() {
            // The bottom line counts the files being read.
            cx.notify();
        }
        if check_motion {
            let reduce = (self.read_reduce_motion)();
            if reduce != self.reduce_motion {
                self.reduce_motion = reduce;
                cx.notify();
            }
        }
        // A readout that just ran out, the paused clock's blink: redraw.
        let readout_over = self
            .readout
            .as_ref()
            .is_some_and(|(_, until)| self.drag.is_none() && Instant::now() >= *until);
        if readout_over {
            self.readout = None;
            cx.notify();
        }
        // A notice or a refusal that ran out gives the title back from its
        // start.
        if self
            .refusal
            .as_ref()
            .is_some_and(|(_, since, stays)| Instant::now() >= *since + *stays)
        {
            self.refusal = None;
            self.title_offset = 0.;
            cx.notify();
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, until)| Instant::now() >= *until)
        {
            self.notice = None;
            self.title_offset = 0.;
            self.next_start_notice();
            cx.notify();
        }
        self.retry_pending_tags(cx);
        self.sync_window_title(cx);
        self.drive_reader(cx);
        if self.read_live_bitrate() {
            self.right_view.update(cx, |_, cx| cx.notify());
        }
        // Previous or Next was shown long enough: the play state comes back.
        if self.skip_ran_out(Instant::now()) {
            self.left_view.update(cx, |_, cx| cx.notify());
        }
        // The seek bar and the playlist's play mark follow the position by
        // the second.
        if self.engine.status() == Status::Playing
            && self
                .position_drawn
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            self.position_drawn = Some(Instant::now());
            self.main_view.update(cx, |_, cx| cx.notify());
        }
    }

    /// Say which data files couldn't be used at start, one line after the
    /// other (spec 3, Errors).
    fn tell_damaged_files(&mut self) {
        let files = [
            (&self.settings_path, "the settings start at their defaults"),
            (&self.playlist_path, "the playlist starts empty"),
            (&self.eq_path, "the equalizer starts at its defaults"),
        ];
        self.start_notices = files
            .into_iter()
            .filter_map(|(path, instead)| {
                crate::config::damaged(path).map(|kept| crate::format::damaged(path, kept, instead))
            })
            .collect();
        self.next_start_notice();
    }

    fn next_start_notice(&mut self) {
        if let Some(line) = self.start_notices.pop_front() {
            self.show_notice(line);
        }
    }

    /// Hide to the tray (spec 2). Without a tray icon there would be no way
    /// back, so the player quits instead.
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_tray {
            platform::hide_window(window, cx);
        } else {
            request_quit(cx);
        }
    }

    pub(crate) fn toggle_always_on_top(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = !self.settings.always_on_top;
        self.settings.always_on_top = on;
        self.save_settings();
        let native = platform::native(window);
        // Windows repaints the window before SetWindowPos returns, which it
        // can't do while this update holds the app: change it right after.
        cx.spawn(async move |_, _| platform::set_always_on_top(native, on))
            .detach();
        self.settings_window_on_top(on, cx);
        cx.notify();
    }

    /// What the tray shows: the current track in the tooltip, and whether
    /// Play/Pause offers Pause.
    pub(crate) fn tray_state(&self) -> (String, bool) {
        let track = self.playing_name();
        (
            crate::format::tooltip(track.as_deref()),
            self.engine.status() == Status::Playing,
        )
    }
}

impl Focusable for Player {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Player {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = cx.theme().font_family.clone();
        let root = div()
            .id("player")
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla(BODY))
            .text_color(hsla(TEXT))
            .font_family(font)
            .key_context(if self.question.is_some() {
                ASKING_CONTEXT
            } else {
                KEY_CONTEXT
            })
            // A press elsewhere leaves the keys with an open question.
            .when(self.question.is_none(), |root| {
                root.track_focus(&self.focus_handle)
            })
            .child(drag_tracker(cx.entity()))
            .on_action(cx.listener(|this, _: &ToggleAlwaysOnTop, window, cx| {
                this.toggle_always_on_top(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &HideWindow, window, cx| this.close(window, cx)))
            .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
            .on_action(cx.listener(|this, action: &SetVis, _, cx| {
                this.settings.vis = action.0;
                this.bars.clear();
                this.save_settings();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.previous(cx)))
            .on_action(cx.listener(|this, _: &Play, window, cx| this.play_here(window, cx)))
            .on_action(cx.listener(|this, _: &Pause, _, cx| this.pause(cx)))
            .on_action(cx.listener(|this, _: &Stop, _, cx| this.stop(cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.next(cx)))
            .on_action(cx.listener(|this, _: &PlayPause, window, cx| {
                if this.engine.status() == Status::Stopped {
                    this.play_here(window, cx);
                } else {
                    this.pause(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SeekBack, _, cx| this.seek_by(-1, cx)))
            .on_action(cx.listener(|this, _: &SeekForward, _, cx| this.seek_by(1, cx)))
            .on_action(cx.listener(|this, _: &VolumeUp, _, cx| this.nudge_volume(1, cx)))
            .on_action(cx.listener(|this, _: &VolumeDown, _, cx| this.nudge_volume(-1, cx)))
            .on_action(cx.listener(|this, _: &OpenFiles, window, cx| this.open_files(window, cx)))
            .on_action(cx.listener(|this, _: &CycleRepeat, _, cx| this.cycle_repeat(cx)))
            .on_action(cx.listener(|this, _: &ToggleShuffle, _, cx| this.toggle_shuffle(cx)))
            .on_action(cx.listener(|this, _: &ScaleUp, window, cx| {
                let scale = step_scale(this.settings.scale, true);
                this.rescale(scale, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ScaleDown, window, cx| {
                let scale = step_scale(this.settings.scale, false);
                this.rescale(scale, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ScaleReset, window, cx| {
                this.rescale(DEFAULT_SCALE, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &FindTrack, window, cx| {
                    this.open_bar(Bar::Search, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &OpenUrl, window, cx| this.open_bar(Bar::Url, window, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseBar, window, cx| this.close_bar(window, cx)))
            .on_action(
                cx.listener(|this, _: &OpenFileInfo, window, cx| this.open_tag_window(window, cx)),
            )
            .on_action(cx.listener(|this, _: &QueueTracks, _, cx| this.queue_tracks(cx)))
            .on_action(cx.listener(|this, _: &RemoveTracks, _, cx| this.remove_tracks(cx)))
            .on_action(cx.listener(|this, _: &SelectAllTracks, _, cx| this.select_all_tracks(cx)))
            .on_action(cx.listener(|this, action: &ListAction, window, cx| {
                this.list_command(action.0, window, cx)
            }))
            .on_action(cx.listener(|this, action: &PresetAction, window, cx| {
                this.preset_command(action.0.clone(), window, cx)
            }))
            .child(self.title_strip(cx))
            .child(
                // Files dropped on the player itself play at once, as Open
                // does (BS25); on the playlist they go where they land.
                div()
                    .id("main-drop")
                    .flex_none()
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        this.add_paths(paths.paths().to_vec(), Insert::EndAndPlay, cx)
                    }))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(self.u(super::layout::MAIN_HEIGHT))
                            .flex_none()
                            // Drawn again only when the player changes. The
                            // glasses beside it draw themselves each frame, so
                            // they are not inside it: a view that moves marks
                            // the views around it as changed (BS47).
                            .child(
                                self.main_view.clone().cached(
                                    StyleRefinement::default()
                                        .w_full()
                                        .h(self.u(super::layout::MAIN_HEIGHT))
                                        .flex_none(),
                                ),
                            )
                            .child(self.left_view.clone())
                            .child(self.right_view.clone()),
                    ),
            );
        // A shown playlist draws the equalizer over its top; alone, the
        // equalizer sits under the main section (spec 2, BS35).
        if self.settings.show_playlist {
            root.child(
                self.playlist_view.clone().cached(
                    StyleRefinement::default()
                        .w_full()
                        .h(self.u(self.settings.playlist_height))
                        .flex_none(),
                ),
            )
        } else if self.settings.show_equalizer {
            root.child(self.equalizer_section(true, cx))
        } else {
            root
        }
    }
}

/// While a slider or the playlist's edge is dragged, the pointer is followed
/// wherever it goes and the drag ends wherever the button comes up. A
/// listener on an element hears the pointer only over that element: the
/// playlist's edge, dragged down, lost the pointer as soon as it passed the
/// window's bottom, so the playlist never grew (BS35).
///
/// It is drawn all the time, not only during a drag: a touchpad tap presses
/// and releases before the next frame, and a listener added by that frame
/// never hears the release.
fn drag_tracker(player: Entity<Player>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let moving = player.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                moving.update(cx, |this, cx| {
                    if this.drag.is_none() {
                        return;
                    }
                    if event.pressed_button == Some(MouseButton::Left) {
                        this.drag_to(event.position, window, cx);
                    } else {
                        // The button came up where the window heard nothing.
                        this.end_drag(cx);
                    }
                });
            });
            let releasing = player.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                    releasing.update(cx, |this, cx| {
                        if this.drag.is_some() {
                            this.end_drag(cx);
                        }
                    });
                }
            });
        },
    )
    .absolute()
    .size_0()
}

#[cfg(test)]
mod key_tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{FindTrack, INPUT_CONTEXT, KEY_CONTEXT, window_bindings};
    use gpui_kit::{Action as _, NoAction};

    /// The keys bound to `action` in `context`: each key, and whether Ctrl
    /// (Cmd on macOS) goes with it.
    fn keys(action: &str, context: &str) -> Vec<(String, bool)> {
        window_bindings()
            .iter()
            .filter(|binding| {
                binding.action().name() == action
                    && binding
                        .predicate()
                        .is_some_and(|predicate| predicate.to_string() == context)
            })
            .map(|binding| {
                let keystroke = &binding.keystrokes()[0];
                let modifiers = keystroke.modifiers();
                (
                    keystroke.key().to_string(),
                    modifiers.control || modifiers.platform,
                )
            })
            .collect()
    }

    /// BS37: J and Ctrl+F (Cmd+F) open the search. In a text field J is a
    /// letter, while Ctrl+F still reaches the window and brings the cursor
    /// back to the search.
    #[test]
    fn j_and_ctrl_f_open_the_search() {
        assert_eq!(
            keys(FindTrack.name(), KEY_CONTEXT),
            [("j".to_string(), false), ("f".to_string(), true)]
        );
        let field = keys(NoAction.name(), INPUT_CONTEXT);
        assert!(field.contains(&("j".to_string(), false)));
        assert!(!field.iter().any(|(key, _)| key == "f"));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{HideApp, HideWindow, Quit, menus};
    use gpui_kit::{Action as _, Menu, MenuItem};

    fn action_names(menu: &Menu) -> Vec<&'static str> {
        menu.items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action { action, .. } => Some(action.name()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_mac_menus_quit_hide_and_close() {
        let menus = menus();
        let titles: Vec<_> = menus.iter().map(|m| m.name.to_string()).collect();
        assert_eq!(titles, [crate::config::PRODUCT_NAME, "Window"]);
        for action in [Quit.name(), HideApp.name()] {
            assert!(action_names(&menus[0]).contains(&action), "{action}");
        }
        assert!(action_names(&menus[1]).contains(&HideWindow.name()));
    }
}
