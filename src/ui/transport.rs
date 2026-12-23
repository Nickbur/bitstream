//! What the transport buttons, the keys and the tray do: play, pause, stop,
//! previous, next, open, seek, volume and balance, between the playlist and
//! the engine; and the sliders' drags.

use super::from_outside::Loading;
use super::play_state::Skip;
use super::{Drag, Link, Player, Track};
use crate::audio::{Event, Input, Status, StreamInfo};
use crate::eq;
use crate::playlist::{Advance, Location, Repeat};
use crate::plays::Listening;
use crate::settings;
use gpui_kit::*;
use std::time::{Duration, Instant};

/// How long a slider's readout stays after the slider is let go.
pub(crate) const READOUT_LINGER: Duration = Duration::from_millis(1200);

/// A seek the window asked for, whose place it shows until the engine's
/// position is from after it (BS51).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SeekHold {
    /// Seconds into the file.
    pub target: f64,
    /// The engine's number for this seek.
    pub generation: u64,
    pub since: Instant,
}

/// How long a seek's place is shown at the most: a seek the engine never
/// carries out (it was dropped by a new track) must not freeze the display.
const SEEK_HOLD_MAX: Duration = Duration::from_secs(2);

/// The position to show: the engine's, `heard` with the last seek it has
/// carried out `applied`; but while a seek that came later is waiting, its
/// target. The last of several quick seeks is the one held, and a seek the
/// engine couldn't make (a station) is carried out all the same and so
/// releases the hold.
pub(crate) fn displayed_position(
    heard: f64,
    applied: u64,
    hold: Option<&SeekHold>,
    now: Instant,
) -> f64 {
    match hold {
        Some(hold)
            if applied < hold.generation
                && now.saturating_duration_since(hold.since) < SEEK_HOLD_MAX =>
        {
            hold.target
        }
        _ => heard,
    }
}

/// Left and Right seek by this much (spec 7).
const SEEK_STEP: f64 = 5.;
/// What the title says when a track should play and no output device opens
/// (spec 3, Errors: what happened and what to do).
const NO_OUTPUT: &str =
    "No sound output: connect speakers or headphones, or choose a device in Settings, Playback";
/// Up and Down move the volume by this much.
const VOLUME_STEP: f32 = 0.05;
/// An equalizer slider's thumb is this tall; its centre follows the pointer.
pub(crate) const EQ_THUMB: f32 = 6.;

/// The playlist's height while an edge of the window is dragged (spec 2): the
/// height at the press plus how far the pointer has taken the edge outward
/// since (down for the bottom edge, up for the top one), in pixels turned
/// into design units, kept to the `room` the screen leaves and to its range.
/// The pointer runs ahead of the window, past its edge, and the window
/// catches up (BS35).
fn stretched(height: f32, outward: f32, scale: f32, room: Option<f32>) -> f32 {
    let height = height + outward / scale;
    settings::playlist_height(room.map_or(height, |room| height.min(room)))
}

/// Where the pointer is on the screen, in pixels counted down: the system's
/// own reading, which the window moving under the pointer doesn't change.
/// Without one (the tests' windows), GPUI's: the window's place plus the
/// pointer's place in it.
pub(crate) fn screen_y(window: &Window, position: Point<Pixels>) -> f32 {
    super::platform::pointer_y(super::platform::native(window))
        .unwrap_or_else(|| f32::from(window.bounds().origin.y + position.y))
}

/// Whether Play in the window opens files instead (G11): the playlist is
/// empty and nothing plays. A paused track, or one still playing after the
/// list was cleared, goes on as Play says.
fn play_opens_files(empty: bool, status: Status) -> bool {
    empty && status == Status::Stopped
}

/// Why the seek bar takes no input, for its tooltip (unslop 5.8: a control
/// that does nothing says why); none while seeking works.
pub(crate) fn seek_hint(
    has_track: bool,
    failed: bool,
    status: Status,
    length_known: bool,
) -> Option<&'static str> {
    if !has_track {
        Some("Play a track to seek in it")
    } else if failed {
        Some("This track didn't play, so there is nothing to seek")
    } else if status == Status::Stopped {
        Some("Seeking works while a track plays or is paused")
    } else if !length_known {
        Some("The track's length isn't known, so it can't be sought")
    } else {
        None
    }
}

