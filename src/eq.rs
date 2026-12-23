//! The equalizer's logic (spec 5): ten bands at the Winamp frequencies and a
//! preamp, -12 to +12 dB each; the built-in presets and the user's own; AUTO,
//! which remembers the preset chosen for a track and applies it the next time
//! the track plays; and the curve the section's graph draws. Kept as
//! `equalizer.json` in the data folder. The sound follows the curve in
//! `audio::equalizer`.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// The bands' centre frequencies (spec 5).
pub const BANDS: [f32; 10] = [
    60., 170., 310., 600., 1000., 3000., 6000., 12_000., 14_000., 16_000.,
];
pub const MIN_DB: f32 = -12.;
pub const MAX_DB: f32 = 12.;
/// Sliders move in half-decibel steps, so 0 is easy to hit and values read
/// cleanly.
pub const STEP_DB: f32 = 0.5;

/// One of the eleven sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Preamp,
    Band(usize),
}

/// A value on the half-decibel grid, inside the range.
pub fn snap(db: f32) -> f32 {
    if !db.is_finite() {
        return 0.;
    }
    (db.clamp(MIN_DB, MAX_DB) / STEP_DB).round() * STEP_DB
}

/// The value of a slider whose pointer is at `fraction` of its height from
/// the top: +12 dB at the top, -12 at the bottom.
pub fn db_at(fraction: f32) -> f32 {
    snap(MAX_DB - fraction.clamp(0., 1.) * (MAX_DB - MIN_DB))
}

/// Where a value sits on a slider, as a fraction of its height from the top.
pub fn fraction_of(db: f32) -> f32 {
    ((MAX_DB - db) / (MAX_DB - MIN_DB)).clamp(0., 1.)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    pub preamp: f32,
    pub bands: [f32; 10],
}

impl Curve {
    pub const FLAT: Curve = Curve {
        preamp: 0.,
        bands: [0.; 10],
    };

    const fn new(preamp: f32, bands: [f32; 10]) -> Curve {
        Curve { preamp, bands }
    }

    pub fn get(&self, slider: Slider) -> f32 {
        match slider {
            Slider::Preamp => self.preamp,
            Slider::Band(band) => self.bands.get(band).copied().unwrap_or(0.),
        }
    }

    pub fn set(&mut self, slider: Slider, db: f32) {
        match slider {
            Slider::Preamp => self.preamp = snap(db),
            Slider::Band(band) => {
                if let Some(value) = self.bands.get_mut(band) {
                    *value = snap(db);
                }
            }
        }
    }

    /// Every value on the grid and in range.
    fn sanitized(mut self) -> Curve {
        self.preamp = snap(self.preamp);
        for band in &mut self.bands {
            *band = snap(*band);
        }
        self
    }
}

/// The built-in presets (spec 5): familiar names, values of our own, to be
/// tuned by ear with the owner (spec 16).
pub const BUILT_IN: [(&str, Curve); 8] = [
    (
        "Rock",
        Curve::new(-2., [4.5, 3., -1.5, -3., -1.5, 1.5, 3.5, 4.5, 4.5, 4.5]),
    ),
    (
        "Pop",
        Curve::new(-1., [-1., 1.5, 3.5, 4., 2.5, 0., -1., -1., -1., -1.5]),
    ),
    (
        "Classical",
        Curve::new(0., [0., 0., 0., 0., 0., -0.5, -2.5, -3.5, -3.5, -4.5]),
    ),
    (
        "Bass",
        Curve::new(-3., [6., 5., 3., 1., 0., 0., 0., 0., 0., 0.]),
    ),
    (
        "Treble",
        Curve::new(-3., [0., 0., 0., 0., 0., 1.5, 3.5, 5., 5.5, 6.]),
    ),
    (
        "Vocal",
        Curve::new(-1., [-2.5, -2., -0.5, 1.5, 3.5, 3.5, 2., 0.5, 0., -1.]),
    ),
    (
        "Headphones",
        Curve::new(-2., [3., 2., 0., -1., -0.5, 1., 2.5, 3., 3., 2.5]),
    ),
    (
        "Laptop speakers",
        Curve::new(0., [-4., -2., 1., 2.5, 1.5, 1.5, 2., 3., 3.5, 3.5]),
    ),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub curve: Curve,
}

