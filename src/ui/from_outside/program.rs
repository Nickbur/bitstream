//! The rest of the player from outside: the equalizer and its presets, the
//! settings, the window and updates (spec 2, 5, 11, 12).

use super::{Reply, Wants, later};
use crate::eq::{self, Slider};
use crate::hotkeys::{self, Action, Registry};
use crate::settings::{SCALES, TrackCard};
use crate::ui::settings_window::{Change, explorer_menu_on};
use crate::ui::{Bar, Player, platform};
use crate::vis::{Bands, Mode, ScopeStyle, Style};
use commands::{BANDS, Curve, Part, Preset, SETTINGS, Section, Update};
use global_hotkey::hotkey::{HotKey, Modifiers};
use gpui_kit::*;
use outside::Answer;
use serde_json::{Value, json};

/// The falloff speeds, slowest first, as a command names them.
const SPEEDS: [&str; 5] = ["slowest", "slower", "medium", "faster", "fastest"];

impl Player {
    pub(super) fn equalizer_as_told(
        &mut self,
        curve: Option<Curve>,
        cx: &mut Context<Self>,
    ) -> Reply {
        if let Some(curve) = curve {
            match curve {
                Curve::On(on) => self.eq.on = on,
                Curve::Auto(on) => self.eq.auto = on,
                Curve::Preamp(db) => self.eq.set_slider(Slider::Preamp, eq::snap(db)),
                Curve::Band(band, db) => self.eq.set_slider(Slider::Band(band), eq::snap(db)),
                Curve::Bands(levels) => {
                    for (band, db) in levels.into_iter().enumerate() {
                        self.eq.set_slider(Slider::Band(band), eq::snap(db));
                    }
                }
            }
            self.save_equalizer();
            cx.notify();
        }
        Reply::Now(self.equalizer_told())
    }

    fn equalizer_told(&self) -> Value {
        let bands: serde_json::Map<String, Value> = BANDS
            .iter()
            .enumerate()
            .map(|(band, name)| {
                (
                    (*name).to_string(),
                    self.eq.curve.get(Slider::Band(band)).into(),
                )
            })
            .collect();
        json!({
            "on": self.eq.on,
            "auto": self.eq.auto,
            "preset": self.eq.active,
            "preamp": self.eq.curve.get(Slider::Preamp),
            "bands": bands,
        })
    }

    pub(super) fn preset_as_told(
        &mut self,
        preset: &Preset,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let key = self.track.as_ref().map(crate::ui::Track::key);
        let own =
            |eq: &eq::Equalizer, name: &str| eq.presets.iter().any(|preset| preset.name == name);
        match preset {
            Preset::List => {}
            Preset::Load(name) => {
                if self.eq.preset(name).is_none() {
                    return Err(format!(
                        "There is no preset \"{name}\". {}",
                        self.presets_line()
                    ));
                }
                self.eq.apply_preset(name, key.as_deref());
            }
            Preset::Save(name) => {
                self.eq
                    .save_preset(name)
                    .map_err(|e| format!("{}.", e.reason()))?;
                // As by hand: a preset saved while a track plays is chosen for it.
                self.eq.apply_preset(name.trim(), key.as_deref());
            }
            Preset::Rename { old, new } => {
                if !own(&self.eq, old) {
                    return Err(format!(
                        "\"{old}\" is no preset of the user's own. {}",
                        self.presets_line()
                    ));
                }
                self.eq
                    .rename_preset(old, new)
                    .map_err(|e| format!("{}.", e.reason()))?;
            }
            Preset::Delete(name) => {
                if !own(&self.eq, name) {
                    return Err(format!(
                        "\"{name}\" is no preset of the user's own. {}",
                        self.presets_line()
                    ));
                }
                self.eq.delete_preset(name);
            }
            Preset::Reset => self.eq.reset(key.as_deref()),
        }
        if *preset != Preset::List {
            self.save_equalizer();
            cx.notify();
        }
        let own: Vec<&str> = self
            .eq
            .presets
            .iter()
            .map(|preset| preset.name.as_str())
            .collect();
        let built_in: Vec<&str> = eq::BUILT_IN.iter().map(|(name, _)| *name).collect();
        Ok(Reply::Now(json!({
            "built-in": built_in,
            "own": own,
            "loaded": self.eq.active,
        })))
    }

