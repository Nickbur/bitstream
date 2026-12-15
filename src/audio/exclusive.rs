//! WASAPI exclusive mode (spec 9, Windows only): the device opened without
//! the system mixer, at the track's own sample rate and bit depth when the
//! device takes them. With the volume at 100%, the balance in the middle,
//! the equalizer off or flat and no ReplayGain, every sample reaches the
//! device as the file holds it.
//!
//! The device is held while a track plays or is paused and let go when
//! playback stops, so other apps can play when Bitstream doesn't. A track of
//! another format reopens it: tracks of one format follow each other without
//! a gap, a change of format leaves a short one. A device that refuses (held
//! by another app, exclusive mode not allowed, no format it takes) plays on
//! through the system mixer, and the title says why.
//!
//! The stream runs on a thread of its own that waits for the device's
//! event, renders a buffer (`render`, the same as the system mixer's
//! callback) and converts it to the device's integers.

use super::Shared;
use super::render::Render;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_DEVICE_IN_USE,
    AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED, AUDCLNT_E_RESOURCES_INVALIDATED,
    AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    DEVICE_STATE, EDataFlow, ERole, IAudioClient, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    WaitForSingleObject,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, w};

/// How long the stream waits for the device to ask for sound before it
/// takes the device as unable to keep exclusive mode up: a device asks
/// every 10 ms or so.
const DEVICE_SILENT_MS: u32 = 500;

/// The format the device is opened at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    /// Bits a sample takes in the buffer: 16, 24 or 32.
    pub container: u16,
    /// Bits of it that carry the sound.
    pub valid: u16,
    pub float: bool,
}

impl Format {
    const fn int(rate: u32, container: u16, valid: u16) -> Format {
        Format {
            rate,
            container,
            valid,
            float: false,
        }
    }

    const fn float(rate: u32) -> Format {
        Format {
            rate,
            container: 32,
            valid: 32,
            float: true,
        }
    }

    fn bytes(self) -> usize {
        usize::from(self.container / 8)
    }

    /// Whether a track at `rate` with `bits` per sample (none for a lossy
    /// format) plays on this format sample for sample, so the stream needn't
    /// be reopened for it. 32-bit floats hold any integer up to 24 bits.
    pub fn carries(self, rate: u32, bits: Option<u8>) -> bool {
        let precision = if self.float { 24 } else { self.valid };
        self.rate == rate && bits.is_none_or(|bits| u16::from(bits) <= precision)
    }
}

/// The formats to try for a track at `rate` with `bits` per sample, best
/// first: the track's own rate before the device's mixer rate, and the
/// track's own depth (or the nearest that holds it) before the rest. A lossy
/// track has no depth of its own; 24 bits hold more than it carries.
pub fn candidates(rate: u32, bits: Option<u8>, mixer_rate: u32) -> Vec<Format> {
    let depths = |rate| match bits {
        Some(bits) if bits <= 16 => [
            Format::int(rate, 16, 16),
            Format::int(rate, 32, 24),
            Format::int(rate, 24, 24),
            Format::int(rate, 32, 32),
            Format::float(rate),
        ],
        Some(bits) if bits > 24 => [
            Format::int(rate, 32, 32),
            Format::float(rate),
            Format::int(rate, 32, 24),
            Format::int(rate, 24, 24),
            Format::int(rate, 16, 16),
        ],
        _ => [
            Format::int(rate, 32, 24),
            Format::int(rate, 24, 24),
            Format::int(rate, 32, 32),
            Format::float(rate),
            Format::int(rate, 16, 16),
        ],
    };
    let mut formats = depths(rate).to_vec();
    if mixer_rate != rate {
        formats.extend(depths(mixer_rate));
    }
    formats
}

/// The first of the candidates the device takes.
pub fn choose(
    rate: u32,
    bits: Option<u8>,
    mixer_rate: u32,
    mut takes: impl FnMut(Format) -> bool,
) -> Option<Format> {
    candidates(rate, bits, mixer_rate)
        .into_iter()
        .find(|&format| takes(format))
}

/// Why the device wasn't opened in exclusive mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Another app has it in exclusive mode.
    InUse,
    /// The device's properties don't allow exclusive mode.
    NotAllowed,
    /// It takes none of the formats the track could play at.
    NoFormat,
    /// It took the stream, then stopped asking for sound: the virtual
    /// devices of sound enhancers do that.
    Stalled,
    /// Anything else, in the system's words.
    Failed(String),
}

