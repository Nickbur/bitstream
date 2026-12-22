//! Playback from outside: play, pause, stop, next, previous, seek, volume,
//! balance, shuffle and repeat, and what "state" tells.

use super::{Reply, Until};
use crate::audio::Status;
use crate::format;
use crate::ui::{Link, Player};
use commands::{Repeat, Seek, Volume};
use gpui_kit::*;
use serde_json::{Map, Value, json};

impl Player {
    /// "play" with no track: unlike the button it leaves a playing track
    /// alone, since a caller can't see that it plays already.
    pub(super) fn go_on(&mut self, cx: &mut Context<Self>) -> Result<Reply, String> {
        match self.engine.status() {
            Status::Playing => Ok(Reply::Now(Value::Object(self.playing()))),
            Status::Paused => {
                self.play(cx);
                Ok(Reply::When(Until::Status(Status::Playing)))
            }
            Status::Stopped => {
                self.need_tracks()?;
                self.play(cx);
                Ok(Reply::When(Until::Opened))
            }
        }
    }

    /// "pause" never resumes, unlike the button.
    pub(super) fn pause_as_told(&mut self, cx: &mut Context<Self>) -> Result<Reply, String> {
        match self.engine.status() {
            Status::Playing => {
                self.pause(cx);
                Ok(Reply::When(Until::Status(Status::Paused)))
            }
            Status::Paused => Ok(Reply::Now(Value::Object(self.playing()))),
            Status::Stopped => Err("Nothing plays.".into()),
        }
    }

    pub(super) fn previous_as_told(&mut self, cx: &mut Context<Self>) -> Result<Reply, String> {
        self.need_tracks()?;
        let before = self.loading.take();
        self.previous(cx);
        if self.loading.is_none() {
            self.loading = before;
            return Err("No track played before this one.".into());
        }
        Ok(Reply::When(Until::Opened))
    }

    pub(super) fn seek_as_told(
        &mut self,
        seek: Seek,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        if let Some(hint) = self.seek_hint() {
            return Err(format!("{hint}."));
        }
        let length = self.current_duration().unwrap_or_default();
        let target = match seek {
            Seek::To(secs) if secs > length => {
                return Err(format!("The track is {} long.", format::duration(length)));
            }
            Seek::To(secs) => secs,
            Seek::By(secs) => (self.position() + secs).clamp(0., length),
        };
        self.seek_to((target / length) as f32, cx);
        Ok(Reply::Now(Value::Object(self.playing())))
    }

    pub(super) fn volume_as_told(&mut self, volume: Volume, cx: &mut Context<Self>) -> Reply {
        let percent = match volume {
            Volume::To(percent) => f32::from(percent),
            Volume::By(step) => self.settings.volume * 100. + f32::from(step),
        };
        self.volume_to(percent / 100., cx);
        Reply::Now(json!({ "volume": self.volume_percent() }))
    }

    pub(super) fn shuffle_as_told(&mut self, on: bool, cx: &mut Context<Self>) -> Reply {
        if on != self.settings.shuffle {
            self.toggle_shuffle(cx);
        }
        Reply::Now(json!({ "shuffle": self.settings.shuffle }))
    }

    pub(super) fn repeat_as_told(&mut self, repeat: Repeat, cx: &mut Context<Self>) -> Reply {
        self.set_repeat(
            match repeat {
                Repeat::Off => crate::playlist::Repeat::Off,
                Repeat::All => crate::playlist::Repeat::All,
                Repeat::One => crate::playlist::Repeat::One,
            },
            cx,
        );
        Reply::Now(json!({ "repeat": self.repeat_word() }))
    }

    /// Whether it plays, what, and where in it.
    pub(super) fn playing(&self) -> Map<String, Value> {
        let state = match (&self.link, self.engine.status()) {
            (Some(Link::Connecting), _) => "connecting",
            (Some(Link::Reconnecting), _) => "reconnecting",
            (None, Status::Playing) => "playing",
            (None, Status::Paused) => "paused",
            (None, Status::Stopped) => "stopped",
        };
        let mut told = Map::new();
        told.insert("state".into(), state.into());
        if let Some(track) = &self.track {
            told.insert("time".into(), format::duration(self.position()).into());
            let index = self.playlist.index_of(track.id);
            let entry = index.and_then(|index| self.playlist.get(index));
            let mut about = match entry {
                Some(entry) => self.about_track(index, entry),
                // Taken out of the list while it plays.
                None => {
                    let gone =
                        crate::playlist::Entry::new(track.location.clone(), track.meta.clone());
                    let mut about = self.about_track(None, &gone);
                    about.insert("id".into(), format!("t{}", track.id).into());
                    about
                }
            };
            if let Some(on_air) = &self.stream_title {
                about.insert("on-air".into(), on_air.as_str().into());
            }
            told.insert("track".into(), about.into());
        }
        if let Some(error) = &self.error {
            told.insert("error".into(), error.as_str().into());
        }
        told
    }

    /// Everything "state" tells.
    pub(super) fn state(&self) -> Value {
        let mut told = self.playing();
        let totals = self.playlist.totals(false);
        let more = json!({
            "volume": self.volume_percent(),
            "balance": self.balance_words(),
            "shuffle": self.settings.shuffle,
            "repeat": self.repeat_word(),
            "equalizer": {
                "on": self.eq.on,
                "auto": self.eq.auto,
                "preset": self.eq.active,
            },
            "output": self.settings.output_device.as_deref().unwrap_or("the system's default"),
            "playlist": {
                "tracks": totals.count,
                "length": format::duration(totals.seconds),
                "selected": self.playlist.selected_count(),
            },
            "window": {
                "shown": !self.out_of_sight,
                "playlist": self.settings.show_playlist,
                "equalizer": self.settings.show_equalizer,
            },
        });
        if let Value::Object(more) = more {
            told.extend(more);
        }
        Value::Object(told)
    }

    fn volume_percent(&self) -> u8 {
        (self.settings.volume * 100.).round() as u8
    }

    pub(super) fn balance_words(&self) -> String {
        let percent = (self.settings.balance.abs() * 100.).round();
        if percent == 0. {
            "center".into()
        } else if self.settings.balance < 0. {
            format!("left {percent}")
        } else {
            format!("right {percent}")
        }
    }

    fn repeat_word(&self) -> &'static str {
        match self.settings.repeat {
            crate::playlist::Repeat::Off => "off",
            crate::playlist::Repeat::All => "all",
            crate::playlist::Repeat::One => "one",
        }
    }
}
