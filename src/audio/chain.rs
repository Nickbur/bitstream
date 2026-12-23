//! The sound the decoder thread plays, as one unbroken run (spec 9,
//! gapless): the current track's part of its file, then the track the window
//! said comes next, shaped for the output device. A CUE track hands over to
//! the next one in the same file without reopening it; another file, or
//! another song of a file that holds several, is opened ahead, on a thread
//! of its own, so the hand-over never waits for the disk. A station that
//! drops is connected again.
//!
//! ReplayGain (spec 9) is applied here, per track: the gain changes exactly
//! where one track hands over to the next, and glides over 10 ms when the
//! setting changes while a track plays.

use super::Range;
use super::convert::RateConverter;
use super::decoder::Decoder;
use super::layout::{Remix, Speaker};
use super::live_bitrate::LiveBitrate;
use super::replaygain::{self, ReplayGain};
use super::source::{Input, LoadError, StreamInfo};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// How long before a track's end the next file is opened.
const OPEN_AHEAD: f64 = 5.;
/// Waits between tries to get a dropped station back; after the last one
/// the player gives up.
const RECONNECT_WAITS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(8),
];
/// How long a changed ReplayGain setting takes to reach a playing track: a
/// gain that jumped would click.
const GAIN_GLIDE: f32 = 0.01;

/// A track to play: its input, the part of it, and the window's name for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub input: Input,
    pub range: Range,
    pub token: u64,
}

/// What a call to [`Chain::decode`] did.
#[derive(Debug, PartialEq)]
pub enum Decoded {
    /// Sound was added.
    Sound,
    /// The next track took over: what is added from here on is its. `at`:
    /// output frames added in this call before the hand-over (the end of
    /// the last track, flushed out of the resampler).
    Crossed {
        track: Track,
        info: StreamInfo,
        at: usize,
    },
    /// The track ended and nothing follows; the last of it was added.
    Ended,
    /// A station is between tries to reconnect: nothing to add now.
    Waiting,
}

/// What happened that the window shows, besides the sound.
#[derive(Debug, PartialEq)]
pub enum News {
    /// A station named what it plays now.
    Title(String),
    /// A station dropped; the player is getting it back.
    Reconnecting,
    /// The station is back.
    Reconnected(StreamInfo),
    /// The station didn't come back.
    Lost(LoadError),
}

struct Part {
    source: Decoder,
    track: Track,
    /// The frame of the file the next decoded frame is, at its own rate.
    at: u64,
    rate: u32,
    ended: bool,
    /// No block has come out since the start or a seek: the first carries the
    /// bytes of the headers and the decoder's priming, so it is left out of
    /// the live bitrate.
    fresh: bool,
    /// What ReplayGain multiplies its samples by; exactly 1 for none.
    gain: f32,
}

impl Part {
    /// The frame the part ends at, when its range ends inside the file.
    fn end(&self) -> Option<u64> {
        self.track
            .range
            .end
            .map(|end| (end * f64::from(self.rate)).round() as u64)
    }

    /// Seconds left to decode, when the part has a known end.
    fn left(&self) -> Option<f64> {
        let end = self.track.range.end.or(self.source.info().duration)?;
        Some(end - self.at as f64 / f64::from(self.rate.max(1)))
    }
}

/// The next track, and its file opened ahead.
struct Upcoming {
    track: Track,
    opening: Option<Receiver<Result<Decoder, LoadError>>>,
    opened: Option<Result<Decoder, LoadError>>,
}

/// A dropped station and when to try it again.
struct Reconnect {
    track: Track,
    tries: usize,
    at: Instant,
}

pub struct Chain {
    rate: u32,
    speakers: Vec<Speaker>,
    cancel: Arc<AtomicBool>,
    current: Option<Part>,
    upcoming: Option<Upcoming>,
    reconnect: Option<Reconnect>,
    remix: Option<(Vec<Speaker>, Remix)>,
    converter: Option<(u32, RateConverter)>,
    /// Decoded frames of the current file past a CUE track's end, in the
    /// file's channels: the start of the next track when it follows on.
    carry: Vec<f32>,
    carry_speakers: Vec<Speaker>,
    block: Vec<f32>,
    block_speakers: Vec<Speaker>,
    mixed: Vec<f32>,
    news: Vec<News>,
    replay_gain: ReplayGain,
    /// The ReplayGain factor the samples get now, on its way to the
    /// current part's.
    level: f32,
    /// Where the bytes behind each decoded block are noted (live bitrate).
    live: Option<Arc<LiveBitrate>>,
}