    fn presets_line(&self) -> String {
        let mut names: Vec<&str> = eq::BUILT_IN.iter().map(|(name, _)| *name).collect();
        names.extend(self.eq.presets.iter().map(|preset| preset.name.as_str()));
        format!("Presets: {}.", names.join(", "))
    }

    /// Every setting with its value and what it can be.
    pub(super) fn settings_told(&self, cx: &App) -> Value {
        let settings: Vec<Value> = SETTINGS
            .iter()
            .map(|(name, can_be)| {
                let mut told = json!({ "setting": name, "can-be": can_be });
                if let Some(value) = self.setting_value(name, cx) {
                    told["value"] = value.into();
                }
                told
            })
            .collect();
        let devices: Vec<String> = crate::audio::devices::list()
            .into_iter()
            .map(|device| device.name)
            .collect();
        json!({ "settings": settings, "output-devices": devices })
    }

    fn setting_value(&self, name: &str, _cx: &App) -> Option<String> {
        let on = |on: bool| if on { "on" } else { "off" }.to_string();
        let settings = &self.settings;
        let vis = settings.vis;
        Some(match name {
            "always-on-top" => on(settings.always_on_top),
            "scale" => settings.scale.to_string(),
            "playlist-height" => settings.playlist_height.round().to_string(),
            "clock" => if settings.time_remaining {
                "remaining"
            } else {
                "elapsed"
            }
            .into(),
            "track-card" => match settings.track_card {
                TrackCard::Always => "always",
                TrackCard::WhenHidden => "when-hidden",
                TrackCard::Off => "off",
            }
            .into(),
            "tray-animation" => on(settings.tray_animation),
            "launch-at-login" => on(crate::autostart::is_enabled()),
            "output-device" => match &settings.output_device {
                Some(id) => crate::audio::devices::list()
                    .into_iter()
                    .find(|device| device.id == *id)
                    .map_or_else(|| id.clone(), |device| device.name),
                None => "default".into(),
            },
            "exclusive-mode" => on(settings.exclusive_mode),
            "replay-gain" => format!("{:?}", settings.replay_gain).to_lowercase(),
            "resume" => on(settings.resume),
            "visualization" => match vis.mode {
                Mode::Spectrum => "spectrum",
                Mode::Scope => "oscilloscope",
                Mode::Off => "off",
            }
            .into(),
            "spectrum-style" => format!("{:?}", vis.style).to_lowercase(),
            "spectrum-bands" => format!("{:?}", vis.bands).to_lowercase(),
            "spectrum-peaks" => on(vis.peaks),
            "bar-falloff" => SPEEDS[usize::from(vis.bar_falloff.min(4))].into(),
            "peak-falloff" => SPEEDS[usize::from(vis.peak_falloff.min(4))].into(),
            "oscilloscope-style" => format!("{:?}", vis.scope).to_lowercase(),
            "explorer-menu" if cfg!(windows) => on(explorer_menu_on()),
            "update-check" => on(settings.update_check),
            "tell-ai-agents" => on(settings.tell_ai_agents),
            hotkey => {
                let action = hotkey_action(hotkey)?;
                settings.hotkeys.get(action).map_or_else(
                    || "none".into(),
                    |hotkey| hotkeys::describe(&hotkey, cfg!(target_os = "macos")),
                )
            }
        })
    }

