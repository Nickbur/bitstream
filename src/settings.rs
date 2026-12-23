//! The player's settings, kept as `settings.json` in the data folder.
//!
//! A missing or unreadable file means the defaults: a settings file must never
//! keep the player from starting. An unreadable one is kept aside. Every field has a default, so a file written
//! by an older version, or one a person edited by hand, still loads; values
//! out of range are brought back into range.

use crate::playlist::Repeat;
use crate::vis::VisSettings;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The window scales (spec 2, BS4, BS32), in percent. Nothing goes below 75:
/// the text would be smaller than 8 px.
pub const SCALES: [u16; 6] = [75, 85, 100, 125, 150, 200];
/// The scale of a new settings file and of Ctrl+0 (spec 2, BS35): below
/// 100% the segments and text don't sit on whole pixels and look distorted,
/// so 85% stopped being the default. A file that has a scale keeps it.
pub const DEFAULT_SCALE: u16 = 100;

/// ReplayGain (spec 9): the engine reads the tags, the setting picks which.
pub use crate::audio::ReplayGain;

/// When the track-change card shows (spec 2, BS46).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackCard {
    /// On every track change, with the player open, hidden or minimized.
    #[default]
    Always,
    /// Only while the player is hidden or minimized.
    WhenHidden,
    Off,
}

impl TrackCard {
    pub const ALL: [TrackCard; 3] = [TrackCard::Always, TrackCard::WhenHidden, TrackCard::Off];

    pub fn label(self) -> &'static str {
        match self {
            TrackCard::Always => "Always",
            TrackCard::WhenHidden => "When the player is hidden",
            TrackCard::Off => "Off",
        }
    }

    /// The choice a label names; an unknown label is the default.
    pub fn from_label(label: &str) -> TrackCard {
        TrackCard::ALL
            .into_iter()
            .find(|choice| choice.label() == label)
            .unwrap_or_default()
    }

    /// Whether a track that changed gets a card, the player being out of
    /// sight (hidden or minimized) or not. A card that is up closes early
    /// by the same rule when the player comes up: only in the hidden-only
    /// mode.
    pub fn shows(self, out_of_sight: bool) -> bool {
        match self {
            TrackCard::Always => true,
            TrackCard::WhenHidden => out_of_sight,
            TrackCard::Off => false,
        }
    }
}

/// A saved choice: the name, or the old on/off switch that was saved before
/// the card had three choices.
impl<'de> Deserialize<'de> for TrackCard {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<TrackCard, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Named {
            Always,
            WhenHidden,
            Off,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Switch(bool),
            Named(Named),
        }
        Ok(match Saved::deserialize(deserializer)? {
            Saved::Switch(true) | Saved::Named(Named::Always) => TrackCard::Always,
            Saved::Switch(false) | Saved::Named(Named::Off) => TrackCard::Off,
            Saved::Named(Named::WhenHidden) => TrackCard::WhenHidden,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Title bar menu, Always on top. Off by default (spec BS7).
    pub always_on_top: bool,
    /// Settings, About: check GitHub for a newer version at launch. Off until
    /// the user turns it on, as in Cronch: it is the only request that goes
    /// online.
    pub update_check: bool,
    /// The window scale in percent, one of [`SCALES`].
    pub scale: u16,
    /// General: the card near the tray when the track changes (spec 2, BS9,
    /// BS46).
    pub track_card: TrackCard,
    /// General: the tray icon shows the spectrum while music plays, the
    /// window open or not (BS22, BS47).
    pub tray_animation: bool,
    /// Playback: the output device by its cpal id; none follows the system
    /// default (spec 9).
    pub output_device: Option<String>,
    /// Playback, Windows only: WASAPI exclusive mode (spec 9), the device
    /// opened without the system mixer while Bitstream plays.
    pub exclusive_mode: bool,
    /// Playback: which loudness tag evens out the volume (spec 9).
    pub replay_gain: ReplayGain,
    /// Playback: the next launch opens the last track where it was, paused.
    pub resume: bool,
    /// The window's top-left corner on the screen, in logical pixels; none
    /// until the window has been moved (spec 2).
    pub window_position: Option<(f32, f32)>,
    /// The monitor it is on.
    pub window_monitor: Option<u64>,
    /// Keyboard: the global hotkeys the user set (spec 7, BS29).
    pub hotkeys: crate::hotkeys::Bindings,
    /// The player's own volume, 0..1, apart from the system's (spec 3).
    pub volume: f32,
    /// -1 (left) to 1 (right).
    pub balance: f32,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// The clock shows the time left instead of the time played.
    pub time_remaining: bool,
    pub vis: VisSettings,
    /// The equalizer and playlist sections are shown (spec 2). A first
    /// launch shows the playlist, so its empty state says how to add music,
    /// and hides the equalizer (G10).
    pub show_equalizer: bool,
    pub show_playlist: bool,
    /// The playlist section's height in design units, stretched by its
    /// bottom edge or the window's top edge (spec 2).
    pub playlist_height: f32,
    /// Settings, General: the guide AI agents read is in their folders
    /// (spec 8.1, BS64).
    pub tell_ai_agents: bool,
    /// The version that last wrote the guide, so it is written once a
    /// version.
    pub skill_version: Option<String>,
}

/// The playlist section's height when first shown, and the lowest it goes:
/// the bottom bar and four rows.
pub const PLAYLIST_HEIGHT: f32 = 240.;
pub const PLAYLIST_MIN_HEIGHT: f32 = 120.;
/// The highest it goes, far past any screen; the screen itself stops the
/// stretch first.
pub const PLAYLIST_MAX_HEIGHT: f32 = 4000.;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            always_on_top: false,
            update_check: false,
            scale: DEFAULT_SCALE,
            track_card: TrackCard::Always,
            tray_animation: true,
            output_device: None,
            exclusive_mode: false,
            replay_gain: ReplayGain::Track,
            resume: true,
            window_position: None,
            window_monitor: None,
            hotkeys: crate::hotkeys::Bindings::default(),
            volume: 0.8,
            balance: 0.,
            shuffle: false,
            repeat: Repeat::Off,
            time_remaining: false,
            vis: VisSettings::default(),
            show_equalizer: false,
            show_playlist: true,
            playlist_height: PLAYLIST_HEIGHT,
            tell_ai_agents: true,
            skill_version: None,
        }
    }
}

