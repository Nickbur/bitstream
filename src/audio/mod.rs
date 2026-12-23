//! The playback engine (spec 9, 10): the decoders (FFmpeg, and libopenmpt,
//! Game_Music_Emu, vgmstream and FluidSynth for the formats FFmpeg doesn't
//! play) run on a thread of their own, the sound is laid out on the output
//! device's channels at its rate and handed to the audio callback through a
//! ring buffer. The window controls it with commands and reads its state
//! from atomics, so neither side waits for the other.
//!
//! Tracks follow each other without a gap: the window says which track
//! comes next, the decoder runs on into it, and the window hears of the
//! hand-over when the new track reaches the speakers.
//!
//! The output device can change while a track plays (spec 9): chosen in
//! Settings, or the system default moving to headphones that were just
//! plugged in. The decoder then opens the new device and goes on from the
//! position the old one reached.

mod chain;
mod chip;
mod convert;
mod decoder;
pub mod devices;
mod equalizer;
#[cfg(windows)]
mod exclusive;
mod ffi;
pub mod ffmpeg;
#[cfg(test)]
pub(crate) mod fixtures;
mod game;
mod icy;
mod layout;
mod limiter;
mod live_bitrate;
mod midi;
mod mix;
mod output;
mod render;
mod replaygain;
mod smf;
mod source;
#[cfg(any(test, debug_assertions))]
pub mod station;
mod tap;
mod tracker;
#[cfg(test)]
pub(crate) mod tunes;

pub use chain::Track;
pub(crate) use decoder::Decoder;
pub use decoder::{Kind, SongTags, describe, describe_by_contents, extensions};
#[cfg(windows)]
pub use exclusive::Refusal;
pub use replaygain::ReplayGain;
pub use source::{Input, LoadError, Probe, StreamInfo, probe};

use chain::{Chain, Decoded, News};
use rtrb::{Producer, RingBuffer};
// The tests of other modules decode their files with it, and check its
// format names.
#[cfg(test)]
pub(crate) use decoder::format_names;
#[cfg(test)]
pub(crate) use source::{Source, codec_names};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tap::Tap;

/// The ring buffer between the decoder and the callback holds this much.
const BUFFERED: f32 = 0.25;
/// Samples the tap keeps: enough for one FFT, at any device rate.
const TAP_SIZE: usize = 8192;
/// How long the decoder waits for the callback to drop old samples.
const FLUSH_WAIT: Duration = Duration::from_millis(200);
/// How long the decoder idles between looks when it has nothing to do.
const IDLE: Duration = Duration::from_millis(10);
/// How long the last frames take to leave the device once the ring buffer
/// is empty: the limiter's look-ahead and the device's own buffer.
const PLAY_OUT: Duration = Duration::from_millis(40);
/// The system mixer's stream is let go once nothing has played for this
/// long. An open output stream counts as audio in use, which keeps macOS
/// and Windows from sleeping while the player only waits in the tray. The
/// tests wait for it, so for them it is shorter.
const RELEASE_AFTER: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// How often an output that couldn't be opened is tried again while a
/// track plays; with no output the decoder has nothing to look at sooner.
const RETRY_OUTPUT: Duration = Duration::from_secs(1);
/// The longest the decoder fills the buffer before it looks at the commands
/// again: a station read as fast as it arrives would otherwise keep Pause
/// and a change of device waiting.
const FILL_SLICE: Duration = Duration::from_millis(20);

/// The ring buffer's size for a device at `rate` with `channels`.
fn ring_capacity(rate: u32, channels: usize) -> usize {
    ((rate as f32 * BUFFERED) as usize * channels).max(4096)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Stopped,
    Playing,
    Paused,
}

impl Status {
    fn from_u8(value: u8) -> Status {
        match value {
            1 => Status::Playing,
            2 => Status::Paused,
            _ => Status::Stopped,
        }
    }

    fn as_u8(self) -> u8 {
        match self {
            Status::Stopped => 0,
            Status::Playing => 1,
            Status::Paused => 2,
        }
    }
}

/// What the engine tells the window.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// The track opened, and plays if asked to; or a dropped station is
    /// back. What the decoder sees in it.
    Loaded(StreamInfo),
    /// The track the window named next took over without a gap and is
    /// heard now: its token and what the decoder sees in it.
    Advanced(u64, StreamInfo),
    /// The input can't be played.
    Failed(Input, LoadError),
    /// Exclusive mode was refused; the system mixer plays (spec 9).
    #[cfg(windows)]
    ExclusiveRefused(Refusal),
    /// The track played to its end and nothing followed.
    Finished,
    /// The station named what it plays now (its ICY `StreamTitle`).
    StreamTitle(String),
    /// The station's connection dropped; the engine is getting it back.
    Reconnecting,
    /// A track should play, but no output device opens. The engine tries
    /// again every second and plays as soon as one does.
    NoOutput,
}

/// The part of a file to play: from `start` seconds to `end`, or to the end
/// of the file. A track of a CUE sheet is a part of its album file (spec 6).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Range {
    pub start: f64,
    pub end: Option<f64>,
}

