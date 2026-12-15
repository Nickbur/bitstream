//! The tray icon (menu bar on macOS) and its menu: Play/Pause, Previous,
//! Next, Show window, Quit (spec 2). A left click brings the window back.
//! While music plays, with the window open, hidden or minimized, the icon
//! shows the spectrum (BS22, BS47).

use crate::icon::{self, Frame};
use crate::inbox::{Playback, Request};
use crate::vis::{Analyzer, Bars, FFT_SIZE};
use anyhow::Result;
use std::cell::RefCell;
use std::time::Duration;
use tray_icon::menu::{Menu, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

/// The animated icon's frame rate (BS22): enough for the bars to dance, and
/// a light load on the taskbar, which redraws the icon each time.
pub const FRAME: Duration = Duration::from_millis(1000 / 15);

/// Whether the icon follows the spectrum: music plays, the General switch is
/// on and reduce motion is off. The window being open or not doesn't matter
/// (BS47).
pub fn animates(playing: bool, tray_animation: bool, reduce_motion: bool) -> bool {
    playing && tray_animation && !reduce_motion
}

pub struct Tray {
    tray: TrayIcon,
    play_pause: MenuItem,
    ids: [(MenuId, Request); 5],
    /// The last tooltip, Play/Pause label and frame set, so they only change
    /// when the track, the state or the picture does.
    shown: RefCell<(String, bool, Frame)>,
}

impl Tray {
    pub fn build() -> Result<Tray> {
        let play_pause = MenuItem::new("Play", true, None);
        let previous = MenuItem::new("Previous", true, None);
        let next = MenuItem::new("Next", true, None);
        let show = MenuItem::new("Show window", true, None);
        let quit = MenuItem::new("Quit", true, None);

        let menu = Menu::new();
        menu.append(&play_pause)?;
        menu.append(&previous)?;
        menu.append(&next)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&show)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&quit)?;

        let builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(crate::config::PRODUCT_NAME)
            .with_menu_on_left_click(false);
        // The macOS menu bar tints a template image to match itself.
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(icon::tray_icon());
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(icon::tray_icon());
        let tray = builder.build()?;

        Ok(Tray {
            ids: [
                (
                    play_pause.id().clone(),
                    Request::Playback(Playback::PlayPause),
                ),
                (previous.id().clone(), Request::Playback(Playback::Previous)),
                (next.id().clone(), Request::Playback(Playback::Next)),
                (show.id().clone(), Request::Show),
                (quit.id().clone(), Request::Quit),
            ],
            play_pause,
            shown: RefCell::new((crate::config::PRODUCT_NAME.to_string(), false, Frame::STILL)),
            tray,
        })
    }

    /// What a menu item asks for, if it is one of ours.
    pub fn request(&self, id: &MenuId) -> Option<Request> {
        self.ids
            .iter()
            .find(|(item, _)| item == id)
            .map(|(_, request)| request.clone())
    }

    /// Show the current track in the tooltip and offer Pause while it plays.
    pub fn show(&self, tooltip: &str, playing: bool) {
        let mut shown = self.shown.borrow_mut();
        if shown.0 != tooltip {
            let _ = self.tray.set_tooltip(Some(tooltip));
            shown.0 = tooltip.to_string();
        }
        if shown.1 != playing {
            self.play_pause
                .set_text(if playing { "Pause" } else { "Play" });
            shown.1 = playing;
        }
    }

    /// Draw `frame`; [`Frame::STILL`] puts the logo back.
    pub fn show_frame(&self, frame: Frame) {
        let mut shown = self.shown.borrow_mut();
        if shown.2 == frame {
            return;
        }
        shown.2 = frame;
        let icon = icon::frame_icon(&frame);
        #[cfg(target_os = "macos")]
        let result = self.tray.set_icon_templated(Some(icon));
        #[cfg(not(target_os = "macos"))]
        let result = self.tray.set_icon(Some(icon));
        if let Err(e) = result {
            log::warn!("cannot draw the tray icon: {e}");
        }
    }
}

