//! Media keys and the system media panel (spec 7): the Windows media flyout
//! (System Media Transport Controls) and Now Playing in the macOS Control
//! Center show the track and its buttons, and the keyboard's Play/Pause,
//! Stop, Next and Previous keys reach the player through them, whichever app
//! is in front.

use crate::inbox::{self, Playback, Request};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use std::time::Duration;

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

/// What a button of the panel, or a media key, asks the player for. Seeking
/// from the panel is not offered: the player seeks with its own keys.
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

/// The player's entry in the system media panel.
pub struct SystemMedia {
    controls: MediaControls,
    shown: NowPlaying,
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
                }
            })
            .map_err(|e| e.to_string())?;
        let mut media = SystemMedia {
            controls,
            shown: NowPlaying::default(),
        };
        media.apply(&NowPlaying::default(), true);
        Ok(media)
    }

    /// Show `now` when the track or its state differs from what the panel
    /// shows. The position goes with them: the panel counts on from there.
    pub fn show(&mut self, now: &NowPlaying) {
        let track_changed = now.title != self.shown.title
            || now.artist != self.shown.artist
            || now.album != self.shown.album
            || now.duration != self.shown.duration;
        if track_changed || now.state != self.shown.state {
            self.apply(now, track_changed);
            self.shown = now.clone();
        }
    }

    fn apply(&mut self, now: &NowPlaying, track_changed: bool) {
        if track_changed {
            let metadata = MediaMetadata {
                title: now.title.as_deref(),
                artist: now.artist.as_deref(),
                album: now.album.as_deref(),
                cover_url: None,
                duration: now.duration.map(Duration::from_secs_f64),
            };
            if let Err(e) = self.controls.set_metadata(metadata) {
                log::warn!("cannot show the track in the media panel: {e}");
            }
        }
        let progress = Some(MediaPosition(Duration::from_secs_f64(now.position.max(0.))));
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