enum Command {
    Load(Track, bool),
    /// Open a track paused at a position: resume after a restart (spec 9).
    Cue(Track, f64),
    /// The track that plays after the current one; none when nothing does.
    SetNext(Option<Track>),
    /// Play on another device; none is the system default.
    SetDevice(Option<String>),
    SetReplayGain(ReplayGain),
    #[cfg(windows)]
    SetExclusive(bool),
    Play,
    Pause,
    Stop,
    /// Let go of the file of a stopped track, which is kept open to play
    /// again from its start (spec 6.1: its tags can then be written).
    Release,
    /// Seek to a place; the number says which request it answers.
    Seek(f64, u64),
}

/// A hand-over decoded but maybe not heard yet: the speakers reach it at
/// `at` frames.
struct Mark {
    at: u64,
    track: Track,
    info: StreamInfo,
}

/// Where in its file the sound being heard is: `base` seconds at `origin`
/// frames played, and the hand-overs still ahead.
struct Timeline {
    base: f64,
    origin: u64,
    marks: VecDeque<Mark>,
}

/// The equalizer as the window last set it (spec 5), for the audio callback
/// to read without a lock: the values, and a count that moves on every
/// change so the callback reads them only then.
pub(crate) struct EqualizerSetting {
    on: AtomicBool,
    /// The preamp, then the bands, in dB as `f32` bits.
    values: [AtomicU32; equalizer::VALUES],
    version: AtomicU64,
}

impl EqualizerSetting {
    fn new() -> EqualizerSetting {
        EqualizerSetting {
            on: AtomicBool::new(true),
            values: std::array::from_fn(|_| AtomicU32::new(0)),
            version: AtomicU64::new(0),
        }
    }

