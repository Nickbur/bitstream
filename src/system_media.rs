//! Media keys and the system media panel (spec 7): the Windows media flyout
//! (System Media Transport Controls) and Now Playing in the macOS Control
//! Center show the track and its buttons, and the keyboard's Play/Pause,
//! Stop, Next and Previous keys reach the player through them, whichever app
//! is in front.

use crate::inbox::{self, Playback, Request};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use std::time::{Duration, Instant};

/// What the panel shows: the track and whether it plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<f64>,
    pub state: State,
    /// Seconds into the track when the state last changed.
    pub position: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// What a button of the panel, or a media key, asks the player for.
pub fn playback(event: &MediaControlEvent) -> Option<Playback> {
    match event {
        MediaControlEvent::Play => Some(Playback::Play),
        MediaControlEvent::Pause => Some(Playback::Pause),
        MediaControlEvent::Toggle => Some(Playback::PlayPause),
        MediaControlEvent::Stop => Some(Playback::Stop),
        MediaControlEvent::Next => Some(Playback::Next),
        MediaControlEvent::Previous => Some(Playback::Previous),
        _ => None,
    }
}

/// Where the panel's slider was let go, in seconds into the track: Now
/// Playing on macOS and the Windows flyout both offer it.
pub fn seek(event: &MediaControlEvent) -> Option<f64> {
    match event {
        MediaControlEvent::SetPosition(MediaPosition(at)) => Some(at.as_secs_f64()),
        _ => None,
    }
}

/// A position this far from where the panel's own clock has got to is a
/// seek or a restart, and the panel is told.
const JUMP: f64 = 1.5;

/// Where the panel's clock stands `since` after it was shown `shown`: it
/// counts on by itself while playing.
fn panel_clock(shown: &NowPlaying, since: Duration) -> f64 {
    match shown.state {
        State::Playing => shown.position + since.as_secs_f64(),
        State::Paused | State::Stopped => shown.position,
    }
}

/// A field the panel shows. Windows keeps a field it isn't given again, so
/// a track without an album would show the album of the one before.
fn field(value: Option<&str>) -> Option<&str> {
    if cfg!(windows) {
        Some(value.unwrap_or(""))
    } else {
        value
    }
}

/// The player's entry in the system media panel.
pub struct SystemMedia {
    controls: MediaControls,
    shown: NowPlaying,
    /// When `shown` went to the panel.
    shown_at: Instant,
}

impl SystemMedia {
    /// Join the system media panel. On Windows the panel belongs to a window,
    /// so it takes the player window's handle.
    pub fn start(hwnd: Option<*mut std::ffi::c_void>) -> Result<SystemMedia, String> {
        let config = PlatformConfig {
            display_name: crate::config::PRODUCT_NAME,
            dbus_name: "net.burakov.bitstream",
            hwnd,
        };
        let mut controls = MediaControls::new(config).map_err(|e| e.to_string())?;
        controls
            .attach(|event: MediaControlEvent| {
                if let Some(playback) = playback(&event) {
                    inbox::send(Request::Playback(playback));
                } else if let Some(secs) = seek(&event) {
                    inbox::send(Request::Seek(secs));
                }
            })
            .map_err(|e| e.to_string())?;
        let mut media = SystemMedia {
            controls,
            shown: NowPlaying::default(),
            shown_at: Instant::now(),
        };
        media.apply(&NowPlaying::default(), true);
        Ok(media)
    }

    /// Show `now` when the track or its state differs from what the panel
    /// shows, or the position jumped (a seek, a track played again). The
    /// position goes with them: the panel counts on from there.
    pub fn show(&mut self, now: &NowPlaying) {
        let track_changed = now.title != self.shown.title
            || now.artist != self.shown.artist
            || now.album != self.shown.album
            || now.duration != self.shown.duration;
        let jumped = now.state != State::Stopped
            && (now.position - panel_clock(&self.shown, self.shown_at.elapsed())).abs() > JUMP;
        if track_changed || now.state != self.shown.state || jumped {
            self.apply(now, track_changed);
            self.shown = now.clone();
            self.shown_at = Instant::now();
        }
    }

    fn apply(&mut self, now: &NowPlaying, track_changed: bool) {
        if track_changed {
            let metadata = MediaMetadata {
                title: field(now.title.as_deref()),
                artist: field(now.artist.as_deref()),
                album: field(now.album.as_deref()),
                cover_url: None,
                duration: now.duration.and_then(span),
            };
            if let Err(e) = self.controls.set_metadata(metadata) {
                log::warn!("cannot show the track in the media panel: {e}");
            }
        }
        let progress = Some(MediaPosition(
            span(now.position.max(0.)).unwrap_or_default(),
        ));
        let playback = match now.state {
            State::Stopped => MediaPlayback::Stopped,
            State::Playing => MediaPlayback::Playing { progress },
            State::Paused => MediaPlayback::Paused { progress },
        };
        if let Err(e) = self.controls.set_playback(playback) {
            log::warn!("cannot show the state in the media panel: {e}");
        }
    }
}

/// Seconds as the panel takes them; none for a length no clock holds, which
/// would otherwise end the program.
fn span(secs: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(secs).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_no_clock_holds_is_left_out() {
        assert_eq!(span(2.5), Some(Duration::from_millis(2500)));
        for secs in [f64::INFINITY, 1e20, f64::NAN, -1.] {
            assert_eq!(span(secs), None, "{secs}");
        }
    }

    #[test]
    fn media_keys_and_panel_buttons_become_player_commands() {
        assert_eq!(
            playback(&MediaControlEvent::Toggle),
            Some(Playback::PlayPause)
        );
        assert_eq!(playback(&MediaControlEvent::Play), Some(Playback::Play));
        assert_eq!(playback(&MediaControlEvent::Pause), Some(Playback::Pause));
        assert_eq!(playback(&MediaControlEvent::Stop), Some(Playback::Stop));
        assert_eq!(playback(&MediaControlEvent::Next), Some(Playback::Next));
        assert_eq!(
            playback(&MediaControlEvent::Previous),
            Some(Playback::Previous)
        );
        assert_eq!(playback(&MediaControlEvent::Raise), None);
        assert_eq!(playback(&MediaControlEvent::SetVolume(0.4)), None);
    }

    #[test]
    fn the_panels_slider_seeks_in_the_track() {
        let at = MediaControlEvent::SetPosition(MediaPosition(Duration::from_millis(83_500)));
        assert_eq!(seek(&at), Some(83.5));
        assert_eq!(playback(&at), None);
        assert_eq!(seek(&MediaControlEvent::Next), None);
    }

    /// The panel's clock runs on by itself while playing; a position far from
    /// it (a seek, a track played again) is a jump the panel hears of.
    #[test]
    fn the_panels_clock_runs_on_only_while_playing() {
        let mut shown = NowPlaying {
            state: State::Playing,
            position: 10.,
            ..NowPlaying::default()
        };
        assert_eq!(panel_clock(&shown, Duration::from_secs(5)), 15.);
        assert!((120. - panel_clock(&shown, Duration::from_secs(5))).abs() > JUMP);
        assert!((15.4 - panel_clock(&shown, Duration::from_secs(5))).abs() < JUMP);
        shown.state = State::Paused;
        assert_eq!(panel_clock(&shown, Duration::from_secs(5)), 10.);
    }

    #[test]
    fn a_missing_field_clears_the_one_before_on_windows() {
        assert_eq!(field(Some("Antytila")), Some("Antytila"));
        let expected = if cfg!(windows) { Some("") } else { None };
        assert_eq!(field(None), expected);
    }
}