/// A playlist height inside its range; a value that isn't a number is the
/// first height.
pub fn playlist_height(height: f32) -> f32 {
    if height.is_finite() {
        height.clamp(PLAYLIST_MIN_HEIGHT, PLAYLIST_MAX_HEIGHT)
    } else {
        PLAYLIST_HEIGHT
    }
}

/// The next scale up or down from `current`, staying within [`SCALES`].
pub fn step_scale(current: u16, up: bool) -> u16 {
    let index = SCALES
        .iter()
        .position(|&s| s == current)
        .or_else(|| SCALES.iter().position(|&s| s == DEFAULT_SCALE))
        .unwrap_or(0);
    let next = if up {
        (index + 1).min(SCALES.len() - 1)
    } else {
        index.saturating_sub(1)
    };
    SCALES[next]
}

impl Settings {
    /// The settings in `path`, or the defaults when there are none yet or the
    /// file can't be read.
    pub fn load(path: &Path) -> Settings {
        crate::config::read_data(path, |text| serde_json::from_str::<Settings>(text))
            .map_or_else(Settings::default, Settings::sanitized)
    }

    /// The settings with every value inside its range.
    fn sanitized(mut self) -> Settings {
        if !SCALES.contains(&self.scale) {
            self.scale = DEFAULT_SCALE;
        }
        let finite_or = |value: f32, default: f32| {
            if value.is_finite() { value } else { default }
        };
        self.volume = finite_or(self.volume, 0.8).clamp(0., 1.);
        self.balance = finite_or(self.balance, 0.).clamp(-1., 1.);
        self.playlist_height = playlist_height(self.playlist_height);
        self.vis = self.vis.sanitized();
        self.window_position = self
            .window_position
            .filter(|(x, y)| x.is_finite() && y.is_finite());
        self.output_device = self.output_device.filter(|id| !id.is_empty());
        self.hotkeys.drop_plain();
        self
    }