impl Chain {
    /// A chain for a device running at `rate` with these speakers. `cancel`
    /// stops a station's wait on the network.
    pub fn new(rate: u32, speakers: Vec<Speaker>, cancel: Arc<AtomicBool>) -> Chain {
        Chain {
            replay_gain: ReplayGain::default(),
            level: 1.,
            rate,
            speakers,
            cancel,
            current: None,
            upcoming: None,
            reconnect: None,
            remix: None,
            converter: None,
            carry: Vec::new(),
            carry_speakers: Vec::new(),
            block: Vec::new(),
            block_speakers: Vec::new(),
            mixed: Vec::new(),
            news: Vec::new(),
            live: None,
        }
    }

    /// Note what each block of a compressed file cost in `live`.
    pub fn with_live(mut self, live: Arc<LiveBitrate>) -> Chain {
        self.live = Some(live);
        self
    }

    /// The device changed: frames come out for this rate and these speakers
    /// from now on.
    pub fn set_device(&mut self, rate: u32, speakers: Vec<Speaker>) {
        self.rate = rate;
        self.speakers = speakers;
        self.remix = None;
        self.converter = None;
    }

    pub fn channels(&self) -> usize {
        self.speakers.len()
    }

    /// The current track's rate as decoded and its bits per sample (none
    /// for a lossy format): what exclusive mode opens the device at
    /// (spec 9).
    #[cfg(windows)]
    pub fn format(&self) -> Option<(u32, Option<u8>)> {
        let part = self.current.as_ref()?;
        Some((part.rate, part.source.info().bit_depth))
    }

    /// Let the resampler give up what it holds: the stream is about to
    /// reopen at another rate.
    #[cfg(windows)]
    pub fn drain(&mut self, out: &mut Vec<f32>) {
        if let Some((_, converter)) = &mut self.converter {
            converter.finish(out);
        }
        self.converter = None;
    }

    /// Which ReplayGain tag to follow; a playing track glides to it.
    pub fn set_replay_gain(&mut self, mode: ReplayGain) {
        self.replay_gain = mode;
        if let Some(part) = &mut self.current {
            part.gain = replaygain::factor(&part.source.loudness(), mode);
        }
    }

    /// Output frames the resampler holds back: a hand-over is heard this
    /// much after it is decoded.
    pub fn delay(&self) -> usize {
        self.converter
            .as_ref()
            .map_or(0, |(_, converter)| converter.delay())
    }

    /// The track playing, if any.
    pub fn current(&self) -> Option<&Track> {
        self.current
            .as_ref()
            .map(|part| &part.track)
            .or(self.reconnect.as_ref().map(|r| &r.track))
    }

    /// Let go of everything: nothing plays and nothing follows.
    pub fn clear(&mut self) {
        if let Some(live) = &self.live {
            live.clear();
        }
        self.current = None;
        self.upcoming = None;
        self.reconnect = None;
        self.carry.clear();
        self.converter = None;
    }

    /// Open `track` and start it at its range's start. The track after it
    /// is forgotten: the window says again what follows.
    pub fn load(&mut self, track: Track) -> Result<StreamInfo, LoadError> {
        self.clear();
        let source = Decoder::open(&track.input, Some(self.cancel.clone()), self.rate)?;
        let info = source.info().clone();
        self.start(source, track, false);
        Ok(info)
    }

    /// Make `source` the current part, at its range's start. `rewind`: the
    /// source has played before, so even a start at zero is a seek.
    fn start(&mut self, mut source: Decoder, track: Track, rewind: bool) {
        let rate = self.source_rate(&source);
        let mut at = 0;
        if track.range.start > 0. || rewind {
            let reached = source.seek(track.range.start).unwrap_or(0.);
            at = (reached * f64::from(rate)).round() as u64;
        }
        // A new track takes its own gain from its first sample.
        let gain = replaygain::factor(&source.loudness(), self.replay_gain);
        self.level = gain;
        self.current = Some(Part {
            source,
            track,
            at,
            rate,
            ended: false,
            fresh: true,
            gain,
        });
    }

