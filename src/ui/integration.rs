//! The player's side of what happens outside its window: commands from the
//! tray, the global hotkeys and the media keys; files from a second launch;
//! what the tray, the track-change card and the system media panel show; the
//! Settings window and its changes; the window's position; resume after a
//! restart (spec 2, 7, 8, 9, 11).

use super::card::{self, CardText};
use super::from_outside::Loading;
use super::playlist_ops::Insert;
use super::settings_window::{self, Change, SettingsWindow};
use super::{Player, Track, platform};
use crate::audio::Status;
use crate::inbox::Playback;
use crate::instance::Open;
use crate::playlist::{Advance, Location};
use crate::resume::{self, Resume};
use crate::system_media::{NowPlaying, State};
use crate::window_frame::{Frame, Opening};
use gpui_kit::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// While a track plays, its position is written this often, so a crash or a
/// shutdown loses little of it.
const RESUME_EVERY: Duration = Duration::from_secs(10);
/// The window's position is saved this long after it stops moving.
const POSITION_SAVE_DELAY: Duration = Duration::from_secs(1);

/// What the main loop needs from the player for the tray, the card and the
/// media panel.
pub struct Outside {
    pub tooltip: String,
    pub playing: bool,
    /// The track the engine has, to notice when it changes.
    pub track: Option<u64>,
    pub card: Option<CardText>,
    /// The track's file, when its album number isn't known yet: the main
    /// loop reads it for the card (G9).
    pub number_file: Option<PathBuf>,
    /// The track's file, where the card looks for its cover (BS32).
    pub cover_file: Option<PathBuf>,
    pub now_playing: NowPlaying,
    pub track_card: crate::settings::TrackCard,
    pub tray_animation: bool,
    pub reduce_motion: bool,
    pub bar_falloff: u8,
    pub peak_falloff: u8,
    pub scale: f32,
}

impl Player {
    /// A command from the tray, a global hotkey or the media keys.
    pub(crate) fn playback(&mut self, playback: Playback, cx: &mut Context<Self>) {
        match playback {
            Playback::PlayPause => self.play_pause(cx),
            Playback::Play => self.play(cx),
            Playback::Pause => {
                if self.engine.status() == Status::Playing {
                    self.pause(cx);
                }
            }
            Playback::Stop => self.stop(cx),
            Playback::Next => self.next(cx),
            Playback::Previous => self.previous(cx),
            Playback::VolumeUp => self.nudge_volume(1, cx),
            Playback::VolumeDown => self.nudge_volume(-1, cx),
        }
    }

    /// Files from a second launch or from Finder (spec 8, BS25): to the end
    /// of the playlist, the first playing, like a double click; or only added
    /// ("Add to Bitstream").
    pub(crate) fn open(&mut self, open: Open, cx: &mut Context<Self>) {
        let insert = if open.play {
            Insert::EndAndPlay
        } else {
            Insert::End
        };
        self.add_paths(open.files, insert, cx);
    }

    /// The card for the track the engine has.
    fn card_text(&self) -> Option<CardText> {
        let track = self.track.as_ref()?;
        let position = self.playlist.index_of(track.id).map(|index| index + 1);
        let number = track.span.map(|span| span.number).or(track.meta.track);
        Some(card::card_text(
            position,
            self.playlist.len(),
            &track.meta,
            number,
            &track.fallback(),
        ))
    }

    pub(crate) fn outside(&self) -> Outside {
        let (tooltip, playing) = self.tray_state();
        let track = self.track.as_ref();
        let state = match self.engine.status() {
            Status::Playing => State::Playing,
            Status::Paused => State::Paused,
            Status::Stopped => State::Stopped,
        };
        Outside {
            tooltip,
            playing,
            track: track.map(|track| track.id),
            card: self.card_text(),
            number_file: track
                .filter(|track| track.span.is_none() && track.meta.track.is_none())
                .and_then(|track| track.location.file().map(PathBuf::from)),
            cover_file: track.and_then(|track| track.location.file().map(PathBuf::from)),
            now_playing: NowPlaying {
                title: track.map(|track| match (&track.location, &self.stream_title) {
                    (Location::Url(_), Some(title)) => title.clone(),
                    _ => track.meta.title.clone().unwrap_or_else(|| track.fallback()),
                }),
                artist: track.and_then(|track| track.meta.artist.clone()),
                album: track.and_then(|track| track.meta.album.clone()),
                duration: track.and_then(|track| track.meta.duration),
                state,
                position: self.position(),
            },
            track_card: self.settings.track_card,
            tray_animation: self.settings.tray_animation,
            reduce_motion: self.reduce_motion,
            bar_falloff: self.settings.vis.bar_falloff,
            peak_falloff: self.settings.vis.peak_falloff,
            scale: self.scale(),
        }
    }