impl Refusal {
    /// The refusal a WASAPI error means.
    pub fn of(code: HRESULT) -> Refusal {
        match code {
            AUDCLNT_E_DEVICE_IN_USE => Refusal::InUse,
            AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => Refusal::NotAllowed,
            AUDCLNT_E_UNSUPPORTED_FORMAT => Refusal::NoFormat,
            AUDCLNT_E_RESOURCES_INVALIDATED => Refusal::Stalled,
            other => Refusal::Failed(other.message().trim_end_matches(['.', ' ']).to_string()),
        }
    }

    /// Whether the device itself can't: the player doesn't try it again
    /// until the setting or the device changes. Another app holding it, or
    /// an error, may pass, so the next track tries again.
    pub fn lasts(&self) -> bool {
        matches!(
            self,
            Refusal::NotAllowed | Refusal::NoFormat | Refusal::Stalled
        )
    }

    /// The notice the title shows for 15 s (spec 3): what happened, and
    /// what to do when the user can do something.
    pub fn notice(&self) -> String {
        let why = match self {
            Refusal::InUse => "another app has the device to itself".to_string(),
            Refusal::NotAllowed => {
                return "Exclusive mode didn't start: the device doesn't allow it. Turn on \"Allow applications to take exclusive control\" in the device's properties in Windows sound settings".into();
            }
            Refusal::NoFormat => "the device takes none of this track's formats".to_string(),
            Refusal::Stalled => {
                return "Exclusive mode stopped: the device couldn't keep it up (a sound enhancer's virtual device can't). Playing through the system mixer".into();
            }
            Refusal::Failed(why) => why.clone(),
        };
        format!("Exclusive mode didn't start: {why}. Playing through the system mixer")
    }
}

/// The WASAPI endpoint of a cpal device id ("wasapi:{0.0.0.00000000}.{...}").
pub fn endpoint(cpal_id: &str) -> Option<&str> {
    cpal_id.strip_prefix("wasapi:").filter(|id| !id.is_empty())
}

/// Samples of -1..1 as the device's bytes, little-endian. A sample that came
/// from an integer of the format's depth goes back to that integer exactly.
pub fn write(format: Format, samples: &[f32], out: &mut [u8]) {
    let bytes = format.bytes();
    for (sample, out) in samples.iter().zip(out.chunks_exact_mut(bytes)) {
        if format.float {
            out.copy_from_slice(&sample.clamp(-1., 1.).to_le_bytes());
            continue;
        }
        let scale = f64::from(1u32 << (format.valid - 1));
        let value = (f64::from(*sample) * scale)
            .round()
            .clamp(-scale, scale - 1.) as i32;
        // The sound sits in the top bits of a wider container; a narrower
        // one takes the low bytes.
        let value = value << (format.container - format.valid);
        out.copy_from_slice(&value.to_le_bytes()[..bytes]);
    }
}

/// The open exclusive stream: dropping it stops the thread and lets the
/// device go.
pub struct Stream {
    control: Arc<Control>,
    thread: Option<JoinHandle<()>>,
    pub format: Format,
    pub channels: usize,
}

impl Stream {
    /// The device stopped asking for sound while it still exists: it can't
    /// keep exclusive mode up, and the mixer has to play.
    pub fn stalled(&self) -> bool {
        self.control.stalled.load(Ordering::Acquire)
    }
}