    /// The PCM rate of a source's frames: its stream's, or for DSD the
    /// eighth of it FFmpeg decodes to.
    fn source_rate(&self, source: &Decoder) -> u32 {
        let info = source.info();
        let rate = info.sample_rate.unwrap_or(self.rate);
        if info.format == Some("DSD") {
            rate / 8
        } else {
            rate
        }
    }

    /// Say what plays after the current track; none when nothing does.
    pub fn set_upcoming(&mut self, track: Option<Track>) {
        if self.upcoming.as_ref().map(|up| &up.track) == track.as_ref() {
            return;
        }
        self.upcoming = track.map(|track| Upcoming {
            track,
            opening: None,
            opened: None,
        });
    }

    /// Jump to `secs` of the current track's file; where it lands.
    pub fn seek(&mut self, secs: f64) -> Option<f64> {
        let part = self.current.as_mut()?;
        let reached = part.source.seek(secs)?;
        part.at = (reached * f64::from(part.rate)).round() as u64;
        part.ended = false;
        part.fresh = true;
        if let Some(live) = &self.live {
            live.clear();
        }
        self.carry.clear();
        if let Some((rate, _)) = self.converter {
            self.converter = Some((rate, RateConverter::new(rate, self.rate, self.channels())));
        }
        Some(reached)
    }

