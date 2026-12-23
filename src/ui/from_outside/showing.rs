//! `--show` and `--slow` (spec 8.1): a command the user wants to see brings
//! the window up with the part it is about, and the track it changed in
//! sight. A slow one waits a second, so the eye finds the part, then makes
//! the change; the sliders it moves glide to their values in another second.

use super::{Player, Reply};
use crate::eq::Curve;
use commands::{Command, Preset, Selection, Which};
use gpui_kit::*;
use outside::Call;
use std::time::{Duration, Instant};

/// About a second a step: the lead-in, and the glide of the sliders.
pub(super) const STEP: Duration = Duration::from_secs(1);

/// A slow command under way.
pub(super) struct Slow {
    pub call: Call<Command>,
    pub step: Step,
}

pub(super) enum Step {
    /// The window is up; the change comes at this moment.
    LeadIn(Instant),
    /// The change is made and answered once the sliders are there.
    Glide {
        from: Sliders,
        to: Sliders,
        started: Instant,
        reply: Reply,
    },
}

/// What a command can move that a person sees move: the volume, the balance
/// and the equalizer's sliders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sliders {
    volume: f32,
    balance: f32,
    curve: Curve,
}

impl Sliders {
    /// The way from here to `to` after `part` of it (0 to 1), slow at both
    /// ends as a hand moves.
    pub(super) fn toward(self, to: Sliders, part: f32) -> Sliders {
        let eased = part * part * (3. - 2. * part);
        let at = |from: f32, to: f32| from + (to - from) * eased;
        let mut curve = self.curve;
        curve.preamp = at(self.curve.preamp, to.curve.preamp);
        for (band, level) in curve.bands.iter_mut().enumerate() {
            *level = at(self.curve.bands[band], to.curve.bands[band]);
        }
        Sliders {
            volume: at(self.volume, to.volume),
            balance: at(self.balance, to.balance),
            curve,
        }
    }
}

/// Whether a command is about something the window shows; hiding,
/// minimizing and quitting aren't brought up by `--show`.
pub(super) fn shows(command: &Command) -> bool {
    !matches!(
        command,
        Command::Hide(_) | Command::Minimize | Command::Quit
    )
}

/// Whether a command changes something in sight, so `--slow` has something
/// to show step by step. One that only tells or opens something is done at
/// once.
pub(super) fn slows(command: &Command) -> bool {
    match command {
        Command::Equalizer(curve) => curve.is_some(),
        Command::Preset(preset) => *preset != Preset::List,
        Command::State
        | Command::List(_)
        | Command::Genres
        | Command::Tags { .. }
        | Command::SaveList(_)
        | Command::Reveal(_)
        | Command::FindInfo(_)
        | Command::Settings
        | Command::Show(_)
        | Command::Hide(_)
        | Command::Minimize
        | Command::Quit
        | Command::Update(_) => false,
        _ => true,
    }
}

impl Player {
    pub(super) fn sliders(&self) -> Sliders {
        Sliders {
            volume: self.settings.volume,
            balance: self.settings.balance,
            curve: self.eq.curve,
        }
    }

    /// Move the sliders on the way: nothing is saved, since the command
    /// saved where they end.
    pub(super) fn put_sliders(&mut self, sliders: Sliders, cx: &mut Context<Self>) {
        let now = self.sliders();
        if sliders.volume != now.volume {
            self.set_volume(sliders.volume);
            self.readout = Some((
                crate::format::volume(self.settings.volume),
                Instant::now() + super::super::transport::READOUT_LINGER,
            ));
        }
        if sliders.balance != now.balance {
            self.set_balance(sliders.balance);
            self.readout = Some((
                crate::format::balance(self.settings.balance),
                Instant::now() + super::super::transport::READOUT_LINGER,
            ));
        }
        // The curve goes to the engine with the next redraw.
        self.eq.curve = sliders.curve;
        cx.notify();
    }

    /// Before the command: the part of the window it is about.
    pub(super) fn show_part(
        &mut self,
        command: &Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            Command::Equalizer(_) | Command::Preset(_) if !self.settings.show_equalizer => {
                self.toggle_section(true, window, cx);
            }
            Command::Settings | Command::Set { .. } => self.open_settings(window, cx),
            Command::List(_)
            | Command::Genres
            | Command::Add { .. }
            | Command::Remove(_)
            | Command::Move { .. }
            | Command::Sort(_)
            | Command::Mix
            | Command::Reverse
            | Command::Select(_)
            | Command::Queue { .. }
            | Command::OpenList(_)
            | Command::SaveList(_)
            | Command::DeleteFiles(_)
            | Command::Reveal(_)
            | Command::Tags { .. }
            | Command::SetTags(_)
            | Command::FindInfo(_) => self.show_playlist(window, cx),
            _ => {}
        }
    }

    /// After it: the track it changed in sight in the list.
    pub(super) fn show_change(&mut self, command: &Command) {
        let named: &[Which] = match command {
            Command::Move { tracks, .. }
            | Command::Queue { tracks, .. }
            | Command::Tags { tracks, .. }
            | Command::Select(Selection::Tracks(tracks))
            | Command::FindInfo(tracks)
            | Command::Reveal(tracks) => tracks,
            Command::SetTags(change) => &change.tracks,
            Command::Play(_)
            | Command::Next
            | Command::Previous
            | Command::Sort(_)
            | Command::Mix
            | Command::Reverse => {
                self.reveal_current();
                return;
            }
            _ => return,
        };
        if let Some(&first) = self
            .find_all(named)
            .ok()
            .as_deref()
            .and_then(<[usize]>::first)
        {
            self.reveal(first);
        }
    }
}

#[cfg(test)]
mod tests {
    // Named, since GPUI's glob brings a test attribute of its own.
    use super::{Command, Curve, Preset, Sliders, shows, slows};

    #[test]
    fn sliders_glide_slowly_at_both_ends() {
        let from = Sliders {
            volume: 0.2,
            balance: 0.,
            curve: Curve::FLAT,
        };
        let mut curve = Curve::FLAT;
        curve.preamp = -4.;
        curve.bands[3] = 8.;
        let to = Sliders {
            volume: 0.6,
            balance: -1.,
            curve,
        };
        assert_eq!(from.toward(to, 0.), from);
        assert_eq!(from.toward(to, 1.), to);
        let middle = from.toward(to, 0.5);
        assert!((middle.volume - 0.4).abs() < 1e-6);
        assert!((middle.curve.bands[3] - 4.).abs() < 1e-6);
        let early = from.toward(to, 0.1);
        assert!(
            early.volume - 0.2 < 0.04 * 0.5,
            "the first tenth of the time covers less than a tenth of the way"
        );
    }

    #[test]
    fn only_a_change_in_sight_is_slowed() {
        assert!(slows(&Command::Next));
        assert!(slows(&Command::Equalizer(Some(commands::Curve::On(true)))));
        assert!(!slows(&Command::Equalizer(None)));
        assert!(slows(&Command::Preset(Preset::Reset)));
        assert!(!slows(&Command::Preset(Preset::List)));
        assert!(!slows(&Command::State));
        assert!(shows(&Command::Next));
        assert!(!shows(&Command::Quit));
    }
}