    pub(super) fn set_as_told(
        &mut self,
        name: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let can_be = SETTINGS
            .iter()
            .find(|(known, _)| *known == name)
            .map_or("", |(_, can_be)| *can_be);
        let wrong = || format!("{name} can be {can_be}; not \"{value}\".");
        let on = || match value {
            "on" => Ok(true),
            "off" => Ok(false),
            _ => Err(wrong()),
        };
        let speed = || {
            SPEEDS
                .iter()
                .position(|speed| *speed == value)
                .map(|at| at as u8)
                .ok_or_else(wrong)
        };
        let mut vis = self.settings.vis;
        let change = match name {
            "always-on-top" => Change::AlwaysOnTop(on()?),
            "scale" => Change::Scale(
                value
                    .trim_end_matches('%')
                    .parse()
                    .ok()
                    .filter(|scale| SCALES.contains(scale))
                    .ok_or_else(wrong)?,
            ),
            "playlist-height" => {
                let height: f32 = value.parse().map_err(|_| wrong())?;
                self.settings.playlist_height = crate::settings::playlist_height(height);
                self.save_settings();
                window.resize(self.window_size());
                return self.setting_told(name, cx);
            }
            "clock" => {
                self.settings.time_remaining = match value {
                    "elapsed" => false,
                    "remaining" => true,
                    _ => return Err(wrong()),
                };
                self.save_settings();
                cx.notify();
                return self.setting_told(name, cx);
            }
            "track-card" => Change::TrackCard(match value {
                "always" => TrackCard::Always,
                "when-hidden" => TrackCard::WhenHidden,
                "off" => TrackCard::Off,
                _ => return Err(wrong()),
            }),
            "tray-animation" => Change::TrayAnimation(on()?),
            "launch-at-login" => {
                let wanted = on()?;
                if !crate::config::sandboxed() {
                    let done = if wanted {
                        crate::autostart::enable()
                    } else {
                        crate::autostart::disable()
                    };
                    done.map_err(|e| format!("Couldn't change it: {e:#}."))?;
                }
                return self.setting_told(name, cx);
            }
            "output-device" => Change::OutputDevice(match value {
                "default" => None,
                wanted => Some(
                    crate::audio::devices::list()
                        .into_iter()
                        .find(|device| device.name == wanted || device.id == wanted)
                        .map(|device| device.id)
                        .ok_or_else(|| {
                            format!(
                                "There is no output device \"{wanted}\". \"settings\" lists them."
                            )
                        })?,
                ),
            }),
            "exclusive-mode" => {
                let wanted = on()?;
                if wanted && !cfg!(windows) {
                    return Err("Exclusive mode exists on Windows only.".into());
                }
                Change::ExclusiveMode(wanted)
            }
            "replay-gain" => Change::ReplayGain(match value {
                "off" => crate::settings::ReplayGain::Off,
                "track" => crate::settings::ReplayGain::Track,
                "album" => crate::settings::ReplayGain::Album,
                _ => return Err(wrong()),
            }),
            "resume" => Change::Resume(on()?),
            "visualization" => {
                vis.mode = match value {
                    "spectrum" => Mode::Spectrum,
                    "oscilloscope" => Mode::Scope,
                    "off" => Mode::Off,
                    _ => return Err(wrong()),
                };
                Change::Vis(vis)
            }
            "spectrum-style" => {
                vis.style = match value {
                    "normal" => Style::Normal,
                    "fire" => Style::Fire,
                    "line" => Style::Line,
                    _ => return Err(wrong()),
                };
                Change::Vis(vis)
            }
            "spectrum-bands" => {
                vis.bands = match value {
                    "thick" => Bands::Thick,
                    "thin" => Bands::Thin,
                    _ => return Err(wrong()),
                };
                Change::Vis(vis)
            }
            "spectrum-peaks" => {
                vis.peaks = on()?;
                Change::Vis(vis)
            }
            "bar-falloff" => {
                vis.bar_falloff = speed()?;
                Change::Vis(vis)
            }
            "peak-falloff" => {
                vis.peak_falloff = speed()?;
                Change::Vis(vis)
            }
            "oscilloscope-style" => {
                vis.scope = match value {
                    "dots" => ScopeStyle::Dots,
                    "lines" => ScopeStyle::Lines,
                    "solid" => ScopeStyle::Solid,
                    _ => return Err(wrong()),
                };
                Change::Vis(vis)
            }
            "hotkeys" if value == "default" => Change::ResetHotkeys,
            "explorer-menu" => {
                let wanted = on()?;
                set_explorer_menu(wanted)?;
                return self.setting_told(name, cx);
            }
            "update-check" => Change::UpdateCheck(on()?),
            "tell-ai-agents" => {
                let folders = self.tell_ai_agents(on()?)?;
                self.save_settings();
                let folders: Vec<String> = folders
                    .iter()
                    .map(|folder| folder.display().to_string())
                    .collect();
                return Ok(Reply::Now(json!({
                    "tell-ai-agents": self.setting_value(name, cx),
                    "folders": folders,
                })));
            }
            "default-player" => return default_player(cx),
            hotkey => {
                let action = hotkey_action(hotkey).ok_or_else(wrong)?;
                let hotkey = if value == "none" {
                    None
                } else {
                    let hotkey = read_hotkey(value).ok_or_else(wrong)?;
                    let mac = cfg!(target_os = "macos");
                    hotkeys::check(&self.settings.hotkeys, action, hotkey)
                        .map_err(|refusal| format!("{}.", refusal.message(mac)))?;
                    Some(hotkey)
                };
                Change::Hotkey(action, hotkey)
            }
        };
        let hotkey_changed = matches!(change, Change::Hotkey(..) | Change::ResetHotkeys);
        self.apply(change, window, cx);
        if hotkey_changed && cx.has_global::<Registry>() {
            let bindings = self.settings.hotkeys.clone();
            cx.update_global::<Registry, _>(|registry, _| registry.load(&bindings));
            let taken = Action::ALL
                .into_iter()
                .find(|action| cx.global::<Registry>().is_taken(*action));
            if let Some(action) = taken {
                return Err(format!(
                    "Set, but another app holds the keys of \"{}\", so they don't reach the player.",
                    action.label()
                ));
            }
        }
        self.setting_told(name, cx)
    }