    /// What happened since the last look.
    pub fn take_news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.news)
    }

    /// Decode the next piece of sound into `out`, interleaved in the
    /// device's channels at its rate.
    pub fn decode(&mut self, out: &mut Vec<f32>) -> Decoded {
        let start = out.len();
        if self.reconnect.is_some() {
            return self.try_reconnect();
        }
        let Some(part) = self.current.as_mut() else {
            return Decoded::Ended;
        };
        if part.ended {
            return self.cross(out, start);
        }
        if let Some(title) = part.source.take_title() {
            self.news.push(News::Title(title));
        }
        self.open_ahead();
        let part = self.current.as_mut().expect("checked above");
        let end = part.end();
        if !self.carry.is_empty() {
            let samples = std::mem::take(&mut self.carry);
            let speakers = std::mem::take(&mut self.carry_speakers);
            let rate = part.rate;
            self.take(&samples, &speakers, rate, end, out);
            return Decoded::Sound;
        }
        // The block borrows the source; its frames are copied out so the
        // mix can run on the chain.
        let mut samples = std::mem::take(&mut self.block);
        let mut speakers = std::mem::take(&mut self.block_speakers);
        match part.source.next() {
            Ok(Some(block)) => {
                samples.clear();
                samples.extend_from_slice(block.samples);
                speakers.clear();
                speakers.extend_from_slice(block.speakers);
                let rate = block.rate;
                part.rate = rate;
                let bytes = part.source.take_packet_bytes();
                let primed = std::mem::replace(&mut part.fresh, false);
                if let Some(live) = self.live.as_ref().filter(|_| !primed) {
                    let channels = speakers.len().max(1);
                    let secs = (samples.len() / channels) as f64 / f64::from(rate.max(1));
                    live.push(part.at as f64 / f64::from(rate.max(1)), secs, bytes);
                }
                self.take(&samples, &speakers, rate, end, out);
                self.block = samples;
                self.block_speakers = speakers;
                Decoded::Sound
            }
            Ok(None) => {
                part.ended = true;
                if part.source.is_live() {
                    return self.drop_station(LoadError::Dropped);
                }
                self.cross(out, start)
            }
            Err(LoadError::Cancelled) => {
                self.current = None;
                Decoded::Ended
            }
            Err(error) => {
                if part.source.is_live() {
                    return self.drop_station(error);
                }
                log::warn!("playback stopped: {error:?}");
                part.ended = true;
                self.cross(out, start)
            }
        }
    }

    /// Mix and convert decoded frames into `out`, up to the part's end; the
    /// frames past it wait in `carry` for the track that follows.
    fn take(
        &mut self,
        samples: &[f32],
        speakers: &[Speaker],
        rate: u32,
        end: Option<u64>,
        out: &mut Vec<f32>,
    ) {
        let channels = speakers.len().max(1);
        let frames = samples.len() / channels;
        let part = self.current.as_mut().expect("a part is playing");
        let keep = match end {
            Some(end) if part.at + frames as u64 >= end => {
                part.ended = true;
                usize::try_from(end.saturating_sub(part.at)).unwrap_or(frames)
            }
            _ => frames,
        };
        part.at += keep as u64;
        let gain = part.gain;
        if keep < frames {
            self.carry = samples[keep * channels..].to_vec();
            self.carry_speakers = speakers.to_vec();
        }
        self.emit(&samples[..keep * channels], speakers, rate, gain, out);
    }

    /// Frames of the file's channels at its rate, into the device's, with
    /// the track's ReplayGain.
    fn emit(
        &mut self,
        samples: &[f32],
        speakers: &[Speaker],
        rate: u32,
        gain: f32,
        out: &mut Vec<f32>,
    ) {
        if samples.is_empty() {
            return;
        }
        let remix = match &self.remix {
            Some((layout, remix)) if layout == speakers => remix,
            _ => {
                let remix = Remix::new(speakers, &self.speakers);
                &self.remix.insert((speakers.to_vec(), remix)).1
            }
        };
        self.mixed.clear();
        remix.apply(samples, &mut self.mixed);
        let channels = self.speakers.len();
        self.level = glide(&mut self.mixed, channels, self.level, gain, rate);
        let converter = match &mut self.converter {
            Some((from, converter)) if *from == rate => converter,
            slot => {
                // Another rate: what the old converter holds plays first.
                if let Some((_, old)) = slot {
                    old.finish(out);
                }
                &mut slot
                    .insert((rate, RateConverter::new(rate, self.rate, channels)))
                    .1
            }
        };
        converter.process(&self.mixed, out);
    }

    /// The current part is over: go on with the upcoming track, or end.
    /// `start`: where in `out` this call began adding.
    fn cross(&mut self, out: &mut Vec<f32>, start: usize) -> Decoded {
        let before = (out.len() - start) / self.channels().max(1);
        let Some(part) = self.current.take() else {
            return Decoded::Ended;
        };
        let Some(upcoming) = self.upcoming.take() else {
            self.finish(out);
            return Decoded::Ended;
        };
        let next = upcoming.track.clone();
        let same_file = part.track.input == next.input;
        let follows_on = same_file
            && part
                .end()
                .is_some_and(|end| (next.range.start * f64::from(part.rate)).round() as u64 == end);
        if follows_on {
            // The next CUE track of the same file: the decoder runs on.
            let info = part.source.info().clone();
            self.current = Some(Part {
                track: next.clone(),
                ended: false,
                ..part
            });
            return Decoded::Crossed {
                track: next,
                info,
                at: before,
            };
        }
        self.carry.clear();
        // Repeat one, or another track of the same file: the open source
        // goes back to where the track starts.
        let source = if same_file {
            Ok(part.source)
        } else {
            drop(part);
            upcoming.into_source(self.rate, &self.cancel)
        };
        match source {
            Ok(source) => {
                let info = source.info().clone();
                self.start(source, next.clone(), same_file);
                Decoded::Crossed {
                    track: next,
                    info,
                    at: before,
                }
            }
            Err(error) => {
                // The window advances on its own and shows the failure when
                // it loads the track itself.
                log::info!("the next track didn't open ahead: {error:?}");
                self.finish(out);
                Decoded::Ended
            }
        }
    }

    /// Nothing more at this rate: let the converter give up what it holds.
    fn finish(&mut self, out: &mut Vec<f32>) {
        if let Some((_, converter)) = &mut self.converter {
            converter.finish(out);
        }
        self.converter = None;
        self.carry.clear();
    }

    /// Open the next file on a thread of its own when the current track is
    /// close to its end, so the hand-over doesn't wait for the disk.
    fn open_ahead(&mut self) {
        let (Some(part), Some(upcoming)) = (self.current.as_ref(), self.upcoming.as_mut()) else {
            return;
        };
        if let Some(opening) = &upcoming.opening {
            match opening.try_recv() {
                Ok(opened) => {
                    upcoming.opened = Some(opened);
                    upcoming.opening = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => upcoming.opening = None,
            }
            return;
        }
        let near_end = part.left().is_some_and(|left| left <= OPEN_AHEAD);
        let other_file = upcoming.track.input != part.track.input;
        // A station is connected at the hand-over, not seconds before.
        let file = !matches!(upcoming.track.input, Input::Stream(_));
        if upcoming.opened.is_some() || !near_end || !other_file || !file {
            return;
        }
        let (sender, receiver) = channel();
        let input = upcoming.track.input.clone();
        let rate = self.rate;
        let spawned = std::thread::Builder::new()
            .name("bitstream-open-ahead".into())
            .spawn(move || {
                let _ = sender.send(Decoder::open(&input, None, rate));
            });
        if spawned.is_ok() {
            upcoming.opening = Some(receiver);
        }
    }

    /// The station dropped: try it again after a moment, a few times.
    fn drop_station(&mut self, error: LoadError) -> Decoded {
        let Some(part) = self.current.take() else {
            return Decoded::Ended;
        };
        log::info!("the station dropped ({error:?}); reconnecting");
        self.news.push(News::Reconnecting);
        self.reconnect = Some(Reconnect {
            track: part.track,
            tries: 0,
            at: Instant::now() + RECONNECT_WAITS[0],
        });
        Decoded::Waiting
    }

    fn try_reconnect(&mut self) -> Decoded {
        let reconnect = self.reconnect.as_mut().expect("checked by the caller");
        if Instant::now() < reconnect.at {
            return Decoded::Waiting;
        }
        let track = reconnect.track.clone();
        match Decoder::open(&track.input, Some(self.cancel.clone()), self.rate) {
            Ok(source) => {
                self.reconnect = None;
                self.news.push(News::Reconnected(source.info().clone()));
                self.start(source, track, false);
                Decoded::Waiting
            }
            Err(LoadError::Cancelled) => {
                self.reconnect = None;
                Decoded::Ended
            }
            Err(error) => {
                let reconnect = self.reconnect.as_mut().expect("still there");
                reconnect.tries += 1;
                match RECONNECT_WAITS.get(reconnect.tries) {
                    Some(wait) => {
                        log::info!("the station is still away ({error:?})");
                        reconnect.at = Instant::now() + *wait;
                        Decoded::Waiting
                    }
                    None => {
                        self.reconnect = None;
                        self.news.push(News::Lost(LoadError::Dropped));
                        Decoded::Ended
                    }
                }
            }
        }
    }
}