/// Why a preset name can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    /// It names a built-in preset.
    BuiltIn,
    /// Another own preset has it.
    Taken,
}

impl NameError {
    /// The words the name field shows.
    pub fn reason(self) -> &'static str {
        match self {
            NameError::Empty => "Type a name for the preset",
            NameError::BuiltIn => "A built-in preset has this name",
            NameError::Taken => "Another preset has this name",
        }
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub fn is_built_in(name: &str) -> bool {
    BUILT_IN
        .iter()
        .any(|(built_in, _)| same_name(built_in, name))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Equalizer {
    pub on: bool,
    pub auto: bool,
    pub curve: Curve,
    /// The preset last loaded, while the curve is still that preset.
    pub active: Option<String>,
    /// The user's own presets, in the order they were saved.
    pub presets: Vec<Preset>,
    /// AUTO: the preset chosen for each track, by the track's key.
    pub assigned: BTreeMap<String, String>,
}

impl Default for Equalizer {
    fn default() -> Self {
        Equalizer {
            // On with a flat curve changes nothing, and a slider moved
            // later is heard at once.
            on: true,
            auto: false,
            curve: Curve::FLAT,
            active: None,
            presets: Vec::new(),
            assigned: BTreeMap::new(),
        }
    }
}

impl Equalizer {
    /// The equalizer in `path`, or the defaults when there is none yet or the
    /// file can't be read.
    pub fn load(path: &Path) -> Equalizer {
        let Some(mut eq) =
            crate::config::read_data(path, |text| serde_json::from_str::<Equalizer>(text))
        else {
            return Equalizer::default();
        };
        eq.curve = eq.curve.sanitized();
        for preset in &mut eq.presets {
            preset.curve = preset.curve.sanitized();
        }
        eq
    }

    /// Write it through a temporary file, as the settings are.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self).context("serialize the equalizer")?;
        crate::config::write_atomic(path, &text)
    }

    /// A preset's curve, built-in or own.
    pub fn preset(&self, name: &str) -> Option<Curve> {
        BUILT_IN
            .iter()
            .find(|(built_in, _)| *built_in == name)
            .map(|(_, curve)| *curve)
            .or_else(|| {
                self.presets
                    .iter()
                    .find(|preset| preset.name == name)
                    .map(|preset| preset.curve)
            })
    }

    /// Load a preset. With AUTO on, the track playing (`track`, its key)
    /// gets it from now on (spec 5).
    pub fn apply_preset(&mut self, name: &str, track: Option<&str>) -> bool {
        let Some(curve) = self.preset(name) else {
            return false;
        };
        self.curve = curve;
        self.active = Some(name.to_string());
        if self.auto
            && let Some(track) = track
        {
            self.assigned.insert(track.to_string(), name.to_string());
        }
        true
    }

    /// A track starts: with AUTO on, its preset comes back. True when one
    /// did.
    pub fn track_started(&mut self, track: &str) -> bool {
        if !self.auto {
            return false;
        }
        let Some(name) = self.assigned.get(track).cloned() else {
            return false;
        };
        let Some(curve) = self.preset(&name) else {
            return false;
        };
        self.curve = curve;
        self.active = Some(name);
        true
    }

    /// A slider moved by hand: the curve is no longer the preset.
    pub fn set_slider(&mut self, slider: Slider, db: f32) {
        self.curve.set(slider, db);
        if self.active.as_deref().and_then(|name| self.preset(name)) != Some(self.curve) {
            self.active = None;
        }
    }

    /// Reset the curve to zero. With AUTO on, the track playing forgets its
    /// preset.
    pub fn reset(&mut self, track: Option<&str>) {
        self.curve = Curve::FLAT;
        self.active = None;
        if self.auto
            && let Some(track) = track
        {
            self.assigned.remove(track);
        }
    }

    /// A trimmed name an own preset may take; `keep` is the own preset being
    /// renamed, which may keep its name.
    fn check_name(&self, name: &str, keep: Option<&str>) -> Result<String, NameError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(NameError::Empty);
        }
        if is_built_in(name) {
            return Err(NameError::BuiltIn);
        }
        let taken = self.presets.iter().any(|preset| {
            same_name(&preset.name, name) && keep.is_none_or(|keep| preset.name != keep)
        });
        if taken && keep.is_some() {
            return Err(NameError::Taken);
        }
        Ok(name.to_string())
    }

    /// Save the curve as an own preset; one of the same name is replaced.
    pub fn save_preset(&mut self, name: &str) -> Result<(), NameError> {
        let name = self.check_name(name, None)?;
        let curve = self.curve;
        match self
            .presets
            .iter_mut()
            .find(|preset| same_name(&preset.name, &name))
        {
            Some(preset) => {
                preset.curve = curve;
                let old = std::mem::replace(&mut preset.name, name.clone());
                self.follow_rename(&old, &name);
            }
            None => self.presets.push(Preset {
                name: name.clone(),
                curve,
            }),
        }
        self.active = Some(name);
        Ok(())
    }

    /// Rename an own preset; the tracks AUTO gave it keep it.
    pub fn rename_preset(&mut self, old: &str, new: &str) -> Result<(), NameError> {
        let new = self.check_name(new, Some(old))?;
        let Some(preset) = self.presets.iter_mut().find(|preset| preset.name == old) else {
            return Ok(());
        };
        preset.name = new.clone();
        self.follow_rename(old, &new);
        Ok(())
    }

    /// What named a preset by its old spelling names it by the new one: AUTO
    /// matches names exactly.
    fn follow_rename(&mut self, old: &str, new: &str) {
        for name in self.assigned.values_mut().filter(|name| *name == old) {
            *name = new.to_string();
        }
        if self.active.as_deref() == Some(old) {
            self.active = Some(new.to_string());
        }
    }

    /// Delete an own preset; the tracks AUTO gave it forget it.
    pub fn delete_preset(&mut self, name: &str) {
        self.presets.retain(|preset| preset.name != name);
        self.assigned.retain(|_, assigned| assigned != name);
        if self.active.as_deref() == Some(name) {
            self.active = None;
        }
    }
}