/// The count of what is heard of `track`; none for a station.
pub(crate) fn listening_to(track: &Track) -> Option<Listening> {
    track.location.file().map(|_| Listening::to(track.key()))
}

impl Player {
    /// Seconds into the current track: the engine's position less where a
    /// CUE track starts in its file.
    pub(crate) fn position(&self) -> f64 {
        let start = self.track.as_ref().map_or(0., Track::start);
        let (heard, applied) = self.engine.position_report();
        let shown = displayed_position(heard, applied, self.seek_hold.as_ref(), Instant::now());
        (shown - start).max(0.)
    }

    /// The length of the current track, when it is known.
    pub(crate) fn current_duration(&self) -> Option<f64> {
        self.track.as_ref()?.meta.duration
    }

    /// Whether the seek bar takes input: a track plays or is paused and its
    /// length is known. With no track, a failed one or a stopped one it
    /// looks inactive (spec 3, BS27).
    pub(crate) fn seekable(&self) -> bool {
        self.seek_hint().is_none()
    }

    /// Why the seek bar takes no input now, if it doesn't.
    pub(crate) fn seek_hint(&self) -> Option<&'static str> {
        seek_hint(
            self.track.is_some(),
            self.error.is_some(),
            self.engine.status(),
            self.current_duration().is_some_and(|d| d > 0.),
        )
    }

    /// Play the current track from the start, or the next one.
    fn play_current(&mut self) {
        match self.playlist.current() {
            Some((index, _)) => {
                self.start(index, Advance::User);
            }
            None => self.advance(Advance::User),
        }
    }

    /// Make `index` current by hand and start it.
    pub(crate) fn start(&mut self, index: usize, came: Advance) {
        self.playlist.set_current(index);
        self.play_chosen(came);
    }

    /// Start the track the playlist made current itself, by Next or
    /// Previous: the shuffle history stays as it is (spec 3, BS42).
    fn play_chosen(&mut self, came: Advance) {
        if let Some(track) = self.take_current(came) {
            self.engine.load(track.for_engine(), true);
            self.loading = Some(Loading::Play);
        }
    }

    /// The playlist's current entry becomes the track the display shows:
    /// its error and station state cleared, its preset applied (AUTO), the
    /// next track worked out afresh. The engine is told by the caller.
    fn take_current(&mut self, came: Advance) -> Option<Track> {
        let (index, _) = self.playlist.current()?;
        // A row not read yet is read first, as it starts (BS49).
        if let Some(job) = self.playlist.read_job(index) {
            self.reader.read_first(job);
        }
        let (_, entry) = self.playlist.current()?;
        let track = Track::of(entry);
        let key = entry.key();
        self.playlist.mark_failed(track.id, false);
        self.error = None;
        self.stream_title = None;
        self.link = matches!(track.location, Location::Url(_)).then_some(Link::Connecting);
        self.title_offset = 0.;
        self.track_came = came;
        self.next_sent = None;
        self.shuffle_draw = fastrand::u64(..);
        if self.eq.track_started(&key) {
            self.save_equalizer();
        }
        self.listening = listening_to(&track);
        self.track = Some(track.clone());
        self.reveal_current();
        Some(track)
    }

    /// Shuffle's pick for the track after the current one (`shuffle_draw`).
    fn pick(&self) -> impl FnMut(usize) -> usize + use<> {
        let draw = self.shuffle_draw;
        move |n: usize| (draw % n.max(1) as u64) as usize
    }

    /// Play what comes next as the queue, shuffle and repeat say. A track
    /// reached on its own that can't play is passed over when the engine
    /// reports it (`take_engine_events`).
    pub(crate) fn advance(&mut self, how: Advance) {
        self.advance_repeating(how, self.settings.repeat);
    }

    /// Leave a track that failed on its own for what follows it. Repeat one
    /// would pick the same track again, so it is left out of this pick.
    fn pass_over(&mut self) {
        let repeat = match self.settings.repeat {
            Repeat::One => Repeat::Off,
            repeat => repeat,
        };
        self.advance_repeating(Advance::TrackEnd, repeat);
    }

    fn advance_repeating(&mut self, how: Advance, repeat: Repeat) {
        let mut pick = self.pick();
        let shuffle = self.settings.shuffle;
        if self
            .playlist
            .next(how, repeat, shuffle, &mut pick)
            .is_some()
        {
            self.play_chosen(how);
        }
    }

    /// The track that plays when the current one ends, for the engine to
    /// open ahead (spec 9, gapless). A station plays on, so nothing follows
    /// it; a stopped track has nothing to hand over.
    fn upcoming(&self) -> Option<crate::audio::Track> {
        let current = self.track.as_ref()?;
        if matches!(current.location, Location::Url(_)) || self.engine.status() == Status::Stopped {
            return None;
        }
        let mut pick = self.pick();
        let index =
            self.playlist
                .upcoming(self.settings.repeat, self.settings.shuffle, &mut pick)?;
        self.playlist
            .get(index)
            .filter(|entry| {
                entry
                    .location
                    .file()
                    .is_none_or(|file| !self.binning.iter().any(|binned| binned == file))
            })
            .map(|entry| Track::of(entry).for_engine())
    }

    /// Tell the engine what comes next when that changed: the playlist,
    /// the queue, shuffle or repeat moved, or a new track started.
    pub(crate) fn sync_next(&mut self) {
        let next = self.upcoming();
        if self.next_sent.as_ref() != Some(&next) {
            self.engine.set_next(next.clone());
            self.next_sent = Some(next);
        }
    }

    /// After a failure: whether to move on. Only a track that came on its
    /// own is passed over, and only for one round of the list.
    fn passes_failure(&mut self) -> bool {
        if self.track_came != Advance::TrackEnd || self.failures >= self.playlist.len() {
            return false;
        }
        self.failures += 1;
        true
    }

    /// Play: resume a paused track, or start the current one (spec 3).
    pub(crate) fn play(&mut self, cx: &mut Context<Self>) {
        match self.engine.status() {
            Status::Paused => self.engine.play(),
            Status::Playing | Status::Stopped => self.play_current(),
        }
        cx.notify();
    }

    /// Play from the window (the button, X, Space): with nothing to play, it
    /// opens files as the eject button does (G11). The tray, the media keys
    /// and the hotkeys work with the window out of sight, so they stay with
    /// `play`.
    pub(crate) fn play_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if play_opens_files(self.playlist.is_empty(), self.engine.status()) {
            self.open_files(window, cx);
        } else {
            self.play(cx);
        }
    }

    /// Pause: pause a playing track, resume a paused one.
    pub(crate) fn pause(&mut self, cx: &mut Context<Self>) {
        match self.engine.status() {
            Status::Playing => self.engine.pause(),
            Status::Paused => self.engine.play(),
            Status::Stopped => {}
        }
        cx.notify();
    }

    /// Space and the tray's Play/Pause.
    pub(crate) fn play_pause(&mut self, cx: &mut Context<Self>) {
        if self.engine.status() == Status::Stopped {
            self.play(cx);
        } else {
            self.pause(cx);
        }
    }

    pub(crate) fn stop(&mut self, cx: &mut Context<Self>) {
        self.engine.stop();
        self.loading = None;
        cx.notify();
    }

    /// Next from any place (the button, B, the tray, the media keys, the
    /// hotkeys): the play state icon shows it for a moment (spec 3, BS35).
    pub(crate) fn next(&mut self, cx: &mut Context<Self>) {
        self.show_skip(Skip::Next);
        self.advance(Advance::User);
        cx.notify();
    }

    pub(crate) fn previous(&mut self, cx: &mut Context<Self>) {
        self.show_skip(Skip::Previous);
        if self.playlist.previous(self.settings.shuffle).is_some() {
            self.play_chosen(Advance::User);
        }
        cx.notify();
    }

    /// Open (spec 3, BS25): the chosen files go to the end of the playlist
    /// and the first of them plays at once, like a double click on a file;
    /// the playlist is never wiped.
    pub(crate) fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = super::playlist_ops::audio_dialog("Open").set_parent(&*window);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let Some(files) = dialog.pick_files().await else {
                return;
            };
            let paths = files.iter().map(|f| f.path().to_path_buf()).collect();
            let _ = this.update(cx, |this, cx| {
                this.add_paths(paths, super::playlist_ops::Insert::EndAndPlay, cx)
            });
        })
        .detach();
    }

    /// Jump to `fraction` of the current track.
    pub(crate) fn seek_to(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if let Some(duration) = self.current_duration()
            && self.seekable()
        {
            let start = self.track.as_ref().map_or(0., Track::start);
            self.seek_file_to(start + f64::from(fraction.clamp(0., 1.)) * duration, cx);
        }
    }

    /// Jump to `secs` into the current track, as the system media panel's
    /// slider asks; where a seek can't happen nothing moves.
    pub(crate) fn seek_in_track(&mut self, secs: f64, cx: &mut Context<Self>) {
        if let Some(length) = self.current_duration().filter(|length| *length > 0.) {
            self.seek_to((secs / length) as f32, cx);
        }
    }

    /// Ask the engine to go to `secs` of the file, and show that place at
    /// once: the thumb, the fill and the clock stand there until the engine
    /// has gone (BS51).
    fn seek_file_to(&mut self, secs: f64, cx: &mut Context<Self>) {
        let generation = self.engine.seek(secs);
        self.seek_hold = Some(SeekHold {
            target: secs,
            generation,
            since: Instant::now(),
        });
        self.main_view.update(cx, |_, cx| cx.notify());
        self.left_view.update(cx, |_, cx| cx.notify());
    }

    /// Left and Right: seek by five seconds.
    pub(crate) fn seek_by(&mut self, step: i8, cx: &mut Context<Self>) {
        if let Some(duration) = self.current_duration()
            && self.seekable()
        {
            let start = self.track.as_ref().map_or(0., Track::start);
            let target = self.position() + f64::from(step) * SEEK_STEP;
            self.seek_file_to(start + target.clamp(0., duration), cx);
        }
        cx.notify();
    }

    /// Up and Down: the volume by a twentieth.
    pub(crate) fn nudge_volume(&mut self, step: i8, cx: &mut Context<Self>) {
        let volume = self.settings.volume + f32::from(step) * VOLUME_STEP;
        self.volume_to(volume, cx);
    }

    /// Set the volume without a drag: the readout shows it for a moment, as
    /// after one.
    pub(crate) fn volume_to(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.set_volume(volume);
        self.finish_slider(crate::format::volume(self.settings.volume), cx);
    }

    /// The same for the balance.
    pub(crate) fn balance_to(&mut self, balance: f32, cx: &mut Context<Self>) {
        self.set_balance(balance);
        self.finish_slider(crate::format::balance(self.settings.balance), cx);
    }

    fn finish_slider(&mut self, readout: String, cx: &mut Context<Self>) {
        self.readout = Some((readout, Instant::now() + READOUT_LINGER));
        self.save_settings();
        cx.notify();
    }

    pub(super) fn set_volume(&mut self, volume: f32) {
        self.settings.volume = volume.clamp(0., 1.);
        self.engine.set_volume(self.settings.volume);
    }

    pub(super) fn set_balance(&mut self, balance: f32) {
        // The middle snaps, so centre is easy to find by hand.
        let balance = if balance.abs() < 0.08 { 0. } else { balance };
        self.settings.balance = balance.clamp(-1., 1.);
        self.engine.set_balance(self.settings.balance);
    }

    /// A press on a slider or the playlist's edge starts a drag there.
    pub(crate) fn begin_drag(
        &mut self,
        drag: Drag,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.drag = Some(drag);
        self.follow_drag(position, None, cx);
    }

    /// Where the pointer is on a slider: 0..1 along `rect`.
    fn fraction(&self, rect: super::layout::Rect, x: Pixels) -> f32 {
        let start = f32::from(self.u(rect.0));
        let width = f32::from(self.u(rect.2));
        ((f32::from(x) - start) / width).clamp(0., 1.)
    }

    /// Where the pointer is on an equalizer slider, from its top: 0..1.
    fn eq_fraction(&self, y: Pixels) -> f32 {
        use super::layout::{EQ_SLIDER_HEIGHT, EQ_SLIDER_TOP};
        let top = super::layout::SECTIONS_TOP + EQ_SLIDER_TOP + EQ_THUMB / 2.;
        let travel = EQ_SLIDER_HEIGHT - EQ_THUMB;
        ((f32::from(y) / self.scale() - top) / travel).clamp(0., 1.)
    }

    /// The pointer moved while dragging: follow it.
    pub(crate) fn drag_to(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_drag(position, Some(window), cx);
    }

    fn follow_drag(
        &mut self,
        position: Point<Pixels>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        use super::layout::{BALANCE, SEEK, VOLUME};
        let Some(drag) = self.drag else {
            return;
        };
        let readout = match drag {
            Drag::Seek(_) => {
                let fraction = self.fraction(SEEK, position.x);
                self.drag = Some(Drag::Seek(fraction));
                self.current_duration()
                    .map(|total| crate::format::seek(f64::from(fraction) * total, total))
            }
            Drag::Volume => {
                self.set_volume(self.fraction(VOLUME, position.x));
                Some(crate::format::volume(self.settings.volume))
            }
            Drag::Balance => {
                self.set_balance(self.fraction(BALANCE, position.x) * 2. - 1.);
                Some(crate::format::balance(self.settings.balance))
            }
            Drag::Equalizer(slider) => {
                self.eq
                    .set_slider(slider, eq::db_at(self.eq_fraction(position.y)));
                Some(super::equalizer::readout(slider, self.eq.curve.get(slider)))
            }
            Drag::BottomEdge { from, height } => {
                if let Some(window) = window {
                    self.stretch_playlist(height, from, f32::from(position.y), window, cx);
                }
                None
            }
            Drag::TopEdge { from, height } => {
                if let Some(window) = window {
                    self.stretch_from_top(height, from, position, window, cx);
                }
                None
            }
        };
        self.readout = readout.map(|text| (text, Instant::now() + READOUT_LINGER));
        cx.notify();
    }

    /// The playlist's edge moved to `pointer`, pressed at `from` when the
    /// section was `height` tall: the section follows, as far as the screen
    /// goes.
    fn stretch_playlist(
        &mut self,
        height: f32,
        from: f32,
        pointer: f32,
        window: &mut Window,
        cx: &App,
    ) {
        let room = window.display(cx).map(|display| {
            let bottom = display.bounds().bottom();
            let top = window.bounds().origin.y;
            f32::from(bottom - top) / self.scale() - super::layout::SECTIONS_TOP
        });
        let height = stretched(height, pointer - from, self.scale(), room);
        if height != self.settings.playlist_height {
            self.settings.playlist_height = height;
            window.resize(self.window_size());
        }
    }

    /// The window's top edge moved with the pointer, pressed at `from` (see
    /// [`Drag::TopEdge`]) when the playlist was `height` tall: the playlist
    /// follows and the window grows or shrinks upward with its bottom in
    /// place, its top no higher than the top of the screen's work area,
    /// under the macOS menu bar.
    fn stretch_from_top(
        &mut self,
        height: f32,
        from: f32,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &App,
    ) {
        let native = super::platform::native(window);
        let room = super::platform::tallest_keeping_bottom(native)
            .map(|tallest| tallest / self.scale() - super::layout::SECTIONS_TOP);
        let pointer = screen_y(window, position);
        let height = stretched(height, from - pointer, self.scale(), room);
        if height != self.settings.playlist_height {
            self.settings.playlist_height = height;
            let size = self.window_size();
            if !super::platform::resize_keeping_bottom(native, f32::from(size.height), cx) {
                window.resize(size);
            }
        }
    }

    /// The button went up: a seek happens now, the rest is saved.
    pub(crate) fn end_drag(&mut self, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Seek(fraction)) => {
                self.seek_to(fraction, cx);
                self.readout = None;
            }
            Some(Drag::Volume | Drag::Balance) => {
                self.linger_readout();
                self.save_settings();
            }
            Some(Drag::Equalizer(_)) => {
                self.linger_readout();
                self.save_equalizer();
            }
            Some(Drag::BottomEdge { .. } | Drag::TopEdge { .. }) => self.save_settings(),
            None => {}
        }
        cx.notify();
    }

    fn linger_readout(&mut self) {
        if let Some((_, until)) = &mut self.readout {
            *until = Instant::now() + READOUT_LINGER;
        }
    }

    pub(crate) fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        self.settings.shuffle = !self.settings.shuffle;
        self.save_settings();
        cx.notify();
    }

    pub(crate) fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        self.set_repeat(self.settings.repeat.next(), cx);
    }

    pub(crate) fn set_repeat(&mut self, repeat: Repeat, cx: &mut Context<Self>) {
        self.settings.repeat = repeat;
        self.save_settings();
        cx.notify();
    }

    /// Show or hide the equalizer or the playlist; the window grows or
    /// shrinks with it, except for the equalizer over a shown playlist,
    /// which covers the playlist's top instead (spec 2, BS35).
    pub(crate) fn toggle_section(
        &mut self,
        equalizer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if equalizer {
            self.settings.show_equalizer = !self.settings.show_equalizer;
        } else {
            self.settings.show_playlist = !self.settings.show_playlist;
        }
        self.save_settings();
        window.resize(self.window_size());
        // Hidden, the playlist takes the question over it along: not asked.
        if let Some(asked) = self.question.as_ref()
            && !self.settings.show_playlist
        {
            asked
                .view
                .update(cx, |question, cx| question.cancel(window, cx));
        }
        cx.notify();
    }

    /// Show the playlist if it is hidden: J and Ctrl+L work on it.
    pub(crate) fn show_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.show_playlist {
            self.toggle_section(false, window, cx);
        }
    }

    /// Ctrl+Plus, Ctrl+Minus: the next scale up or down; Ctrl+0: 100%.
    pub(crate) fn rescale(&mut self, scale: u16, window: &mut Window, cx: &mut Context<Self>) {
        if scale == self.settings.scale {
            return;
        }
        self.settings.scale = scale;
        self.save_settings();
        window.resize(self.window_size());
        cx.notify();
    }

    /// Take what the engine reported: a failed track shows why (and is
    /// passed over when it came on its own), a finished one hands over to
    /// the next as the queue, repeat and shuffle say, a gapless hand-over
    /// makes the next track current, a station's title and connection show
    /// in the title. Then the engine hears what comes next.
    pub(crate) fn take_engine_events(&mut self, cx: &mut Context<Self>) {
        for event in self.engine.events() {
            match event {
                Event::Loaded(info) => {
                    self.failures = 0;
                    self.loading = None;
                    // A station's name takes the title from its start.
                    if self.link.take().is_some() {
                        self.title_offset = 0.;
                    }
                    self.learn(&info);
                }
                Event::Advanced(token, info) => self.advanced(token, &info),
                Event::Failed(input, error) => {
                    let ours = self.track.as_ref().is_some_and(|track| {
                        let loaded = track.for_engine().input;
                        // A file of several songs started before it was read
                        // was loaded as a file; it is its first song now.
                        loaded == input
                            || matches!(
                                (&loaded, &input),
                                (Input::Song(a, 0), Input::File(b)) if a == b
                            )
                    });
                    if !ours {
                        continue;
                    }
                    let name = match (&input, &self.track) {
                        (Input::File(path), _) => crate::format::load_error(path, &error.reason()),
                        (Input::Song(_, _), Some(track)) => {
                            format!("{}: {}", track.name(), error.reason())
                        }
                        (Input::Song(path, _), None) => {
                            crate::format::load_error(path, &error.reason())
                        }
                        (Input::Stream(_), Some(track)) => {
                            format!("{}: {}", track.name(), error.reason())
                        }
                        (Input::Stream(url), None) => format!("{url}: {}", error.reason()),
                    };
                    self.error = Some(name);
                    self.loading = None;
                    self.link = None;
                    if let Some(track) = &self.track {
                        self.playlist.mark_failed(track.id, true);
                    }
                    if self.passes_failure() {
                        self.pass_over();
                    }
                }
                Event::Finished => self.advance(Advance::TrackEnd),
                Event::StreamTitle(title) => {
                    self.stream_title = Some(title);
                    self.title_offset = 0.;
                }
                Event::Reconnecting => {
                    self.link = Some(Link::Reconnecting);
                    self.title_offset = 0.;
                }
                // The engine keeps trying and plays once a device is there.
                Event::NoOutput => self.show_notice(NO_OUTPUT.to_string()),
                // The music plays on through the mixer; the title says why
                // for a while (spec 9).
                #[cfg(windows)]
                Event::ExclusiveRefused(refusal) => self.show_notice(refusal.notice()),
            }
            cx.notify();
        }
        self.sync_next();
    }

    /// The track the engine was told comes next is heard now (spec 9): it
    /// becomes current, as the end of a track makes the next one.
    fn advanced(&mut self, token: u64, info: &StreamInfo) {
        self.failures = 0;
        match self.playlist.index_of(token) {
            Some(index) => {
                self.playlist.heard(index, self.settings.shuffle);
                self.take_current(Advance::TrackEnd);
                // It is heard already, a station too.
                self.loading = None;
                self.link = None;
                self.learn(info);
            }
            // It left the playlist just before its turn: the list says
            // what plays instead.
            None => self.advance(Advance::TrackEnd),
        }
    }

    /// What the decoder found in the track playing: the real stream info
    /// for the display (spec 3); a station's name and a length nobody knew
    /// for its playlist row.
    fn learn(&mut self, info: &StreamInfo) {
        let Some(track) = &mut self.track else {
            return;
        };
        track.meta = crate::media::with_stream(&track.meta, info);
        let (id, station) = (track.id, info.station.clone());
        let duration = info.duration.filter(|_| track.span.is_none());
        if let Some(station) = &station
            && track.meta.title.is_none()
        {
            track.meta.title = Some(station.clone());
        }
        let changed = self.playlist.update_meta(id, |meta| {
            let mut changed = false;
            if meta.title.is_none() && meta.artist.is_none() && station.is_some() {
                meta.title.clone_from(&station);
                changed = true;
            }
            if meta.duration.is_none() && duration.is_some() {
                meta.duration = duration;
                changed = true;
            }
            changed
        });
        if changed {
            self.playlist_changed();
        }
    }

    /// The name the title, the tray and the media panel give what plays: a
    /// station's latest title, or the track's name.
    pub(crate) fn playing_name(&self) -> Option<String> {
        let track = self.track.as_ref()?;
        Some(match (&track.location, &self.stream_title) {
            (Location::Url(_), Some(title)) => title.clone(),
            _ => track.name(),
        })
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{SeekHold, displayed_position, play_opens_files, seek_hint, stretched};
    use crate::audio::Status;
    use crate::settings::{PLAYLIST_MAX_HEIGHT, PLAYLIST_MIN_HEIGHT};

    /// BS35: pressed on the edge of a 240-unit playlist at y 420 of a
    /// 426-unit window, the pointer goes well below the window's bottom
    /// before the window catches up; the section follows it all the way.
    #[test]
    fn the_playlist_follows_the_pointer_below_the_window() {
        assert_eq!(stretched(240., 700. - 420., 1., None), 520.);
        assert_eq!(
            stretched(240., 1200. - 420., 1., Some(600.)),
            600.,
            "the screen ends"
        );
        // At 85% the pointer's pixels are fewer design units' worth.
        assert!((stretched(240., 527. - 357., 0.85, None) - 440.).abs() < 1e-3);
        assert_eq!(
            stretched(240., 300. - 420., 1., None),
            120.,
            "shorter, to its lowest"
        );
        assert_eq!(stretched(240., 100. - 420., 1., None), PLAYLIST_MIN_HEIGHT);
        assert_eq!(stretched(240., 1e6, 1., None), PLAYLIST_MAX_HEIGHT);
    }

    /// BS66: the window's top edge, pressed at screen y 300, goes up to 180
    /// and the playlist grows by those 120 pixels; down to 400, it shrinks by
    /// 100. The top of the work area stops it like the screen's bottom stops
    /// the bottom edge.
    #[test]
    fn the_top_edge_stretches_the_playlist_the_other_way() {
        let (from, height) = (300., 240.);
        assert_eq!(stretched(height, from - 180., 1., None), 360.);
        assert_eq!(stretched(height, from - 400., 1., None), 140.);
        assert_eq!(
            stretched(height, from - 20., 1., Some(310.)),
            310.,
            "the work area's top"
        );
        assert_eq!(
            stretched(height, from - 1000., 1., None),
            PLAYLIST_MIN_HEIGHT,
            "no shorter than its lowest"
        );
        // At 200% two pixels are one design unit.
        assert_eq!(stretched(height, from - 180., 2., None), 300.);
    }

    #[test]
    fn play_on_an_empty_playlist_opens_files() {
        assert!(play_opens_files(true, Status::Stopped));
        assert!(!play_opens_files(false, Status::Stopped));
        assert!(
            !play_opens_files(true, Status::Paused),
            "a track taken out of the list still resumes"
        );
        assert!(!play_opens_files(true, Status::Playing));
    }

    #[test]
    fn an_inactive_seek_bar_says_why() {
        assert_eq!(
            seek_hint(false, false, Status::Stopped, false),
            Some("Play a track to seek in it")
        );
        assert_eq!(
            seek_hint(true, true, Status::Stopped, true),
            Some("This track didn't play, so there is nothing to seek")
        );
        assert_eq!(
            seek_hint(true, false, Status::Stopped, true),
            Some("Seeking works while a track plays or is paused")
        );
        assert_eq!(
            seek_hint(true, false, Status::Playing, false),
            Some("The track's length isn't known, so it can't be sought")
        );
        assert_eq!(seek_hint(true, false, Status::Paused, true), None);
        assert_eq!(seek_hint(true, false, Status::Playing, true), None);
    }

    fn hold(target: f64, generation: u64, since: std::time::Instant) -> SeekHold {
        SeekHold {
            target,
            generation,
            since,
        }
    }

    #[test]
    fn a_seek_shows_its_target_until_the_engine_has_gone_there() {
        let now = std::time::Instant::now();
        // No seek: the engine's position.
        assert_eq!(displayed_position(12., 0, None, now), 12.);
        // Asked for, not carried out: the old position is never shown.
        let waiting = hold(90., 3, now);
        assert_eq!(displayed_position(12., 2, Some(&waiting), now), 90.);
        // Carried out: the engine's, which runs on from the target.
        assert_eq!(displayed_position(90.2, 3, Some(&waiting), now), 90.2);
        assert_eq!(displayed_position(95., 4, Some(&waiting), now), 95.);
    }

    #[test]
    fn of_several_quick_seeks_the_last_wins_and_a_failed_one_lets_go() {
        let now = std::time::Instant::now();
        // The engine has done the first of three; the third is held.
        let last = hold(40., 3, now);
        assert_eq!(displayed_position(10.4, 1, Some(&last), now), 40.);
        assert_eq!(displayed_position(55., 2, Some(&last), now), 40.);
        assert_eq!(displayed_position(40.1, 3, Some(&last), now), 40.1);
        // A seek that couldn't be made (a station) is "carried out" with
        // the position where it was: the display follows the engine again.
        let failed = hold(70., 4, now);
        assert_eq!(displayed_position(41., 4, Some(&failed), now), 41.);
    }

    #[test]
    fn a_seek_the_engine_never_answers_does_not_freeze_the_display() {
        let start = std::time::Instant::now();
        let stuck = hold(70., 9, start);
        let soon = start + std::time::Duration::from_millis(500);
        assert_eq!(displayed_position(12., 8, Some(&stuck), soon), 70.);
        let later = start + std::time::Duration::from_secs(3);
        assert_eq!(displayed_position(12., 8, Some(&stuck), later), 12.);
    }
}