/// What the decoder and the stream's thread tell each other.
#[derive(Default)]
struct Control {
    /// The decoder lets the device go.
    stop: AtomicBool,
    /// The thread ended because the device stopped asking for sound.
    stalled: AtomicBool,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Open `device` (cpal's id; none: the system default, followed when it
/// changes) for a track at `rate` with `bits`. The ring buffer is made
/// once the format is known: `capacity` gives its size for a rate and a
/// channel count.
pub fn open(
    device: Option<&str>,
    rate: u32,
    bits: Option<u8>,
    shared: Arc<Shared>,
    capacity: impl FnOnce(u32, usize) -> usize,
) -> Result<(Stream, Producer<f32>, usize), Refusal> {
    let endpoint = match device {
        Some(id) => Some(
            endpoint(id)
                .ok_or_else(|| Refusal::Failed("the chosen device isn't a WASAPI one".into()))?
                .to_string(),
        ),
        None => None,
    };
    let (ready_tx, ready_rx) = channel();
    let (ring_tx, ring_rx) = channel();
    let control = Arc::new(Control::default());
    let thread_control = control.clone();
    let thread = std::thread::Builder::new()
        .name("bitstream-exclusive".into())
        .spawn(move || {
            run(
                endpoint,
                rate,
                bits,
                shared,
                ready_tx,
                ring_rx,
                thread_control,
            )
        })
        .map_err(|e| Refusal::Failed(e.to_string()))?;
    let opened = ready_rx.recv();
    let (format, channels) = match opened {
        Ok(Ok(opened)) => opened,
        Ok(Err(refusal)) => {
            let _ = thread.join();
            return Err(refusal);
        }
        Err(_) => {
            let _ = thread.join();
            return Err(Refusal::Failed("the audio thread stopped".into()));
        }
    };
    let size = capacity(format.rate, channels);
    let (producer, consumer) = RingBuffer::new(size);
    let _ = ring_tx.send(consumer);
    Ok((
        Stream {
            control,
            thread: Some(thread),
            format,
            channels,
        },
        producer,
        size,
    ))
}

/// COM for this thread, as long as it lives.
struct Com(bool);

impl Com {
    fn new() -> Com {
        Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Tells the decoder when the system default moves to another device, so a
/// stream following it is opened again there (spec 9), as cpal does for the
/// mixer's streams.
#[windows::core::implement(IMMNotificationClient)]
struct DefaultFollower {
    shared: Arc<Shared>,
}

impl IMMNotificationClient_Impl for DefaultFollower_Impl {
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _id: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            self.shared.device_lost.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn OnDeviceStateChanged(
        &self,
        _id: &PCWSTR,
        _state: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _id: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

/// The device opened and its stream initialized, not started yet.
struct Opened {
    enumerator: IMMDeviceEnumerator,
    follower: Option<IMMNotificationClient>,
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    format: Format,
    channels: usize,
    frames: u32,
}

fn refused(error: windows::core::Error) -> Refusal {
    Refusal::of(error.code())
}

fn wave(format: Format, channels: u16, mask: u32) -> WAVEFORMATEXTENSIBLE {
    let block = channels * format.container / 8;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: format.rate,
            nAvgBytesPerSec: format.rate * u32::from(block),
            nBlockAlign: block,
            wBitsPerSample: format.container,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: format.valid,
        },
        dwChannelMask: mask,
        SubFormat: if format.float {
            KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            KSDATAFORMAT_SUBTYPE_PCM
        },
    }
}

impl Opened {
    /// # Safety
    /// COM is initialized on this thread.
    unsafe fn new(
        endpoint: Option<&str>,
        rate: u32,
        bits: Option<u8>,
        shared: &Arc<Shared>,
    ) -> Result<Opened, Refusal> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(refused)?;
            let device: IMMDevice = match endpoint {
                Some(id) => enumerator.GetDevice(&HSTRING::from(id)),
                None => enumerator.GetDefaultAudioEndpoint(eRender, eConsole),
            }
            .map_err(refused)?;
            let mut client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(refused)?;
            // The mixer's format gives the device's channels and their
            // speakers, and the rate to fall back to.
            let mix = client.GetMixFormat().map_err(refused)?;
            let mixer = std::ptr::read_unaligned(mix);
            let mask = if u32::from(mixer.wFormatTag) == WAVE_FORMAT_EXTENSIBLE {
                std::ptr::read_unaligned(mix.cast::<WAVEFORMATEXTENSIBLE>()).dwChannelMask
            } else {
                0
            };
            CoTaskMemFree(Some(mix.cast()));
            let channels = mixer.nChannels.max(1);
            let mixer_rate = mixer.nSamplesPerSec;
            // A device held by another app may say so already here.
            let mut held = None;
            let format = choose(rate, bits, mixer_rate, |format| {
                let asked = wave(format, channels, mask);
                let answer =
                    client.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &asked.Format, None);
                if answer.is_err() && answer != AUDCLNT_E_UNSUPPORTED_FORMAT {
                    held = Some(answer);
                }
                answer.0 == 0
            })
            .ok_or_else(|| held.map_or(Refusal::NoFormat, Refusal::of))?;
            let asked = wave(format, channels, mask);
            let mut period = 0i64;
            client
                .GetDevicePeriod(Some(&mut period), None)
                .map_err(refused)?;
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            let initialized = client.Initialize(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                flags,
                period,
                period,
                &asked.Format,
                None,
            );
            match initialized {
                // Some devices want a period that is a whole number of their
                // own blocks: the size they suggest, on a fresh client.
                Err(error) if error.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                    let frames = client.GetBufferSize().map_err(refused)?;
                    period =
                        (10_000_000. * f64::from(frames) / f64::from(format.rate)).round() as i64;
                    client = device.Activate(CLSCTX_ALL, None).map_err(refused)?;
                    client
                        .Initialize(
                            AUDCLNT_SHAREMODE_EXCLUSIVE,
                            flags,
                            period,
                            period,
                            &asked.Format,
                            None,
                        )
                        .map_err(refused)?;
                }
                other => other.map_err(refused)?,
            }
            let event = CreateEventW(None, false, false, PCWSTR::null()).map_err(refused)?;
            let ready = client
                .SetEventHandle(event)
                .and_then(|()| client.GetBufferSize())
                .and_then(|frames| {
                    client
                        .GetService::<IAudioRenderClient>()
                        .map(|render| (frames, render))
                });
            let (frames, render) = match ready {
                Ok(ready) => ready,
                Err(error) => {
                    let _ = CloseHandle(event);
                    return Err(refused(error));
                }
            };
            let follower = endpoint.is_none().then(|| -> IMMNotificationClient {
                DefaultFollower {
                    shared: shared.clone(),
                }
                .into()
            });
            if let Some(follower) = &follower
                && let Err(e) = enumerator.RegisterEndpointNotificationCallback(follower)
            {
                log::warn!("exclusive mode won't follow the system default: {e}");
            }
            Ok(Opened {
                enumerator,
                follower,
                client,
                render,
                event,
                format,
                channels: usize::from(channels),
                frames,
            })
        }
    }

