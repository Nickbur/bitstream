//! The output stream through the system mixer: one device through cpal, fed
//! by the audio callback, which renders frames of the device's channels from
//! the ring buffer (`render`). A device that goes away, or a system default
//! that changes under a stream following it, is reported to the decoder,
//! which opens the output again (spec 9).

use super::Shared;
use super::render::Render;
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use rtrb::Consumer;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Frames rendered at a time; a callback asking for more gets several
/// pieces.
const RENDER_FRAMES: usize = 1024;

/// The open output and its format.
pub struct Output {
    /// Kept alive: dropping it stops the sound.
    _stream: Stream,
    pub sample_rate: u32,
    pub channels: usize,
}

/// The device's own rate and channel count: the format the system mixes in
/// (spec 9 leaves bit-perfect output to WASAPI exclusive mode).
pub fn format(device: &cpal::Device) -> Option<(u32, usize)> {
    let config = device.default_output_config().ok()?;
    Some((config.sample_rate(), usize::from(config.channels()).max(1)))
}

/// Open `device` at its own format and start its callback.
pub fn open(
    device: &cpal::Device,
    shared: Arc<Shared>,
    consumer: Consumer<f32>,
) -> Result<Output, String> {
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let config = supported.config();
    let sample_rate = config.sample_rate;
    let channels = usize::from(config.channels).max(1);
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(device, config, shared, consumer),
        SampleFormat::I16 => build::<i16>(device, config, shared, consumer),
        SampleFormat::I32 => build::<i32>(device, config, shared, consumer),
        SampleFormat::U16 => build::<u16>(device, config, shared, consumer),
        other => Err(format!(
            "the device's sample format {other} isn't supported"
        )),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Output {
        _stream: stream,
        sample_rate,
        channels,
    })
}

/// Whether an error from the stream means it can't go on where it is: the
/// device went away, or the system default changed under a stream that
/// follows it.
pub fn needs_reopen(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated
    )
}

fn build<T>(
    device: &cpal::Device,
    config: StreamConfig,
    shared: Arc<Shared>,
    mut consumer: Consumer<f32>,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let shared_for_errors = shared.clone();
    let channels = usize::from(config.channels).max(1);
    let mut render = Render::new(config.sample_rate, channels, &shared);
    // Rendered in pieces of this size: allocated here, never in the
    // callback.
    let mut rendered = vec![0f32; RENDER_FRAMES * channels];
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                for piece in data.chunks_mut(rendered.len()) {
                    let rendered = &mut rendered[..piece.len()];
                    render.fill(&shared, &mut consumer, rendered);
                    for (sample, value) in piece.iter_mut().zip(rendered.iter()) {
                        *sample = T::from_sample(*value);
                    }
                }
            },
            {
                let shared = shared_for_errors;
                move |e: cpal::Error| {
                    if needs_reopen(e.kind()) {
                        shared.device_lost.store(true, Ordering::Release);
                    } else {
                        log::warn!("audio output: {e}");
                    }
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_or_invalidated_device_is_reopened_and_other_errors_are_not() {
        assert!(needs_reopen(ErrorKind::DeviceNotAvailable));
        assert!(needs_reopen(ErrorKind::StreamInvalidated));
        assert!(
            !needs_reopen(ErrorKind::DeviceChanged),
            "rerouted by the system"
        );
        assert!(!needs_reopen(ErrorKind::DeviceBusy));
    }
}