    /// The album number read for a track the playlist kept from before
    /// numbers were stored: kept with the track and saved with the playlist.
    pub(crate) fn set_track_number(&mut self, id: u64, number: u32) {
        if self.playlist.set_track_number(id, number) {
            self.playlist_changed();
        }
        if let Some(track) = self.track.as_mut().filter(|track| track.id == id) {
            track.meta.track = Some(number);
        }
    }

    /// A change from the Settings window (spec 11), applied at once and
    /// saved.
    pub(crate) fn apply(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        match change {
            Change::AlwaysOnTop(on) => {
                if on != self.settings.always_on_top {
                    self.toggle_always_on_top(window, cx);
                }
                return;
            }
            Change::Scale(scale) => {
                self.rescale(scale, window, cx);
                return;
            }
            Change::TrackCard(choice) => self.settings.track_card = choice,
            Change::TrayAnimation(on) => self.settings.tray_animation = on,
            Change::OutputDevice(device) => {
                self.engine.set_device(device.clone());
                self.settings.output_device = device;
            }
            Change::ExclusiveMode(on) => {
                #[cfg(windows)]
                self.engine.set_exclusive(on);
                self.settings.exclusive_mode = on;
            }
            Change::ReplayGain(mode) => {
                self.engine.set_replay_gain(mode);
                self.settings.replay_gain = mode;
            }
            Change::Resume(on) => {
                self.settings.resume = on;
                self.save_resume();
            }
            Change::Vis(vis) => {
                self.settings.vis = vis;
                self.bars.clear();
            }
            Change::UpdateCheck(on) => self.settings.update_check = on,
            Change::TellAiAgents(on) => {
                if let Err(why) = self.tell_ai_agents(on) {
                    log::warn!("{why}");
                }
            }
            Change::Hotkey(action, hotkey) => self.settings.hotkeys.set(action, hotkey),
            Change::ResetHotkeys => self.settings.hotkeys = crate::hotkeys::Bindings::default(),
        }
        self.save_settings();
        cx.notify();
    }

    /// Put the guide for AI agents in, or take it away (spec 8.1, BS64): the
    /// folders it went to or left.
    pub(crate) fn tell_ai_agents(&mut self, on: bool) -> Result<Vec<PathBuf>, String> {
        self.settings.tell_ai_agents = on;
        let (Some(home), Some(program)) = (self.home.clone(), crate::skill::program()) else {
            return Err("The home folder isn't known, so the guide has nowhere to go.".into());
        };
        let done = crate::skill::put(on, &home, &program)
            .map_err(|e| format!("Couldn't change the guide for AI agents: {e}"))?;
        self.settings.skill_version = on.then(|| crate::skill::VERSION.to_string());
        Ok(done.changed)
    }