    fn setting_told(&self, name: &str, cx: &App) -> Result<Reply, String> {
        let mut told = serde_json::Map::new();
        told.insert(name.into(), self.setting_value(name, cx).into());
        Ok(Reply::Now(Value::Object(told)))
    }

    pub(super) fn show_as_told(
        &mut self,
        part: Option<&Part>,
        wants: &mut Wants,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        match part {
            None => {}
            Some(Part::Playlist) => self.show_playlist(window, cx),
            Some(Part::Equalizer) => {
                if !self.settings.show_equalizer {
                    self.toggle_section(true, window, cx);
                }
            }
            Some(Part::Settings) => self.open_settings(window, cx),
            Some(Part::Info(named)) => {
                let specs = self
                    .find_all(named)?
                    .into_iter()
                    .map(|index| crate::ui::tag_window::Spec::of(&self.playlist.entries()[index]))
                    .collect();
                self.open_tag_window_for(specs, window, cx);
            }
            Some(Part::Search(words)) => {
                self.open_bar(Bar::Search, window, cx);
                let words = words.clone();
                self.search_input
                    .update(cx, |state, cx| state.set_value(words, window, cx));
                self.refresh_view(cx);
            }
        }
        wants.show = true;
        cx.notify();
        Ok(Reply::Now(json!({ "window": "shown" })))
    }