/// Multiply interleaved frames by a gain that moves from `level` towards
/// `gain`, the whole range in `GAIN_GLIDE`; where it ends up. A gain of
/// exactly 1 leaves the samples as they are (spec 9, bit-perfect).
fn glide(samples: &mut [f32], channels: usize, mut level: f32, gain: f32, rate: u32) -> f32 {
    if level == gain && gain == 1. {
        return level;
    }
    let step = 1. / (GAIN_GLIDE * rate.max(1) as f32);
    for frame in samples.chunks_mut(channels.max(1)) {
        if level != gain {
            level = if (gain - level).abs() <= step {
                gain
            } else {
                level + step.copysign(gain - level)
            };
        }
        for sample in frame {
            *sample *= level;
        }
    }
    level
}

impl Upcoming {
    /// The source opened ahead, or opened now when it isn't ready; music
    /// that is synthesized renders at `rate`. One opened now is a station
    /// (never opened ahead) or a file that wasn't ready: `cancel` lets a
    /// Stop or another track cut its connecting short.
    fn into_source(self, rate: u32, cancel: &Arc<AtomicBool>) -> Result<Decoder, LoadError> {
        if let Some(opened) = self.opened {
            return opened;
        }
        if let Some(opening) = self.opening
            && let Ok(opened) = opening.recv()
        {
            return opened;
        }
        Decoder::open(&self.track.input, Some(cancel.clone()), rate)
    }
}