    /// Title bar menu, Settings... (spec 11): open the Settings window, or
    /// bring it up when it is open already.
    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.settings_window
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
        {
            return;
        }
        self.settings_window = None;
        let player = cx.entity();
        let display = window.display(cx).map(|display| display.id());
        let room = settings_window::work_area(window, cx);
        let size = settings_window::window_size(self.settings.scale, room);
        let opening = Opening::centered(display, size, cx);
        let options = WindowOptions {
            window_bounds: Some(opening.bounds),
            display_id: opening.display,
            titlebar: Some(TitlebarOptions {
                title: Some(format!("{} Settings", crate::config::PRODUCT_NAME).into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            app_owns_titlebar_drag: true,
            is_resizable: false,
            ..Default::default()
        };
        let on_top = self.settings.always_on_top;
        let task = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| SettingsWindow::new(player, window, cx))
        });
        cx.spawn(async move |this: WeakEntity<Player>, cx: &mut AsyncApp| {
            match task.await {
                Ok((handle, _)) => {
                    if let Ok(native) = handle.update(cx, |_, window, _| platform::native(window)) {
                        platform::make_square(native);
                        // Above a player that stays on top, not behind it.
                        if on_top {
                            platform::set_always_on_top(native, true);
                        }
                    }
                    let _ = this.update(cx, |this, _| this.settings_window = Some(handle));
                }
                Err(e) => log::error!("cannot open the Settings window: {e}"),
            }
        })
        .detach();
    }

    /// The Settings window follows Always on top, so it never opens behind
    /// the player.
    pub(crate) fn settings_window_on_top(&self, on: bool, cx: &mut Context<Self>) {
        let Some(handle) = self.settings_window else {
            return;
        };
        if let Ok(native) = handle.update(cx, |_, window, _| platform::native(window)) {
            cx.spawn(async move |_, _| platform::set_always_on_top(native, on))
                .detach();
        }
    }

    /// At launch: open the track the player was on, paused where it was
    /// (spec 9). Nothing happens when it is no longer in the playlist.
    pub(crate) fn resume_last(&mut self) {
        let Some(resume) = resume::load(&self.resume_path) else {
            return;
        };
        let Some(index) = resume::find(self.playlist.entries(), &resume) else {
            log::info!("the last track is no longer in the playlist");
            return;
        };
        self.playlist.resume_to(index);
        let Some((_, entry)) = self.playlist.current() else {
            return;
        };
        let track = Track::of(entry);
        // A station is never resumed: it plays on without the player.
        if track.location.file().is_none() {
            return;
        }
        if self.eq.track_started(&track.key()) {
            self.save_equalizer();
        }
        self.engine
            .cue(track.for_engine(), track.start() + resume.position);
        self.loading = Some(Loading::Resume);
        self.track_came = Advance::User;
        self.listening = super::transport::listening_to(&track);
        self.track = Some(track);
        self.reveal_current();
    }

    /// Write the track and position for the next launch, or forget them when
    /// nothing plays or Resume is off.
    pub(crate) fn save_resume(&mut self) {
        self.resume_saved = Instant::now();
        let track = self
            .track
            .as_ref()
            .filter(|_| self.settings.resume && self.error.is_none())
            .filter(|track| track.location.file().is_some());
        let Some(track) = track else {
            resume::clear(&self.resume_path);
            return;
        };
        let position = match self.engine.status() {
            Status::Stopped => 0.,
            Status::Playing | Status::Paused => self.position(),
        };
        let resume = Resume {
            track: track.key(),
            position,
        };
        if let Err(e) = resume::save(&self.resume_path, &resume) {
            log::warn!("cannot save the track to resume: {e:#}");
        }
    }

    /// Called on the refresh tick: the position of a playing track, every
    /// few seconds.
    pub(crate) fn save_resume_if_due(&mut self) {
        if self.engine.status() == Status::Playing && self.resume_saved.elapsed() >= RESUME_EVERY {
            self.save_resume();
        }
    }

    /// The window moved (spec 2): its position is saved once it rests. A
    /// minimized window keeps the place it will come back to.
    pub(crate) fn window_moved(&mut self, window: &Window, cx: &App) {
        let Some(frame) = Frame::of(window, cx) else {
            return;
        };
        let place = (Some((frame.x, frame.y)), frame.monitor);
        if (self.settings.window_position, self.settings.window_monitor) != place {
            (self.settings.window_position, self.settings.window_monitor) = place;
            self.moved = Some(Instant::now());
        }
    }

    pub(crate) fn save_position_if_due(&mut self) {
        if self
            .moved
            .is_some_and(|moved| moved.elapsed() >= POSITION_SAVE_DELAY)
        {
            self.moved = None;
            self.save_settings();
        }
    }
}