    /// Write the settings so a crash mid-write leaves the previous file
    /// whole.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self).context("serialize settings")?;
        crate::config::write_atomic(path, &text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir()
                .join(format!("bitstream-settings-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_first_launch_has_the_defaults() {
        let dir = TempDir::new("missing");
        let settings = Settings::load(&dir.0.join("settings.json"));
        assert_eq!(settings, Settings::default());
        assert!(!settings.always_on_top, "spec BS7");
        assert!(!settings.update_check, "updates are opt-in");
        assert_eq!(settings.scale, 100, "BS35: 100% for a new settings file");
        assert_eq!(settings.repeat, Repeat::Off);
        assert_eq!(
            settings.track_card,
            TrackCard::Always,
            "BS46: always by default"
        );
        assert!(settings.tray_animation, "BS22: on by default");
        assert_eq!(settings.output_device, None, "the system default");
        assert!(!settings.exclusive_mode, "spec 9: off by default");
        assert_eq!(settings.replay_gain, ReplayGain::Track, "spec 9");
        assert!(settings.resume);
        assert_eq!(settings.window_position, None);
        assert_eq!(settings.hotkeys, crate::hotkeys::Bindings::default());
        // BS35: the spectrum in the fire style, bars falling at "faster".
        assert_eq!(settings.vis.mode, crate::vis::Mode::Spectrum);
        assert_eq!(settings.vis.style, crate::vis::Style::Fire);
        assert_eq!(settings.vis.bar_falloff, 3);
    }

    #[test]
    fn a_settings_file_keeps_its_own_visualization() {
        let dir = TempDir::new("vis");
        let path = dir.0.join("settings.json");
        std::fs::write(&path, r#"{"vis": {"style": "Normal", "bar_falloff": 0}}"#).unwrap();
        let vis = Settings::load(&path).vis;
        assert_eq!(vis.style, crate::vis::Style::Normal);
        assert_eq!(vis.bar_falloff, 0);
    }

    #[test]
    fn hotkeys_set_in_settings_come_back() {
        use crate::hotkeys::Action;
        use global_hotkey::hotkey::{Code, HotKey, Modifiers};
        let dir = TempDir::new("hotkeys");
        let path = dir.0.join("settings.json");
        let mut settings = Settings::default();
        settings.hotkeys.set(
            Action::VolumeUp,
            Some(HotKey::new(
                Some(Modifiers::CONTROL | Modifiers::ALT),
                Code::ArrowUp,
            )),
        );
        settings.hotkeys.set(Action::Previous, None);
        settings.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.hotkeys, settings.hotkeys);
        assert_eq!(
            loaded.hotkeys.get(Action::Previous),
            None,
            "cleared stays cleared"
        );
    }

    #[test]
    fn a_hand_written_hotkey_without_ctrl_alt_or_win_is_dropped() {
        use crate::hotkeys::Action;
        let dir = TempDir::new("plain-hotkey");
        let path = dir.0.join("settings.json");
        std::fs::write(
            &path,
            r#"{"hotkeys": {"next": "KeyN", "stop": "shift+KeyS", "previous": "control+KeyB"}}"#,
        )
        .unwrap();
        let hotkeys = Settings::load(&path).hotkeys;
        assert_eq!(hotkeys.get(Action::Next), None, "spec 7");
        assert_eq!(hotkeys.get(Action::Stop), None, "Shift alone is not enough");
        assert!(hotkeys.get(Action::Previous).is_some());
    }

    #[test]
    fn a_damaged_file_is_kept_when_the_defaults_are_saved() {
        let dir = TempDir::new("damaged");
        let path = dir.0.join("settings.json");
        let broken = r#"{"volume": 0.3, "scale": -1}"#;
        std::fs::write(&path, broken).unwrap();
        Settings::load(&path).save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.0.join("settings.json.damaged")).unwrap(),
            broken
        );
        assert!(!dir.0.join("settings.json.tmp").exists());
    }