/// The spectrum for the tray: five bands of the playing signal, with the
/// player's own falloff and peaks (spec 4), one frame at a time.
pub struct Meter {
    analyzer: Analyzer,
    bars: Bars,
    samples: Vec<f32>,
}

impl Default for Meter {
    fn default() -> Self {
        Meter {
            analyzer: Analyzer::new(),
            bars: Bars::default(),
            samples: vec![0.; FFT_SIZE],
        }
    }
}

impl Meter {
    /// The buffer the caller fills with the latest samples, oldest first.
    pub fn samples(&mut self) -> &mut [f32] {
        &mut self.samples
    }

    /// The next frame, `dt` seconds after the last, for the samples in the
    /// buffer played at `sample_rate`.
    pub fn next(&mut self, sample_rate: u32, dt: f32, bar_falloff: u8, peak_falloff: u8) -> Frame {
        let levels = if sample_rate > 0 {
            self.analyzer.levels(&self.samples, sample_rate, icon::BARS)
        } else {
            vec![0.; icon::BARS]
        };
        self.bars.update(&levels, dt, bar_falloff, peak_falloff);
        Frame::from_levels(&self.bars.levels, &self.bars.peaks)
    }

    /// Start from silence next time: the animation stopped.
    pub fn reset(&mut self) {
        self.bars.clear();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_icon_animates_while_music_plays_whatever_the_window_does() {
        use super::animates;
        assert!(animates(true, true, false), "playing, window open or not");
        assert!(!animates(false, true, false), "paused or stopped");
        assert!(!animates(true, false, false), "the General switch is off");
        assert!(!animates(true, true, true), "reduce motion is on");
    }

    use super::*;

    fn tone(hz: f32, rate: u32, amplitude: f32) -> impl Iterator<Item = f32> {
        (0..FFT_SIZE).map(move |i| {
            (2. * std::f32::consts::PI * hz * i as f32 / rate as f32).sin() * amplitude
        })
    }

    #[test]
    fn a_bass_tone_lights_the_first_bar_and_a_treble_one_the_last() {
        let rate = 48_000;
        let mut meter = Meter::default();
        for (slot, sample) in meter.samples().iter_mut().zip(tone(60., rate, 0.5)) {
            *slot = sample;
        }
        let bass = meter.next(rate, 0.066, 2, 2);
        assert!(bass.bars[0] >= 4, "{bass:?}");
        assert!(bass.bars[4] <= 1, "{bass:?}");

        let mut meter = Meter::default();
        for (slot, sample) in meter.samples().iter_mut().zip(tone(9_000., rate, 0.5)) {
            *slot = sample;
        }
        let treble = meter.next(rate, 0.066, 2, 2);
        assert!(treble.bars[4] >= 4, "{treble:?}");
        assert!(treble.bars[0] <= 1, "{treble:?}");
    }

    #[test]
    fn bars_fall_after_the_sound_stops_and_peaks_linger() {
        let rate = 44_100;
        let mut meter = Meter::default();
        for (slot, sample) in meter.samples().iter_mut().zip(tone(1_000., rate, 0.5)) {
            *slot = sample;
        }
        let loud = meter.next(rate, 0.066, 2, 2);
        meter.samples().fill(0.);
        let after = meter.next(rate, 0.066, 2, 2);
        let loudest = (0..icon::BARS).max_by_key(|&bar| loud.bars[bar]).unwrap();
        assert!(after.bars[loudest] <= loud.bars[loudest]);
        assert_eq!(after.peaks[loudest], loud.peaks[loudest], "the peak holds");
        for _ in 0..60 {
            meter.next(rate, 0.066, 2, 2);
        }
        assert_eq!(meter.next(rate, 0.066, 2, 2), Frame::from_levels(&[], &[]));
    }

    #[test]
    fn without_an_output_the_meter_stays_dark() {
        let mut meter = Meter::default();
        meter.samples().fill(0.9);
        let frame = meter.next(0, 0.066, 2, 2);
        assert_eq!(frame.bars, [0; icon::BARS]);
        meter.reset();
        assert_eq!(meter.next(0, 0.066, 2, 2).peaks, [None; icon::BARS]);
    }
}