/// The curve the section's graph draws: `points` values in dB across its
/// width, through each band's value with the bands evenly spaced, smooth in
/// between (Catmull-Rom), inside the range.
pub fn graph(curve: &Curve, points: usize) -> Vec<f32> {
    let bands = &curve.bands;
    let last = bands.len() - 1;
    let at = |i: isize| bands[i.clamp(0, last as isize) as usize];
    (0..points)
        .map(|p| {
            let x = if points > 1 {
                p as f32 / (points - 1) as f32 * last as f32
            } else {
                0.
            };
            let i = (x.floor() as isize).min(last as isize - 1);
            let t = x - i as f32;
            let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
            let value = 0.5
                * (2. * p1
                    + (p2 - p0) * t
                    + (2. * p0 - 5. * p1 + 4. * p2 - p3) * t * t
                    + (3. * p1 - p0 - 3. * p2 + p3) * t * t * t);
            value.clamp(MIN_DB, MAX_DB)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRACK: &str = "D:/Music/Okean Elzy/03 Obijmy.mp3";

    #[test]
    fn values_snap_to_half_decibels_inside_the_range() {
        assert_eq!(snap(3.26), 3.5);
        assert_eq!(snap(-0.2), 0.);
        assert_eq!(snap(20.), 12.);
        assert_eq!(snap(f32::NAN), 0.);
        assert_eq!(db_at(0.), 12.);
        assert_eq!(db_at(0.5), 0.);
        assert_eq!(db_at(1.), -12.);
        assert_eq!(db_at(1.7), -12.);
        assert_eq!(fraction_of(6.), 0.25);
        assert_eq!(fraction_of(db_at(0.75)), 0.75);
    }

    #[test]
    fn a_slider_sets_its_own_value() {
        let mut curve = Curve::FLAT;
        curve.set(Slider::Band(2), 4.4);
        curve.set(Slider::Preamp, -3.);
        curve.set(Slider::Band(42), 5.);
        assert_eq!(curve.get(Slider::Band(2)), 4.5);
        assert_eq!(curve.get(Slider::Preamp), -3.);
        assert_eq!(curve.get(Slider::Band(42)), 0.);
        assert_eq!(curve.bands.iter().filter(|&&b| b != 0.).count(), 1);
    }

    #[test]
    fn built_in_presets_sit_on_the_grid_and_in_range() {
        assert_eq!(BUILT_IN.len(), 8);
        for (name, curve) in BUILT_IN {
            assert_eq!(curve.sanitized(), curve, "{name}");
            assert!(curve != Curve::FLAT, "{name}");
        }
        assert!(is_built_in("rock"), "names compare without case");
        assert!(!is_built_in("Late night"));
    }

    #[test]
    fn loading_a_preset_sets_the_curve_and_a_hand_moved_slider_leaves_it() {
        let mut eq = Equalizer::default();
        assert!(eq.apply_preset("Bass", None));
        assert_eq!(eq.curve, BUILT_IN[3].1);
        assert_eq!(eq.active.as_deref(), Some("Bass"));
        eq.set_slider(Slider::Band(0), 6.);
        assert_eq!(
            eq.active.as_deref(),
            Some("Bass"),
            "the same value keeps it"
        );
        eq.set_slider(Slider::Band(0), 2.);
        assert_eq!(eq.active, None);
        assert!(!eq.apply_preset("No such preset", None));
        eq.reset(None);
        assert_eq!(eq.curve, Curve::FLAT);
    }

    #[test]
    fn own_presets_save_rename_and_delete() {
        let mut eq = Equalizer::default();
        eq.curve.set(Slider::Band(5), 3.);
        assert_eq!(eq.save_preset("  "), Err(NameError::Empty));
        assert_eq!(eq.save_preset("pop"), Err(NameError::BuiltIn));
        assert_eq!(eq.save_preset(" Late night "), Ok(()));
        assert_eq!(eq.active.as_deref(), Some("Late night"));
        eq.curve.set(Slider::Band(5), 4.);
        assert_eq!(eq.save_preset("late night"), Ok(()), "saving over it");
        assert_eq!(eq.presets.len(), 1);
        assert_eq!(eq.preset("late night").unwrap().bands[5], 4.);

        eq.curve = Curve::FLAT;
        eq.save_preset("Commute").unwrap();
        assert_eq!(
            eq.rename_preset("Commute", "Late Night"),
            Err(NameError::Taken)
        );
        assert_eq!(eq.rename_preset("Commute", "Rock"), Err(NameError::BuiltIn));
        assert_eq!(eq.rename_preset("Commute", "Metro"), Ok(()));
        assert_eq!(eq.active.as_deref(), Some("Metro"));
        assert_eq!(eq.rename_preset("Metro", "metro"), Ok(()), "a new case");

        eq.delete_preset("metro");
        assert_eq!(eq.active, None);
        assert_eq!(eq.presets.len(), 1);
    }

    #[test]
    fn auto_remembers_the_preset_chosen_for_a_track() {
        let mut eq = Equalizer::default();
        eq.apply_preset("Rock", Some(TRACK));
        assert!(eq.assigned.is_empty(), "AUTO is off");
        eq.auto = true;
        eq.apply_preset("Rock", Some(TRACK));
        eq.apply_preset("Vocal", Some("D:/Music/other.mp3"));
        assert!(eq.track_started(TRACK));
        assert_eq!(eq.curve, BUILT_IN[0].1);
        assert_eq!(eq.active.as_deref(), Some("Rock"));
        assert!(
            !eq.track_started("D:/Music/new.mp3"),
            "a track with no preset keeps the curve"
        );
        assert_eq!(eq.curve, BUILT_IN[0].1);
        eq.auto = false;
        assert!(!eq.track_started("D:/Music/other.mp3"));
    }

    #[test]
    fn auto_follows_renames_and_forgets_deleted_presets() {
        let mut eq = Equalizer {
            auto: true,
            ..Equalizer::default()
        };
        eq.curve.set(Slider::Band(9), 5.);
        eq.save_preset("Bright").unwrap();
        eq.apply_preset("Bright", Some(TRACK));
        eq.rename_preset("Bright", "Sparkle").unwrap();
        assert_eq!(eq.assigned.get(TRACK).map(String::as_str), Some("Sparkle"));
        eq.curve = Curve::FLAT;
        assert!(eq.track_started(TRACK));
        assert_eq!(eq.curve.bands[9], 5.);
        eq.delete_preset("Sparkle");
        assert!(eq.assigned.is_empty());
    }

    #[test]
    fn reset_with_auto_drops_the_track_preset() {
        let mut eq = Equalizer {
            auto: true,
            ..Equalizer::default()
        };
        eq.apply_preset("Treble", Some(TRACK));
        eq.reset(Some(TRACK));
        assert!(eq.assigned.is_empty());
        assert!(!eq.track_started(TRACK));
    }

    #[test]
    fn saving_under_another_case_keeps_auto_s_tracks() {
        let mut eq = Equalizer {
            auto: true,
            ..Equalizer::default()
        };
        eq.save_preset("Late Night").unwrap();
        eq.apply_preset("Late Night", Some(TRACK));
        eq.save_preset("late night").unwrap();
        assert!(eq.track_started(TRACK));
        assert_eq!(eq.active.as_deref(), Some("late night"));
    }

    #[test]
    fn a_damaged_file_is_kept_when_the_equalizer_is_saved() {
        let path =
            std::env::temp_dir().join(format!("bitstream-eq-damaged-{}.json", std::process::id()));
        let aside = path.with_extension("json.damaged");
        std::fs::write(&path, "{ on: ").unwrap();
        Equalizer::load(&path).save(&path).unwrap();
        let kept = std::fs::read_to_string(&aside);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&aside);
        assert_eq!(kept.unwrap(), "{ on: ");
    }

    #[test]
    fn the_equalizer_comes_back_from_its_file() {
        let path = std::env::temp_dir().join(format!("bitstream-eq-{}.json", std::process::id()));
        let mut eq = Equalizer {
            on: false,
            auto: true,
            ..Equalizer::default()
        };
        eq.curve.set(Slider::Preamp, -4.5);
        eq.save_preset("Late night").unwrap();
        eq.apply_preset("Late night", Some(TRACK));
        eq.save(&path).unwrap();
        let back = Equalizer::load(&path);
        std::fs::write(
            &path,
            r#"{"curve": {"preamp": 40, "bands": [1.3,0,0,0,0,0,0,0,0,0]}}"#,
        )
        .unwrap();
        let clamped = Equalizer::load(&path);
        std::fs::write(&path, "{ on: ").unwrap();
        let broken = Equalizer::load(&path);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("json.damaged"));
        assert_eq!(back, eq);
        assert_eq!(clamped.curve.preamp, 12.);
        assert_eq!(clamped.curve.bands[0], 1.5);
        assert!(clamped.on, "missing fields keep their defaults");
        assert_eq!(broken, Equalizer::default());
    }

    #[test]
    fn the_graph_passes_through_every_band_and_stays_in_range() {
        assert!(graph(&Curve::FLAT, 50).iter().all(|&v| v == 0.));
        let (_, rock) = BUILT_IN[0];
        // 91 points: band i sits at point 10 * i.
        let points = graph(&rock, 91);
        for (i, &band) in rock.bands.iter().enumerate() {
            assert!((points[i * 10] - band).abs() < 1e-4, "band {i}");
        }
        let mut steep = Curve::FLAT;
        steep.bands = [12., -12., 12., -12., 12., -12., 12., -12., 12., -12.];
        assert!(
            graph(&steep, 200)
                .iter()
                .all(|v| (MIN_DB..=MAX_DB).contains(v))
        );
        assert_eq!(graph(&rock, 1), [rock.bands[0]]);
    }
}