    fn set(&self, on: bool, preamp: f32, bands: &[f32; 10]) {
        self.on.store(on, Ordering::Relaxed);
        self.values[0].store(preamp.to_bits(), Ordering::Relaxed);
        for (value, band) in self.values[1..].iter().zip(bands) {
            value.store(band.to_bits(), Ordering::Relaxed);
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// The values the sound follows: flat when the equalizer is off.
    fn values(&self) -> [f64; equalizer::VALUES] {
        let preamp = f32::from_bits(self.values[0].load(Ordering::Relaxed));
        let bands =
            std::array::from_fn(|i| f32::from_bits(self.values[1 + i].load(Ordering::Relaxed)));
        equalizer::values(self.on.load(Ordering::Relaxed), preamp, &bands)
    }
}

/// State shared by the window, the decoder thread and the audio callback.
pub(crate) struct Shared {
    status: AtomicU8,
    volume: AtomicU32,
    balance: AtomicU32,
    equalizer: EqualizerSetting,
    /// Frames the callback has played since the position was set.
    played: AtomicU64,
    timeline: Mutex<Timeline>,
    /// The decoder asks the callback to drop everything buffered.
    flush: AtomicBool,
    /// The decoder asks the callback to fade out before a flush, so sound
    /// cut off mid-wave doesn't click.
    ducking: AtomicBool,
    /// The callback's last frame was not silent.
    audible: AtomicBool,
    /// The device's sample rate, once the output is open.
    output_rate: AtomicU32,
    /// An output stream is open now: the tests watch it come and go.
    #[cfg(test)]
    holding: AtomicBool,
    /// The stream reported that its device went away, or that the system
    /// default it follows changed: the decoder opens the output again.
    device_lost: AtomicBool,
    /// Set by the window with a command that replaces what plays: a station
    /// the decoder waits on lets go.
    cancel: Arc<AtomicBool>,
    /// Commands that replace what plays, sent and not yet begun: while one
    /// waits, what the decoder opens for an earlier one stays cancellable.
    replacing: AtomicUsize,
    tap: Tap,
    /// Something reads the tap: the window's visualization or the tray
    /// icon. With nobody reading, the callback leaves it alone (BS47).
    tap_wanted: AtomicBool,
    /// Seeks asked for, and the last one the decoder has carried out: the
    /// window shows a seek's target until the position reported comes
    /// from after it (BS51).
    seek_requested: AtomicU64,
    seek_applied: AtomicU64,
    /// What each decoded block cost in bytes, for the live bitrate.
    live: Arc<live_bitrate::LiveBitrate>,
}

impl Shared {
    fn new(volume: f32, balance: f32) -> Shared {
        Shared {
            status: AtomicU8::new(Status::Stopped.as_u8()),
            volume: AtomicU32::new(volume.to_bits()),
            balance: AtomicU32::new(balance.to_bits()),
            equalizer: EqualizerSetting::new(),
            played: AtomicU64::new(0),
            timeline: Mutex::new(Timeline {
                base: 0.,
                origin: 0,
                marks: VecDeque::new(),
            }),
            flush: AtomicBool::new(false),
            ducking: AtomicBool::new(false),
            audible: AtomicBool::new(false),
            output_rate: AtomicU32::new(0),
            #[cfg(test)]
            holding: AtomicBool::new(false),
            device_lost: AtomicBool::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
            replacing: AtomicUsize::new(0),
            tap: Tap::new(TAP_SIZE),
            tap_wanted: AtomicBool::new(true),
            seek_requested: AtomicU64::new(0),
            seek_applied: AtomicU64::new(0),
            live: Arc::default(),
        }
    }

    fn status(&self) -> Status {
        Status::from_u8(self.status.load(Ordering::Acquire))
    }

    fn set_status(&self, status: Status) {
        self.status.store(status.as_u8(), Ordering::Release);
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    fn balance(&self) -> f32 {
        f32::from_bits(self.balance.load(Ordering::Relaxed))
    }

    /// A replacing command begins: what it opens can be cut short only by a
    /// newer one. The window counts a command up before it raises the flag,
    /// so a newer one that comes while the flag is lowered raises it again.
    fn begin_replacing(&self) {
        let _ = self
            .replacing
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
        self.cancel.store(false, Ordering::Release);
        if self.replacing.load(Ordering::Acquire) > 0 {
            self.cancel.store(true, Ordering::Release);
        }
    }

    fn timeline(&self) -> std::sync::MutexGuard<'_, Timeline> {
        self.timeline.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is heard now is `secs` into its file; hand-overs not heard yet
    /// are forgotten.
    fn set_position(&self, secs: f64) {
        let mut timeline = self.timeline();
        timeline.base = secs;
        timeline.origin = 0;
        timeline.marks.clear();
        self.played.store(0, Ordering::Release);
    }

    /// Seconds into the file of what is heard now.
    fn position(&self) -> f64 {
        let timeline = self.timeline();
        let rate = self.output_rate.load(Ordering::Relaxed);
        if rate == 0 {
            return timeline.base;
        }
        let played = self.played.load(Ordering::Acquire);
        let (base, origin) = timeline
            .marks
            .iter()
            .rev()
            .find(|mark| mark.at <= played)
            .map_or((timeline.base, timeline.origin), |mark| {
                (mark.track.range.start, mark.at)
            });
        base + played.saturating_sub(origin) as f64 / f64::from(rate)
    }
}

/// The window's handle on the engine.
pub struct Engine {
    commands: Sender<Command>,
    events: Receiver<Event>,
    shared: Arc<Shared>,
}

impl Engine {
    /// Start the decoder thread, which opens `device` (cpal's id), or the
    /// system default for none.
    pub fn start(volume: f32, balance: f32, device: Option<String>) -> Engine {
        let shared = Arc::new(Shared::new(volume, balance));
        let (commands, command_rx) = channel();
        let (event_tx, events) = channel();
        let thread_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("bitstream-audio".into())
            .spawn(move || DecoderThread::run(thread_shared, command_rx, event_tx, device));
        if let Err(e) = spawned {
            log::error!("cannot start the audio thread: {e}");
        }
        Engine {
            commands,
            events,
            shared,
        }
    }

    fn send(&self, command: Command) {
        // The thread only ends with the engine, so a closed channel means it
        // crashed; the log already has why.
        let _ = self.commands.send(command);
    }

    /// A command that replaces what plays: a station the decoder is waiting
    /// on stops waiting, so the command doesn't sit behind it.
    fn replace(&self, command: Command) {
        self.shared.replacing.fetch_add(1, Ordering::AcqRel);
        self.shared.cancel.store(true, Ordering::Release);
        self.send(command);
    }

    /// Open a track at the start of its range; it starts playing when
    /// `play` and ends at the end of its range. Positions stay the file's
    /// own.
    pub fn load(&self, track: Track, play: bool) {
        self.replace(Command::Load(track, play));
    }

    /// Open a track paused at `at` seconds of its file: the track the player
    /// was on when it quit (spec 9).
    pub fn cue(&self, track: Track, at: f64) {
        self.replace(Command::Cue(track, at));
    }

    /// The track that plays after the current one without a gap (spec 9);
    /// none when nothing does.
    pub fn set_next(&self, track: Option<Track>) {
        self.send(Command::SetNext(track));
    }

    /// Move playback to another device without stopping it; none follows the
    /// system default (spec 9).
    pub fn set_device(&self, device: Option<String>) {
        self.send(Command::SetDevice(device));
    }

    /// Which ReplayGain tag evens out the volume (spec 9).
    pub fn set_replay_gain(&self, mode: ReplayGain) {
        self.send(Command::SetReplayGain(mode));
    }

    /// WASAPI exclusive mode (spec 9): the device without the system mixer
    /// while a track plays.
    #[cfg(windows)]
    pub fn set_exclusive(&self, on: bool) {
        self.send(Command::SetExclusive(on));
    }

    pub fn play(&self) {
        self.send(Command::Play);
    }

    pub fn pause(&self) {
        self.send(Command::Pause);
    }

    pub fn stop(&self) {
        self.replace(Command::Stop);
    }

    /// Close the file of a stopped track; Play opens it again.
    pub fn release(&self) {
        self.send(Command::Release);
    }

    /// Jump to `secs` of the file; the number of this seek, which
    /// [`Engine::position_report`] gives back once the decoder has done it.
    pub fn seek(&self, secs: f64) -> u64 {
        let generation = self.shared.seek_requested.fetch_add(1, Ordering::AcqRel) + 1;
        self.send(Command::Seek(secs, generation));
        generation
    }

    /// The position heard now, with the last seek the decoder has carried
    /// out: a position reported with a lower number than a seek asked for
    /// is from before it.
    pub fn position_report(&self) -> (f64, u64) {
        let applied = self.shared.seek_applied.load(Ordering::Acquire);
        (self.shared.position(), applied)
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared
            .volume
            .store(volume.clamp(0., 1.).to_bits(), Ordering::Relaxed);
    }

    pub fn set_balance(&self, balance: f32) {
        self.shared
            .balance
            .store(balance.clamp(-1., 1.).to_bits(), Ordering::Relaxed);
    }

    /// The equalizer's switch and curve (spec 5); the sound moves to them
    /// smoothly.
    pub fn set_equalizer(&self, on: bool, curve: &crate::eq::Curve) {
        self.shared.equalizer.set(on, curve.preamp, &curve.bands);
    }

    pub fn status(&self) -> Status {
        self.shared.status()
    }

    /// Seconds from the start of the file to what is heard now; the window
    /// reads [`Engine::position_report`] instead.
    #[cfg(test)]
    pub fn position(&self) -> f64 {
        self.shared.position()
    }

    /// The bitrate of the second of a compressed file that is heard now, in
    /// kbps; none for a station, uncompressed PCM, a tracker, chip or MIDI
    /// file, or before the first block is decoded (spec 3).
    pub fn live_kbps(&self) -> Option<u32> {
        self.shared.live.kbps_at(self.shared.position())
    }

    /// The device's sample rate; 0 until an output has been open. It stays
    /// when the output is let go while nothing plays.
    pub fn output_rate(&self) -> u32 {
        self.shared.output_rate.load(Ordering::Relaxed)
    }

    /// Whether an output stream is open now.
    #[cfg(test)]
    pub(crate) fn holds_output(&self) -> bool {
        self.shared.holding.load(Ordering::Acquire)
    }

    /// Say whether anything reads [`Engine::latest_samples`]: with nothing
    /// showing the spectrum the audio callback skips filling the tap.
    pub fn set_tap_wanted(&self, wanted: bool) {
        self.shared.tap_wanted.store(wanted, Ordering::Relaxed);
    }

    /// The latest samples played, mono, oldest first.
    pub fn latest_samples(&self, out: &mut [f32]) {
        self.shared.tap.latest(out);
    }

    /// Fill the tap with `sample`, as sound that was heard last leaves it.
    #[cfg(test)]
    pub fn fill_tap(&self, sample: f32) {
        for _ in 0..TAP_SIZE {
            self.shared.tap.push(sample);
        }
    }

    /// Everything that happened since the last look.
    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

/// The open stream.
enum Output {
    /// Through the system mixer; dropping it stops the sound.
    Mixer { _stream: output::Output },
    /// The device in exclusive mode (spec 9).
    #[cfg(windows)]
    Exclusive(exclusive::Stream),
}

/// The decoder thread's state.
struct DecoderThread {
    shared: Arc<Shared>,
    events: Sender<Event>,
    /// The device chosen in Settings; none follows the system default. A
    /// chosen device that went away is forgotten until Settings names it
    /// again: it isn't taken back when it returns (spec 9).
    device: Option<String>,
    /// The open stream; none while nothing plays, and while no device could
    /// be opened.
    output: Option<Output>,
    /// Since when nothing has played through the open stream.
    quiet_since: Option<Instant>,
    /// When opening the output last failed while a track should play.
    output_failed: Option<Instant>,
    /// Settings, Playback: WASAPI exclusive mode.
    #[cfg(windows)]
    exclusive: bool,
    /// The last refusal of exclusive mode, so the window hears each kind
    /// once rather than at every track.
    #[cfg(windows)]
    refused: Option<Refusal>,
    /// Something happened after which exclusive mode is worth trying again:
    /// a track loaded, Play, the setting or the device changed.
    #[cfg(windows)]
    reconsider: bool,
    /// The track handed over to has a format the exclusive stream can't
    /// carry: the stream plays out what it has, then reopens for it.
    #[cfg(windows)]
    reformat: bool,
    /// When the ring buffer was found empty with nothing left to decode.
    drained: Option<Instant>,
    producer: Producer<f32>,
    /// The ring buffer's size in samples.
    capacity: usize,
    chain: Chain,
    /// Decoded samples waiting for room in the ring buffer.
    staged: Vec<f32>,
    /// Samples pushed into the ring buffer since the last flush.
    pushed: u64,
    /// The decoder reached the end of what plays.
    at_end: bool,
    /// A station is between tries to reconnect: nothing to decode for now.
    waiting: bool,
    /// The track the speakers play: the one loaded, or the last hand-over
    /// heard.
    heard: Option<Track>,
}

impl DecoderThread {
    fn run(
        shared: Arc<Shared>,
        commands: Receiver<Command>,
        events: Sender<Event>,
        device: Option<String>,
    ) {
        // A ring buffer of the real size comes with the output, whose rate
        // and channels set it; this one only stands in until then.
        let (producer, _) = RingBuffer::new(1);
        let cancel = shared.cancel.clone();
        let live = shared.live.clone();
        let mut decoder = DecoderThread {
            shared,
            events,
            device,
            output: None,
            quiet_since: None,
            output_failed: None,
            #[cfg(windows)]
            exclusive: false,
            #[cfg(windows)]
            refused: None,
            #[cfg(windows)]
            reconsider: false,
            #[cfg(windows)]
            reformat: false,
            drained: None,
            producer,
            capacity: 1,
            chain: Chain::new(48_000, layout::device_speakers(2), cancel).with_live(live),
            staged: Vec::new(),
            pushed: 0,
            at_end: false,
            waiting: false,
            heard: None,
        };
        // The output opens when something plays (`keep_output`).
        loop {
            let busy = decoder.wants_to_decode() && !decoder.waiting;
            let wait = match (busy, decoder.output.is_some()) {
                (true, _) => Duration::ZERO,
                (false, true) => IDLE,
                (false, false) => RETRY_OUTPUT,
            };
            match commands.recv_timeout(wait) {
                Ok(command) => decoder.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            while let Ok(command) = commands.try_recv() {
                decoder.handle(command);
            }
            if decoder.shared.device_lost.swap(false, Ordering::AcqRel) {
                log::info!("the output device went away or the system default changed");
                #[cfg(windows)]
                decoder.note_stall();
                decoder.switch_output();
            }
            #[cfg(windows)]
            decoder.keep_exclusive();
            decoder.keep_output();
            #[cfg(test)]
            decoder
                .shared
                .holding
                .store(decoder.output.is_some(), Ordering::Release);
            decoder.reach_marks();
            decoder.fill();
            #[cfg(windows)]
            decoder.finish_reformat();
            decoder.check_finished();
        }
    }

    /// Open the chosen device, or the default, with a ring buffer sized for
    /// its rate and channels: in exclusive mode while a track plays, through
    /// the system mixer otherwise. The old stream closes first, so the
    /// device is free.
    fn open_output(&mut self) {
        self.output = None;
        #[cfg(windows)]
        if self.open_exclusive() {
            return;
        }
        let Some((device, follows_default)) = devices::open(self.device.as_deref()) else {
            log::error!("cannot open the audio output: no output device");
            return;
        };
        if follows_default {
            self.device = None;
        }
        let (rate, channels) = output::format(&device).unwrap_or((48_000, 2));
        let capacity = ring_capacity(rate, channels);
        let (producer, consumer) = RingBuffer::new(capacity);
        match output::open(&device, self.shared.clone(), consumer) {
            Ok(output) => {
                log::info!(
                    "audio output open at {} Hz, {} channels{}",
                    output.sample_rate,
                    output.channels,
                    if follows_default {
                        ", following the system default"
                    } else {
                        ""
                    }
                );
                self.shared
                    .output_rate
                    .store(output.sample_rate, Ordering::Relaxed);
                self.chain
                    .set_device(output.sample_rate, layout::device_speakers(output.channels));
                self.producer = producer;
                self.capacity = capacity;
                self.output = Some(Output::Mixer { _stream: output });
            }
            Err(e) => log::error!("cannot open the audio output: {e}"),
        }
    }

    /// Exclusive mode, when it is on and a track plays (spec 9): the device
    /// at the track's own rate and depth when it takes them. False when the
    /// system mixer has to play instead; a refusal of a new kind goes to the
    /// window.
    #[cfg(windows)]
    fn open_exclusive(&mut self) -> bool {
        if !self.exclusive || self.shared.status() != Status::Playing || self.device_cannot() {
            return false;
        }
        let Some((rate, bits)) = self.chain.format() else {
            return false;
        };
        let opened = exclusive::open(
            self.device.as_deref(),
            rate,
            bits,
            self.shared.clone(),
            ring_capacity,
        );
        match opened {
            Ok((stream, producer, capacity)) => {
                let format = stream.format;
                log::info!(
                    "audio output open in exclusive mode at {} Hz, {} bits in {}{}, {} channels",
                    format.rate,
                    format.valid,
                    format.container,
                    if format.float { " (float)" } else { "" },
                    stream.channels
                );
                self.shared
                    .output_rate
                    .store(format.rate, Ordering::Relaxed);
                self.chain
                    .set_device(format.rate, layout::device_speakers(stream.channels));
                self.producer = producer;
                self.capacity = capacity;
                self.output = Some(Output::Exclusive(stream));
                self.refused = None;
                true
            }
            Err(refusal) => {
                log::warn!("exclusive mode refused ({refusal:?}); playing through the mixer");
                self.refuse(refusal);
                false
            }
        }
    }

    /// Remember a refusal; the window hears of a new kind.
    #[cfg(windows)]
    fn refuse(&mut self, refusal: Refusal) {
        if self.refused.as_ref() != Some(&refusal) {
            self.send(Event::ExclusiveRefused(refusal.clone()));
        }
        self.refused = Some(refusal);
    }

    /// The device itself can't do exclusive mode: no use trying again until
    /// the setting or the device changes.
    #[cfg(windows)]
    fn device_cannot(&self) -> bool {
        self.refused.as_ref().is_some_and(Refusal::lasts)
    }

    /// The stream reported its device lost. An exclusive stream whose device
    /// stopped asking for sound makes the mixer play from here on (spec 9);
    /// a mixer stream's device changed, so the device that refused may be
    /// gone and exclusive mode is worth another try.
    #[cfg(windows)]
    fn note_stall(&mut self) {
        match &self.output {
            Some(Output::Exclusive(stream)) if stream.stalled() => {
                log::warn!("the device couldn't keep exclusive mode up; playing through the mixer");
                self.refuse(Refusal::Stalled);
            }
            Some(Output::Mixer { .. }) => self.refused = None,
            _ => {}
        }
    }

    /// The format of the exclusive stream, while one is open.
    #[cfg(windows)]
    fn exclusive_format(&self) -> Option<exclusive::Format> {
        match &self.output {
            Some(Output::Exclusive(stream)) => Some(stream.format),
            _ => None,
        }
    }

    /// Exclusive mode holds the device only while a track plays or is
    /// paused (spec 9): taken when playback starts, opened again for a track
    /// the stream can't carry, let go when playback stops or the setting is
    /// turned off.
    #[cfg(windows)]
    fn keep_exclusive(&mut self) {
        let status = self.shared.status();
        let holding = self.exclusive_format();
        if holding.is_some() && (!self.exclusive || status == Status::Stopped) {
            self.switch_output();
            return;
        }
        if self.reconsider && self.exclusive && status == Status::Playing && !self.device_cannot() {
            self.reconsider = false;
            let carried = holding
                .zip(self.chain.format())
                .is_some_and(|(format, (rate, bits))| format.carries(rate, bits));
            if !carried {
                self.switch_output();
            }
        }
    }

    /// The exclusive stream has played out the track before a change of
    /// format: open it again at the new track's.
    #[cfg(windows)]
    fn finish_reformat(&mut self) {
        if self.reformat && self.played_out() {
            self.reformat = false;
            self.drained = None;
            self.open_output();
        }
    }

    /// The ring buffer has been empty, while playing, long enough for its
    /// last frames to leave the device.
    fn played_out(&mut self) -> bool {
        let empty = self.staged.is_empty() && self.producer.slots() == self.capacity;
        if !empty || self.shared.status() != Status::Playing {
            self.drained = None;
            return false;
        }
        self.drained.get_or_insert_with(Instant::now).elapsed() >= PLAY_OUT
    }

    /// Move to the device the settings name, or to the new default, and go
    /// on from where the old one was: what it had buffered is decoded again,
    /// a track the decoder had already finished included (`restart_at`).
    fn switch_output(&mut self) {
        let position = self.shared.position();
        self.open_output();
        if self.output.is_some() && (self.chain.current().is_some() || self.ended()) {
            self.restart_at(position);
        }
    }

    /// The decoder reached the end and let its track go while the speakers
    /// still have it to play.
    fn ended(&self) -> bool {
        self.at_end && self.chain.current().is_none() && self.heard.is_some()
    }

    /// Hold the output only while it is wanted: opened when a track plays,
    /// tried again every second while it can't be, let go a while after the
    /// sound stopped. Exclusive mode keeps the device while paused (spec 9);
    /// at Stop it hands over to the mixer (`keep_exclusive`).
    fn keep_output(&mut self) {
        if self.shared.status() == Status::Playing {
            self.quiet_since = None;
            if self.output.is_none()
                && self
                    .output_failed
                    .is_none_or(|failed| failed.elapsed() >= RETRY_OUTPUT)
            {
                self.wake_output();
            }
            return;
        }
        // The next Play tries at once, and says so again if it fails.
        self.output_failed = None;
        #[cfg(windows)]
        if self.exclusive_format().is_some() {
            return;
        }
        if self.output.is_none() {
            self.quiet_since = None;
            return;
        }
        let quiet = *self.quiet_since.get_or_insert_with(Instant::now);
        if quiet.elapsed() >= RELEASE_AFTER {
            self.quiet_since = None;
            self.output = None;
            log::info!("nothing plays: the audio output is let go");
        }
    }

    /// Open the output for a track that plays, from where the track stands.
    /// With no device the window hears of it once, and the next try comes
    /// a second later.
    fn wake_output(&mut self) {
        if self.output.is_some() {
            return;
        }
        let first_failure = self.output_failed.is_none();
        self.switch_output();
        if self.output.is_some() {
            self.output_failed = None;
        } else {
            self.output_failed = Some(Instant::now());
            if first_failure {
                self.send(Event::NoOutput);
            }
        }
    }

    /// Whether there is sound to hand to the callback: decoded samples
    /// waiting, or more to decode.
    fn wants_to_decode(&self) -> bool {
        self.output.is_some()
            && self.shared.status() != Status::Stopped
            && self.producer.slots() > 0
            && (!self.staged.is_empty() || (!self.at_end && self.chain.current().is_some()))
    }

    fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn handle(&mut self, command: Command) {
        let releases = matches!(
            command,
            Command::Load(..) | Command::Cue(..) | Command::Stop
        );
        match command {
            Command::Load(track, play) => {
                if let Some(info) = self.load(track) {
                    if play {
                        self.shared.set_status(Status::Playing);
                        self.wake_output();
                    }
                    #[cfg(windows)]
                    {
                        self.reconsider = true;
                    }
                    self.send(Event::Loaded(info));
                }
            }
            Command::Cue(track, at) => {
                let start = track.range.start;
                if let Some(info) = self.load(track) {
                    if at > start {
                        self.restart_at(at);
                    }
                    self.shared.set_status(Status::Paused);
                    self.send(Event::Loaded(info));
                }
            }
            Command::SetNext(track) => self.chain.set_upcoming(track),
            Command::SetDevice(device) => {
                self.device = device;
                #[cfg(windows)]
                {
                    self.refused = None;
                }
                self.switch_output();
            }
            Command::SetReplayGain(mode) => self.chain.set_replay_gain(mode),
            #[cfg(windows)]
            Command::SetExclusive(on) => {
                self.exclusive = on;
                self.refused = None;
                self.reconsider = true;
            }
            // A track the decoder has finished may still have its last
            // moments to play.
            Command::Play if self.chain.current().is_some() || self.ended() => {
                self.shared.set_status(Status::Playing);
                self.wake_output();
                #[cfg(windows)]
                {
                    self.reconsider = true;
                }
            }
            Command::Play => {}
            Command::Pause => {
                if self.shared.status() == Status::Playing {
                    self.shared.set_status(Status::Paused);
                }
            }
            Command::Release => {
                if self.shared.status() == Status::Stopped {
                    self.reset();
                    self.chain.clear();
                    self.heard = None;
                }
            }
            Command::Stop => {
                self.shared.begin_replacing();
                self.shared.set_status(Status::Stopped);
                // Let the fade finish before the buffered sound is dropped.
                std::thread::sleep(Duration::from_secs_f32(mix::FADE_SECONDS * 2.));
                match self.heard.clone() {
                    // A station has nowhere to go back to: Play connects
                    // again.
                    Some(track) if matches!(track.input, Input::Stream(_)) => {
                        self.reset();
                        self.chain.clear();
                    }
                    Some(track) => self.restart_at(track.range.start),
                    None => {}
                }
            }
            Command::Seek(secs, generation) => {
                self.restart_at(secs);
                // After the position is set: whoever sees this number sees
                // the new position too.
                self.shared
                    .seek_applied
                    .store(generation, Ordering::Release);
            }
        }
        if releases {
            // Seeks asked for before a new track, a stop or a cue are moot.
            let asked = self.shared.seek_requested.load(Ordering::Acquire);
            self.shared.seek_applied.store(asked, Ordering::Release);
        }
    }

    /// Forget what is buffered and decoded ahead.
    fn reset(&mut self) {
        self.flush();
        self.staged.clear();
        self.pushed = 0;
        self.at_end = false;
        self.waiting = false;
        self.drained = None;
        #[cfg(windows)]
        {
            self.reformat = false;
        }
    }

    /// Open a track, stopped at its start; what the decoder sees in it. A
    /// failure is reported here; the caller reports the success once the
    /// track stands where it should.
    fn load(&mut self, track: Track) -> Option<StreamInfo> {
        self.shared.begin_replacing();
        self.shared.set_status(Status::Stopped);
        self.reset();
        self.shared.tap.clear();
        self.heard = None;
        match self.chain.load(track.clone()) {
            Ok(info) => {
                self.shared.set_position(track.range.start);
                self.heard = Some(track);
                Some(info)
            }
            // Another command took over while a station was connecting.
            Err(LoadError::Cancelled) => {
                self.shared.set_position(0.);
                None
            }
            Err(error) => {
                log::warn!("cannot play {}: {error:?}", track.input);
                self.shared.set_position(0.);
                self.send(Event::Failed(track.input, error));
                None
            }
        }
    }

    /// Drop what is buffered and go on from `secs` of the track heard. A
    /// hand-over decoded but not heard yet is undone first: the speakers
    /// still play the track before it. So is the end of the last track: the
    /// decoder lets a track go up to a buffer's length before it is heard
    /// out, and a seek in those last moments needs it back. A track that
    /// can't be opened again (its file went away) fails and stops.
    fn restart_at(&mut self, secs: f64) {
        let position = self.shared.position();
        let ended = self.ended();
        self.reset();
        let pending = self
            .shared
            .timeline()
            .marks
            .front()
            .map(|mark| mark.track.clone());
        if (pending.is_some() || ended)
            && let Some(heard) = self.heard.clone()
        {
            match self.chain.load(heard.clone()) {
                Ok(_) => self.chain.set_upcoming(pending),
                Err(error) => {
                    log::warn!("cannot go back to the track heard: {error:?}");
                    self.heard = None;
                    self.shared.set_status(Status::Stopped);
                    self.send(Event::Failed(heard.input, error));
                    return;
                }
            }
        }
        // A station can't seek: it goes on from where it is.
        let reached = self.chain.seek(secs).unwrap_or(position);
        self.shared.set_position(reached);
    }

    /// Ask the callback to drop everything in the ring buffer, and wait until
    /// it has, so no old sound plays after a seek.
    fn flush(&mut self) {
        // Without an output nothing plays, and the next one comes with a
        // ring buffer of its own.
        if self.output.is_none() {
            return;
        }
        // What still sounds fades out first: a seek or another track chosen
        // while playing would otherwise cut the wave and click (spec 9).
        self.shared.ducking.store(true, Ordering::Release);
        let deadline = Instant::now() + FLUSH_WAIT;
        while self.shared.audible.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.shared.flush.store(true, Ordering::Release);
        while self.shared.flush.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.shared.flush.store(false, Ordering::Release);
        self.shared.ducking.store(false, Ordering::Release);
    }

    /// Hand-overs the speakers have reached: the window hears of each.
    fn reach_marks(&mut self) {
        let played = self.shared.played.load(Ordering::Acquire);
        let mut reached = Vec::new();
        {
            let mut timeline = self.shared.timeline();
            while timeline.marks.front().is_some_and(|mark| mark.at <= played) {
                let mark = timeline.marks.pop_front().expect("checked");
                timeline.base = mark.track.range.start;
                timeline.origin = mark.at;
                reached.push(mark);
            }
        }
        for mark in reached {
            self.send(Event::Advanced(mark.track.token, mark.info));
            self.heard = Some(mark.track);
        }
    }

    /// Decode until the ring buffer is full, the sound ends or the slice of
    /// time for one pass is used up.
    fn fill(&mut self) {
        self.waiting = false;
        let channels = self.chain.channels().max(1) as u64;
        let until = Instant::now() + FILL_SLICE;
        while self.wants_to_decode() && Instant::now() < until {
            if !self.staged.is_empty() {
                let room = self.producer.slots().min(self.staged.len());
                for sample in self.staged.drain(..room) {
                    let _ = self.producer.push(sample);
                }
                self.pushed += room as u64;
                if !self.staged.is_empty() {
                    return;
                }
                continue;
            }
            // Nothing of the next track until the stream reopens for it.
            #[cfg(windows)]
            if self.reformat {
                return;
            }
            let decoded = self.chain.decode(&mut self.staged);
            self.take_news();
            match decoded {
                Decoded::Sound => {}
                Decoded::Crossed { track, info, at } => {
                    let at = self.pushed / channels + at as u64 + self.chain.delay() as u64;
                    self.shared
                        .timeline()
                        .marks
                        .push_back(Mark { at, track, info });
                    // Exclusive mode: a track the stream can't carry waits
                    // for the one before to play out (spec 9).
                    #[cfg(windows)]
                    if let Some(format) = self.exclusive_format()
                        && !self
                            .chain
                            .format()
                            .is_some_and(|(rate, bits)| format.carries(rate, bits))
                    {
                        self.chain.drain(&mut self.staged);
                        self.reformat = true;
                    }
                }
                Decoded::Ended => self.at_end = true,
                Decoded::Waiting => {
                    self.waiting = true;
                    return;
                }
            }
        }
    }

    /// What the chain heard besides the sound, for the window.
    fn take_news(&mut self) {
        for news in self.chain.take_news() {
            match news {
                News::Title(title) => self.send(Event::StreamTitle(title)),
                News::Reconnecting => self.send(Event::Reconnecting),
                News::Reconnected(info) => self.send(Event::Loaded(info)),
                News::Lost(error) => {
                    if let Some(track) = &self.heard {
                        self.send(Event::Failed(track.input.clone(), error));
                    }
                    self.shared.set_status(Status::Stopped);
                }
            }
        }
    }

    /// The sound ended and the device has played the last of it.
    fn check_finished(&mut self) {
        if self.at_end && self.played_out() {
            self.at_end = false;
            self.chain.clear();
            self.heard = None;
            self.shared.set_status(Status::Stopped);
            self.send(Event::Finished);
        }
    }
}

/// A short 16-bit PCM WAV file with a 440 Hz tone, written to the temp
/// folder for tests.
#[cfg(test)]
pub(crate) fn test_wav(sample_rate: u32, channels: u16, seconds: f32) -> std::path::PathBuf {
    use std::sync::atomic::AtomicUsize;
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let frames = (sample_rate as f32 * seconds) as u32;
    let data_len = frames * u32::from(channels) * 2;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * u32::from(channels) * 2).to_le_bytes());
    bytes.extend_from_slice(&(channels * 2).to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..frames {
        let s = (2. * std::f32::consts::PI * 440. * i as f32 / sample_rate as f32).sin();
        let value = (s * 0.5 * f32::from(i16::MAX)) as i16;
        for _ in 0..channels {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    let path = std::env::temp_dir().join(format!(
        "bitstream-test-{}-{}.wav",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).unwrap();
    path
}

#[cfg(test)]
mod tests;