    pub(super) fn hide_as_told(
        &mut self,
        section: Option<Section>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Reply {
        match section {
            None if self.has_tray => platform::hide_window(window, cx),
            None => window.minimize_window(),
            Some(Section::Playlist) if self.settings.show_playlist => {
                self.toggle_section(false, window, cx);
            }
            Some(Section::Equalizer) if self.settings.show_equalizer => {
                self.toggle_section(true, window, cx);
            }
            Some(_) => {}
        }
        cx.notify();
        Reply::Now(json!({
            "window": if section.is_none() { "hidden" } else { "shown" },
            "playlist": self.settings.show_playlist,
            "equalizer": self.settings.show_equalizer,
        }))
    }

    /// A command from outside may not quit over text typed into File info:
    /// nobody watches it go.
    pub(super) fn may_quit(&self, cx: &App) -> Result<(), String> {
        let unsaved = self
            .tag_window
            .as_ref()
            .and_then(|(_, view)| view.upgrade())
            .is_some_and(|view| view.read(cx).holds_unsaved());
        if unsaved {
            return Err("The player didn't quit: File info holds changes that aren't saved. Save or close them in that window, then try again.".into());
        }
        Ok(())
    }

    pub(super) fn update_as_told(
        &mut self,
        update: Update,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        if update == Update::Install {
            // The installer quits the player.
            self.may_quit(cx)?;
        }
        let current = env!("CARGO_PKG_VERSION");
        let feed = self.update_feed.clone();
        Ok(later(|told| {
            cx.spawn(async move |this, cx: &mut AsyncApp| {
                let found: Result<_, String> = cx
                    .background_spawn(async move {
                        let found = crate::update::check(&feed, current)?;
                        Ok(match (update, found) {
                            (Update::Install, Some(available)) => {
                                let bytes = crate::update::download(&available)?;
                                (Some(available.version.clone()), Some((available, bytes)))
                            }
                            (_, found) => (found.map(|available| available.version), None),
                        })
                    })
                    .await;
                let checked: Result<(Option<String>, bool), String> = match found {
                    // Text may have been typed while the installer came down.
                    Ok((version, Some((available, bytes)))) => {
                        match this.read_with(cx, |this, cx| this.may_quit(cx)) {
                            Ok(Ok(())) => {
                                cx.background_spawn(async move {
                                    crate::update::start_install(&available, bytes)?;
                                    Ok((version, true))
                                })
                                .await
                            }
                            Ok(Err(why)) => {
                                let _ = told.send(Answer::Failed(why));
                                return;
                            }
                            Err(_) => return,
                        }
                    }
                    Ok((version, None)) => Ok((version, false)),
                    Err(why) => Err(why),
                };
                let answer = match checked {
                    Ok((Some(version), true)) => Answer::Done(json!({
                        "version": current,
                        "installing": version,
                        "then": "the player quits and the new version starts",
                    })),
                    Ok((Some(version), false)) => Answer::Done(json!({
                        "version": current,
                        "available": version,
                        "page": crate::update::release_page(&version),
                    })),
                    Ok((None, _)) => Answer::Done(json!({ "version": current, "latest": true })),
                    Err(why) => {
                        Answer::Failed(format!("Couldn't reach GitHub for updates: {why}."))
                    }
                };
                let installing =
                    matches!(&answer, Answer::Done(told) if told.get("installing").is_some());
                let _ = told.send(answer);
                if installing {
                    // The answer is on its way before the player quits for the installer.
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        }))
    }
}

/// "Shift+Alt+B", "ctrl+alt+f5", "Cmd+Option+Left": the modifiers by any of
/// their names, then the key.
fn read_hotkey(text: &str) -> Option<HotKey> {
    let mut parts: Vec<String> = text
        .split('+')
        .map(|part| part.trim().to_lowercase())
        .collect();
    let key = parts.pop()?;
    let mut mods = Modifiers::empty();
    for part in parts {
        mods |= match part.as_str() {
            "ctrl" | "control" => Modifiers::CONTROL,
            "shift" => Modifiers::SHIFT,
            "alt" | "option" => Modifiers::ALT,
            "win" | "cmd" | "meta" | "super" => Modifiers::META,
            _ => return None,
        };
    }
    let key = key.replace(' ', "");
    Some(HotKey::new(Some(mods), hotkeys::code_for_key(&key)?))
}

fn hotkey_action(setting: &str) -> Option<Action> {
    let id = setting.strip_prefix("hotkey-")?;
    Action::ALL.into_iter().find(|action| action.id() == id)
}

#[cfg(windows)]
fn set_explorer_menu(on: bool) -> Result<(), String> {
    // A debug scenario leaves the Explorer menu alone (spec 13).
    if crate::config::sandboxed() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let done = if on {
        crate::explorer::install(&exe)
    } else {
        crate::explorer::remove()
    };
    done.map_err(|e| format!("Couldn't change it: {e:#}."))
}

#[cfg(not(windows))]
fn set_explorer_menu(_: bool) -> Result<(), String> {
    Err("Explorer exists on Windows only.".into())
}

#[cfg(windows)]
fn default_player(cx: &mut App) -> Result<Reply, String> {
    cx.open_url(&crate::associations::default_apps_page(
        crate::associations::is_registered(),
    ));
    Ok(Reply::Now(
        json!({ "opened": "the system's page for the default player" }),
    ))
}

#[cfg(not(windows))]
fn default_player(_: &mut App) -> Result<Reply, String> {
    Err(format!(
        "Nothing was changed: macOS lets only you choose the default player, for each file type. {}",
        crate::ui::settings_window::DEFAULT_PLAYER_IN_FINDER
    ))
}

#[cfg(test)]
mod tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{Action, hotkey_action, hotkeys, read_hotkey};

    #[test]
    fn keys_are_read_by_any_name_of_their_modifiers() {
        let read = |text| read_hotkey(text).map(|hotkey| hotkeys::describe(&hotkey, false));
        assert_eq!(read("Shift+Alt+B"), Some("Shift+Alt+B".into()));
        assert_eq!(read("control+option+f5"), Some("Ctrl+Alt+F5".into()));
        assert_eq!(read("Cmd+Page Up"), Some("Win+Page Up".into()));
        for wrong in ["", "Shift+", "Hyper+B", "Ctrl+Alt+Nothing"] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
        assert_eq!(hotkey_action("hotkey-play-pause"), Some(Action::PlayPause));
        assert_eq!(hotkey_action("hotkey-dance"), None);
        assert_eq!(hotkey_action("scale"), None);
    }
}