    /// Play from `consumer` until told to stop or the device goes away.
    fn play(&self, mut consumer: Consumer<f32>, shared: &Shared, control: &Control) {
        let mut render = Render::new(self.format.rate, self.channels, shared);
        let samples_per_buffer = self.frames as usize * self.channels;
        let mut samples = vec![0f32; samples_per_buffer];
        let bytes = samples_per_buffer * self.format.bytes();
        let mut task = 0u32;
        // The system's scheduler gives audio threads their time first.
        let priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok();
        let started = unsafe {
            // The first buffer is filled before the start, as exclusive mode
            // asks.
            self.render
                .GetBuffer(self.frames)
                .and_then(|_| {
                    self.render
                        .ReleaseBuffer(self.frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                })
                .and_then(|()| self.client.Start())
        };
        // The stream can't go on: the decoder opens the output again, and
        // learns whether the device gave up on exclusive mode (a stall)
        // rather than went away.
        let end = |stall: bool| {
            control.stalled.store(stall, Ordering::Release);
            shared.device_lost.store(true, Ordering::Release);
        };
        if let Err(e) = started {
            log::warn!("the exclusive stream didn't start: {e}");
            end(false);
        } else {
            while !control.stop.load(Ordering::Acquire) {
                let woke = unsafe { WaitForSingleObject(self.event, DEVICE_SILENT_MS) };
                if woke != WAIT_OBJECT_0 {
                    log::warn!("the device stopped asking for sound in exclusive mode");
                    end(true);
                    break;
                }
                // In exclusive mode each event asks for a whole buffer.
                let written = unsafe { self.render.GetBuffer(self.frames) }.and_then(|buffer| {
                    render.fill(shared, &mut consumer, &mut samples);
                    let out = unsafe { std::slice::from_raw_parts_mut(buffer, bytes) };
                    write(self.format, &samples, out);
                    unsafe { self.render.ReleaseBuffer(self.frames, 0) }
                });
                if let Err(e) = written {
                    log::info!("the exclusive stream ended: {e}");
                    end(Refusal::of(e.code()) == Refusal::Stalled);
                    break;
                }
            }
            let _ = unsafe { self.client.Stop() };
        }
        if let Some(priority) = priority {
            let _ = unsafe { AvRevertMmThreadCharacteristics(priority) };
        }
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        unsafe {
            if let Some(follower) = &self.follower {
                let _ = self
                    .enumerator
                    .UnregisterEndpointNotificationCallback(follower);
            }
            let _ = CloseHandle(self.event);
        }
    }
}

/// The stream's thread: open, report the format, wait for the ring buffer,
/// play.
fn run(
    endpoint: Option<String>,
    rate: u32,
    bits: Option<u8>,
    shared: Arc<Shared>,
    ready: Sender<Result<(Format, usize), Refusal>>,
    ring: Receiver<Consumer<f32>>,
    control: Arc<Control>,
) {
    let _com = Com::new();
    let opened = match unsafe { Opened::new(endpoint.as_deref(), rate, bits, &shared) } {
        Ok(opened) => opened,
        Err(refusal) => {
            let _ = ready.send(Err(refusal));
            return;
        }
    };
    if ready.send(Ok((opened.format, opened.channels))).is_err() {
        return;
    }
    if let Ok(consumer) = ring.recv() {
        opened.play(consumer, &shared, &control);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16-bit CD track on a device that takes 16 and 24 bits at 44.1 kHz:
    /// its own format.
    #[test]
    fn a_track_gets_its_own_rate_and_depth_when_the_device_takes_them() {
        let takes = |format: Format| {
            [44_100, 48_000, 96_000].contains(&format.rate)
                && !format.float
                && format.container != 24
        };
        assert_eq!(
            choose(44_100, Some(16), 48_000, takes),
            Some(Format::int(44_100, 16, 16))
        );
        assert_eq!(
            choose(96_000, Some(24), 48_000, takes),
            Some(Format::int(96_000, 32, 24)),
            "24 bits in a 32-bit container"
        );
        assert_eq!(
            choose(48_000, None, 48_000, takes),
            Some(Format::int(48_000, 32, 24)),
            "a lossy track at 24 bits"
        );
    }

    /// The nearest depth that holds the track comes before a smaller one; a
    /// rate the device doesn't take falls back to its mixer's rate.
    #[test]
    fn a_device_that_lacks_the_format_gets_the_nearest_one() {
        let only_32 =
            |format: Format| format.rate == 48_000 && format.container == 32 && !format.float;
        assert_eq!(
            choose(48_000, Some(16), 48_000, only_32),
            Some(Format::int(48_000, 32, 24)),
            "16 bits padded to 24, still sample for sample"
        );
        assert_eq!(
            choose(88_200, Some(24), 48_000, only_32),
            Some(Format::int(48_000, 32, 24)),
            "88.2 kHz isn't taken: resampled to the mixer's 48 kHz"
        );
        assert_eq!(choose(44_100, Some(16), 48_000, |_| false), None);
        let order = candidates(44_100, Some(24), 44_100);
        assert_eq!(order.len(), 5, "no rate twice");
        assert_eq!(order[0], Format::int(44_100, 32, 24));
    }

    #[test]
    fn a_stream_carries_a_track_of_its_rate_and_no_deeper() {
        let stream = Format::int(44_100, 32, 24);
        assert!(stream.carries(44_100, Some(16)));
        assert!(stream.carries(44_100, Some(24)));
        assert!(stream.carries(44_100, None), "a lossy track");
        assert!(!stream.carries(44_100, Some(32)));
        assert!(!stream.carries(48_000, Some(16)), "another rate reopens");
        let cd = Format::int(44_100, 16, 16);
        assert!(!cd.carries(44_100, Some(24)), "a 24-bit track reopens it");
        assert!(Format::float(44_100).carries(44_100, Some(24)));
    }

    /// Every 16-bit value, and 24-bit values across the range, come back to
    /// the integer they were decoded from (spec 9, bit-perfect).
    #[test]
    fn samples_go_back_to_the_integers_they_came_from() {
        let all: Vec<i16> = (i16::MIN..=i16::MAX).collect();
        let samples: Vec<f32> = all.iter().map(|&v| f32::from(v) / 32_768.).collect();
        let mut out = vec![0u8; samples.len() * 2];
        write(Format::int(44_100, 16, 16), &samples, &mut out);
        let back: Vec<i16> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        assert_eq!(back, all);

        let deep: Vec<i32> = (-(1 << 23)..(1 << 23))
            .step_by(997)
            .chain([(1 << 23) - 1])
            .collect();
        // FFmpeg hands 24-bit FLAC out as 32-bit integers, sound in the top
        // bits; the decoder makes floats of them.
        let samples: Vec<f32> = deep
            .iter()
            .map(|&v| (v << 8) as f32 / 2_147_483_648.)
            .collect();
        let mut in_32 = vec![0u8; samples.len() * 4];
        write(Format::int(96_000, 32, 24), &samples, &mut in_32);
        let back: Vec<i32> = in_32
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| i32::from_le_bytes(*b) >> 8)
            .collect();
        assert_eq!(back, deep);
        let mut packed = vec![0u8; samples.len() * 3];
        write(Format::int(96_000, 24, 24), &samples, &mut packed);
        let back: Vec<i32> = packed
            .as_chunks::<3>()
            .0
            .iter()
            .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8)
            .collect();
        assert_eq!(back, deep);
        let mut wide = vec![0u8; samples.len() * 4];
        write(Format::int(96_000, 32, 32), &samples, &mut wide);
        let back: Vec<i32> = wide
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| i32::from_le_bytes(*b) >> 8)
            .collect();
        assert_eq!(back, deep);
    }

    #[test]
    fn sound_past_full_scale_stops_at_the_largest_integer() {
        let mut out = [0u8; 6];
        write(Format::int(48_000, 16, 16), &[1.5, -1.5, 1.], &mut out);
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), i16::MAX);
        assert_eq!(i16::from_le_bytes([out[2], out[3]]), i16::MIN);
        assert_eq!(i16::from_le_bytes([out[4], out[5]]), i16::MAX);
        let mut float = [0u8; 4];
        write(Format::float(48_000), &[1.2], &mut float);
        assert_eq!(f32::from_le_bytes(float), 1.);
    }

    /// The device refuses: the title says why, and what to do where the
    /// user can.
    #[test]
    fn each_refusal_says_why() {
        assert_eq!(Refusal::of(AUDCLNT_E_DEVICE_IN_USE), Refusal::InUse);
        assert_eq!(
            Refusal::of(AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED),
            Refusal::NotAllowed
        );
        assert_eq!(Refusal::of(AUDCLNT_E_UNSUPPORTED_FORMAT), Refusal::NoFormat);
        assert_eq!(
            Refusal::of(AUDCLNT_E_RESOURCES_INVALIDATED),
            Refusal::Stalled
        );
        assert!(
            Refusal::Stalled
                .notice()
                .starts_with("Exclusive mode stopped: the device couldn't keep it up")
        );
        assert!(matches!(
            Refusal::of(HRESULT(0x8007_0005_u32 as i32)),
            Refusal::Failed(_)
        ));
        assert_eq!(
            Refusal::InUse.notice(),
            "Exclusive mode didn't start: another app has the device to itself. Playing through the system mixer"
        );
        assert!(
            Refusal::NotAllowed
                .notice()
                .contains("Allow applications to take exclusive control")
        );
        let failed = Refusal::Failed("Access is denied".into()).notice();
        assert_eq!(
            failed,
            "Exclusive mode didn't start: Access is denied. Playing through the system mixer"
        );
    }

    /// What the device itself can't do isn't tried again at every track;
    /// another app holding it may let go.
    #[test]
    fn refusals_of_the_device_itself_last() {
        assert!(Refusal::NotAllowed.lasts());
        assert!(Refusal::NoFormat.lasts());
        assert!(Refusal::Stalled.lasts());
        assert!(!Refusal::InUse.lasts());
        assert!(!Refusal::Failed("Access is denied".into()).lasts());
    }

    #[test]
    fn a_cpal_device_id_names_its_endpoint() {
        assert_eq!(
            endpoint("wasapi:{0.0.0.00000000}.{5f2c}"),
            Some("{0.0.0.00000000}.{5f2c}")
        );
        assert_eq!(endpoint("asio:Focusrite"), None);
        assert_eq!(endpoint("wasapi:"), None);
    }

    /// This machine's default device: opened in exclusive mode for a CD
    /// track, it asks for sound from the ring buffer, and once the stream is
    /// dropped it is free to open again. A device that refuses (or a machine
    /// without one) says why instead. Silent: the volume is 0.
    #[test]
    fn the_default_device_opens_in_exclusive_mode_or_says_why() {
        use crate::audio::{Status, fixtures, ring_capacity};
        use std::time::{Duration, Instant};
        let _device = fixtures::device();
        let shared = Arc::new(Shared::new(0., 0.));
        shared.set_status(Status::Playing);
        match open(None, 44_100, Some(16), shared.clone(), ring_capacity) {
            Ok((stream, mut producer, capacity)) => {
                assert!(stream.format.valid >= 16, "{:?}", stream.format);
                assert!(stream.channels >= 1);
                assert_eq!(producer.slots(), capacity);
                while producer.push(0.).is_ok() {}
                let deadline = Instant::now() + Duration::from_secs(1);
                while shared.played.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(
                    shared.played.load(Ordering::Acquire) > 0,
                    "the device asks for sound"
                );
                drop(stream);
                let again = open(None, 44_100, Some(16), shared, ring_capacity);
                assert!(again.is_ok(), "let go when dropped: {:?}", again.err());
            }
            Err(refusal) => assert!(!refusal.notice().is_empty(), "{refusal:?}"),
        }
    }
}