    #[test]
    fn the_old_card_switch_becomes_always_or_off() {
        let dir = TempDir::new("card-switch");
        let path = dir.0.join("settings.json");
        for (saved, expected) in [
            ("true", TrackCard::Always),
            ("false", TrackCard::Off),
            ("\"always\"", TrackCard::Always),
            ("\"when_hidden\"", TrackCard::WhenHidden),
            ("\"off\"", TrackCard::Off),
        ] {
            std::fs::write(&path, format!(r#"{{"track_card": {saved}}}"#)).unwrap();
            assert_eq!(Settings::load(&path).track_card, expected, "{saved}");
        }
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(Settings::load(&path).track_card, TrackCard::Always);
    }

    #[test]
    fn the_card_shows_by_its_mode_with_the_player_open_or_out_of_sight() {
        for (mode, open, hidden) in [
            (TrackCard::Always, true, true),
            (TrackCard::WhenHidden, false, true),
            (TrackCard::Off, false, false),
        ] {
            assert_eq!(mode.shows(false), open, "{mode:?} with the player open");
            assert_eq!(mode.shows(true), hidden, "{mode:?} out of sight");
        }
        assert_eq!(
            TrackCard::from_label("When the player is hidden"),
            TrackCard::WhenHidden
        );
        assert_eq!(TrackCard::from_label("nonsense"), TrackCard::Always);
    }

    #[test]
    fn the_settings_window_choices_come_back() {
        let dir = TempDir::new("settings-window");
        let path = dir.0.join("settings.json");
        let settings = Settings {
            track_card: TrackCard::WhenHidden,
            tray_animation: false,
            output_device: Some("wasapi:{0.0.0.00000000}.{5f2c}".into()),
            exclusive_mode: true,
            replay_gain: ReplayGain::Album,
            resume: false,
            window_position: Some((-1720., 312.5)),
            window_monitor: Some(u64::MAX),
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
    }

    #[test]
    fn an_empty_device_id_means_the_system_default() {
        let dir = TempDir::new("device");
        let path = dir.0.join("settings.json");
        std::fs::write(
            &path,
            r#"{"window_position": [12, 4], "output_device": ""}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.output_device, None);
        assert_eq!(settings.window_position, Some((12., 4.)));
        let off_the_map = Settings {
            window_position: Some((f32::NAN, 4.)),
            ..Settings::default()
        };
        assert_eq!(off_the_map.sanitized().window_position, None);
    }

    #[test]
    fn saved_settings_come_back() {
        let dir = TempDir::new("round-trip");
        let path = dir.0.join("settings.json");
        let settings = Settings {
            always_on_top: true,
            update_check: true,
            scale: 150,
            volume: 0.35,
            balance: -0.5,
            shuffle: true,
            repeat: Repeat::One,
            time_remaining: true,
            show_playlist: false,
            show_equalizer: true,
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        assert!(
            !path.with_extension("json.tmp").exists(),
            "the temporary file is renamed into place"
        );
    }

    #[test]
    fn a_broken_file_falls_back_to_the_defaults() {
        let dir = TempDir::new("broken");
        let path = dir.0.join("settings.json");
        std::fs::write(&path, "{ always_on_top: yes").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn missing_and_unknown_fields_are_tolerated() {
        let dir = TempDir::new("partial");
        let path = dir.0.join("settings.json");
        std::fs::write(&path, r#"{"always_on_top": true, "skin": "classic"}"#).unwrap();
        let settings = Settings::load(&path);
        assert!(settings.always_on_top);
        assert_eq!(settings.volume, 0.8);
    }

    #[test]
    fn values_out_of_range_are_brought_back() {
        let dir = TempDir::new("range");
        let path = dir.0.join("settings.json");
        std::fs::write(
            &path,
            r#"{"scale": 175, "volume": 3.5, "balance": -9, "playlist_height": 12}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.scale, DEFAULT_SCALE);
        assert_eq!(settings.volume, 1.);
        assert_eq!(settings.balance, -1.);
        assert_eq!(settings.playlist_height, PLAYLIST_MIN_HEIGHT);
    }

    #[test]
    fn a_first_launch_shows_the_playlist_but_not_the_equalizer() {
        let first = Settings::default();
        assert!(first.show_playlist, "its empty state says how to add music");
        assert!(!first.show_equalizer);
    }

    #[test]
    fn the_playlist_height_stays_in_its_range() {
        assert_eq!(Settings::default().playlist_height, 240.);
        assert_eq!(playlist_height(500.), 500.);
        assert_eq!(playlist_height(-3.), PLAYLIST_MIN_HEIGHT);
        assert_eq!(playlist_height(1e9), PLAYLIST_MAX_HEIGHT);
        assert_eq!(playlist_height(f32::NAN), PLAYLIST_HEIGHT);
    }

    #[test]
    fn the_scale_steps_through_its_six_sizes() {
        assert_eq!(SCALES, [75, 85, 100, 125, 150, 200]);
        assert_eq!(step_scale(75, true), 85);
        assert_eq!(step_scale(85, true), 100);
        assert_eq!(step_scale(100, true), 125);
        assert_eq!(step_scale(150, true), 200);
        assert_eq!(step_scale(200, true), 200, "stays at the largest");
        assert_eq!(step_scale(100, false), 85);
        assert_eq!(step_scale(85, false), 75);
        assert_eq!(step_scale(75, false), 75, "stays at the smallest");
        assert_eq!(
            step_scale(175, true),
            125,
            "an odd value steps from the default"
        );
    }

    #[test]
    fn a_settings_file_keeps_its_scale_and_a_new_one_starts_at_100() {
        let dir = TempDir::new("scale");
        let path = dir.0.join("settings.json");
        std::fs::write(&path, r#"{"scale": 85}"#).unwrap();
        assert_eq!(Settings::load(&path).scale, 85);
        std::fs::write(&path, r#"{"scale": 75}"#).unwrap();
        assert_eq!(Settings::load(&path).scale, 75);
        assert_eq!(Settings::load(&dir.0.join("none.json")).scale, 100);
    }
}
