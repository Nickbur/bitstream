//! The keys (spec 7, BS14, BS29): the global hotkeys the user sets in
//! Settings, Keyboard and the player registers with the system, and the
//! table of the fixed keys in the window that the same page lists.
//!
//! A hotkey is a key with Ctrl, Alt or Win (Cmd, Option or Control on macOS),
//! so a plain letter is never taken from every other app. Windows matches it
//! by the key's virtual code: B, N and P, the defaults with Shift+Alt, sit on
//! the same keys in every Latin and Cyrillic layout. macOS matches the key
//! itself. A low-level keyboard hook for truly physical keys was rejected:
//! antivirus software takes it for a keylogger.

use crate::inbox::{self, Playback, Request};
use anyhow::Result;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// What a global hotkey can do (spec 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Previous,
    PlayPause,
    Next,
    Stop,
    VolumeUp,
    VolumeDown,
    ShowWindow,
}

impl Action {
    pub const ALL: [Action; 7] = [
        Action::Previous,
        Action::PlayPause,
        Action::Next,
        Action::Stop,
        Action::VolumeUp,
        Action::VolumeDown,
        Action::ShowWindow,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::Previous => "Previous",
            Action::PlayPause => "Play or pause",
            Action::Next => "Next",
            Action::Stop => "Stop",
            Action::VolumeUp => "Volume up",
            Action::VolumeDown => "Volume down",
            Action::ShowWindow => "Show window",
        }
    }

    /// A name for ids and the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Action::Previous => "previous",
            Action::PlayPause => "play-pause",
            Action::Next => "next",
            Action::Stop => "stop",
            Action::VolumeUp => "volume-up",
            Action::VolumeDown => "volume-down",
            Action::ShowWindow => "show-window",
        }
    }

    /// What the player is asked to do. Show window does what the tray's
    /// Show window does.
    pub fn request(self) -> Request {
        match self {
            Action::Previous => Request::Playback(Playback::Previous),
            Action::PlayPause => Request::Playback(Playback::PlayPause),
            Action::Next => Request::Playback(Playback::Next),
            Action::Stop => Request::Playback(Playback::Stop),
            Action::VolumeUp => Request::Playback(Playback::VolumeUp),
            Action::VolumeDown => Request::Playback(Playback::VolumeDown),
            Action::ShowWindow => Request::Show,
        }
    }
}

/// Shift+Alt, which is Shift+Option on a Mac keyboard: the defaults'
/// modifiers.
const DEFAULT_MODIFIERS: Modifiers = Modifiers::SHIFT.union(Modifiers::ALT);

/// Any of these makes a combination a hotkey: Ctrl, Alt, Win (Control,
/// Option, Cmd).
const REQUIRED: Modifiers = Modifiers::CONTROL
    .union(Modifiers::ALT)
    .union(Modifiers::META);

fn default_key(code: Code) -> Option<HotKey> {
    Some(HotKey::new(Some(DEFAULT_MODIFIERS), code))
}

/// The global hotkeys, one combination or none per action (spec 7, BS29).
/// In the settings file each is the text global-hotkey writes
/// ("shift+alt+KeyB"); an action the file doesn't name has its default, and
/// one it names as `null` has none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bindings {
    #[serde(with = "combination")]
    pub previous: Option<HotKey>,
    #[serde(with = "combination")]
    pub play_pause: Option<HotKey>,
    #[serde(with = "combination")]
    pub next: Option<HotKey>,
    #[serde(with = "combination")]
    pub stop: Option<HotKey>,
    #[serde(with = "combination")]
    pub volume_up: Option<HotKey>,
    #[serde(with = "combination")]
    pub volume_down: Option<HotKey>,
    #[serde(with = "combination")]
    pub show_window: Option<HotKey>,
}

/// The defaults (spec 7): Shift+Alt+B, N and P for previous, next and play
/// or pause; the other actions have none.
impl Default for Bindings {
    fn default() -> Self {
        Bindings {
            previous: default_key(Code::KeyB),
            play_pause: default_key(Code::KeyP),
            next: default_key(Code::KeyN),
            stop: None,
            volume_up: None,
            volume_down: None,
            show_window: None,
        }
    }
}

/// A combination as text in the settings file; text that doesn't read back
/// (a hand-edited file) means none.
mod combination {
    use global_hotkey::hotkey::HotKey;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        hotkey: &Option<HotKey>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match hotkey {
            Some(hotkey) => serializer.serialize_some(&hotkey.into_string()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<HotKey>, D::Error> {
        let text = Option::<String>::deserialize(deserializer)?;
        Ok(text.and_then(|text| {
            text.parse()
                .inspect_err(|e| log::warn!("the hotkey {text:?} can't be read: {e}"))
                .ok()
        }))
    }
}

impl Bindings {
    pub fn get(&self, action: Action) -> Option<HotKey> {
        match action {
            Action::Previous => self.previous,
            Action::PlayPause => self.play_pause,
            Action::Next => self.next,
            Action::Stop => self.stop,
            Action::VolumeUp => self.volume_up,
            Action::VolumeDown => self.volume_down,
            Action::ShowWindow => self.show_window,
        }
    }

    pub fn set(&mut self, action: Action, hotkey: Option<HotKey>) {
        let slot = match action {
            Action::Previous => &mut self.previous,
            Action::PlayPause => &mut self.play_pause,
            Action::Next => &mut self.next,
            Action::Stop => &mut self.stop,
            Action::VolumeUp => &mut self.volume_up,
            Action::VolumeDown => &mut self.volume_down,
            Action::ShowWindow => &mut self.show_window,
        };
        *slot = hotkey;
    }

    /// Forget combinations without Ctrl, Alt or Win: a settings file edited
    /// by hand must not take a plain key from every app (spec 7).
    pub fn drop_plain(&mut self) {
        for action in Action::ALL {
            if self
                .get(action)
                .is_some_and(|hotkey| !hotkey.mods.intersects(REQUIRED))
            {
                self.set(action, None);
            }
        }
    }

    /// Every action with a combination.
    pub fn iter(&self) -> impl Iterator<Item = (Action, HotKey)> + '_ {
        Action::ALL
            .into_iter()
            .filter_map(|action| self.get(action).map(|hotkey| (action, hotkey)))
    }
}

/// Why a combination is not taken (spec 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A plain or Shift-only key would be taken from every app.
    NeedsModifier,
    /// Another Bitstream action has it.
    SetFor(Action),
    /// Another app registered it first.
    Taken,
    /// A key that can't be part of a hotkey.
    NotAKey,
}

impl Refusal {
    /// The line under the field, in this platform's words.
    pub fn message(self, mac: bool) -> String {
        match self {
            Refusal::NeedsModifier if mac => "Add Cmd, Option or Control".into(),
            Refusal::NeedsModifier => "Add Ctrl, Alt or Win".into(),
            Refusal::SetFor(other) => format!("Already set for {}", other.label()),
            Refusal::Taken => "Taken by another app".into(),
            Refusal::NotAKey => "This key can't be a hotkey".into(),
        }
    }
}

/// Whether `hotkey` can go to `action`: it has Ctrl, Alt or Win, and no
/// other action has it. Whether another app holds it is asked of the system
/// ([`Registry::is_free`]).
pub fn check(bindings: &Bindings, action: Action, hotkey: HotKey) -> Result<(), Refusal> {
    if !hotkey.mods.intersects(REQUIRED) {
        return Err(Refusal::NeedsModifier);
    }
    match bindings
        .iter()
        .find(|(other, bound)| *other != action && *bound == hotkey)
    {
        Some((other, _)) => Err(Refusal::SetFor(other)),
        None => Ok(()),
    }
}

/// The modifiers in the order the field shows them, with this platform's
/// names.
fn modifier_names(mac: bool) -> [(Modifiers, &'static str); 4] {
    if mac {
        [
            (Modifiers::CONTROL, "Control"),
            (Modifiers::SHIFT, "Shift"),
            (Modifiers::ALT, "Option"),
            (Modifiers::META, "Cmd"),
        ]
    } else {
        [
            (Modifiers::CONTROL, "Ctrl"),
            (Modifiers::SHIFT, "Shift"),
            (Modifiers::ALT, "Alt"),
            (Modifiers::META, "Win"),
        ]
    }
}

/// A key's name as people write it: "B", "1", "F5", "Left", "Page Up", "-".
pub fn key_name(code: Code) -> String {
    let named = match code {
        Code::ArrowLeft => "Left",
        Code::ArrowRight => "Right",
        Code::ArrowUp => "Up",
        Code::ArrowDown => "Down",
        Code::PageUp => "Page Up",
        Code::PageDown => "Page Down",
        Code::Minus => "-",
        Code::Equal => "=",
        Code::BracketLeft => "[",
        Code::BracketRight => "]",
        Code::Semicolon => ";",
        Code::Quote => "'",
        Code::Comma => ",",
        Code::Period => ".",
        Code::Slash => "/",
        Code::Backslash => "\\",
        Code::Backquote => "`",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    let text = code.to_string();
    text.strip_prefix("Key")
        .or_else(|| text.strip_prefix("Digit"))
        .unwrap_or(&text)
        .to_string()
}

/// The combination as the field shows it: "Shift+Alt+B" on Windows,
/// "Shift+Option+B" on a Mac.
pub fn describe(hotkey: &HotKey, mac: bool) -> String {
    let mut parts: Vec<String> = modifier_names(mac)
        .iter()
        .filter(|(modifier, _)| hotkey.mods.contains(*modifier))
        .map(|(_, name)| (*name).to_string())
        .collect();
    parts.push(key_name(hotkey.key));
    parts.join("+")
}

/// A key the field received, as GPUI names it, with the modifiers held.
#[derive(Clone, Copy, Debug)]
pub struct Pressed<'a> {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    /// Win on Windows, Cmd on a Mac.
    pub platform: bool,
    pub key: &'a str,
}

/// What a key press in a listening field means.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Capture {
    /// Esc: stop listening and keep the combination.
    Cancel,
    /// Backspace: the action has no combination now.
    Clear,
    /// A modifier on its own: wait for the key.
    Wait,
    Combination(HotKey),
    NotAKey,
}

/// The key GPUI names `key` (in ASCII, as on a US keyboard) as the code the
/// system registers.
pub fn code_for_key(key: &str) -> Option<Code> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let code = match c.to_ascii_lowercase() {
            'a'..='z' => code_for_vk(c.to_ascii_uppercase() as u16),
            '0'..='9' => code_for_vk(c as u16),
            '-' => Some(Code::Minus),
            '=' => Some(Code::Equal),
            '[' => Some(Code::BracketLeft),
            ']' => Some(Code::BracketRight),
            ';' => Some(Code::Semicolon),
            '\'' => Some(Code::Quote),
            ',' => Some(Code::Comma),
            '.' => Some(Code::Period),
            '/' => Some(Code::Slash),
            '\\' => Some(Code::Backslash),
            '`' => Some(Code::Backquote),
            _ => None,
        };
        return code;
    }
    if let Some(number) = key.strip_prefix('f').and_then(|n| n.parse::<u16>().ok())
        && (1..=24).contains(&number)
    {
        return code_for_vk(0x6F + number);
    }
    Some(match key {
        "space" => Code::Space,
        "enter" => Code::Enter,
        "tab" => Code::Tab,
        "backspace" => Code::Backspace,
        "up" => Code::ArrowUp,
        "down" => Code::ArrowDown,
        "left" => Code::ArrowLeft,
        "right" => Code::ArrowRight,
        "home" => Code::Home,
        "end" => Code::End,
        "pageup" => Code::PageUp,
        "pagedown" => Code::PageDown,
        "insert" => Code::Insert,
        "delete" => Code::Delete,
        _ => return None,
    })
}

/// A Windows virtual-key code as the code the system registers: letters,
/// digits, function keys, the punctuation keys and the keys that move.
pub fn code_for_vk(vk: u16) -> Option<Code> {
    const LETTERS: [Code; 26] = [
        Code::KeyA,
        Code::KeyB,
        Code::KeyC,
        Code::KeyD,
        Code::KeyE,
        Code::KeyF,
        Code::KeyG,
        Code::KeyH,
        Code::KeyI,
        Code::KeyJ,
        Code::KeyK,
        Code::KeyL,
        Code::KeyM,
        Code::KeyN,
        Code::KeyO,
        Code::KeyP,
        Code::KeyQ,
        Code::KeyR,
        Code::KeyS,
        Code::KeyT,
        Code::KeyU,
        Code::KeyV,
        Code::KeyW,
        Code::KeyX,
        Code::KeyY,
        Code::KeyZ,
    ];
    const DIGITS: [Code; 10] = [
        Code::Digit0,
        Code::Digit1,
        Code::Digit2,
        Code::Digit3,
        Code::Digit4,
        Code::Digit5,
        Code::Digit6,
        Code::Digit7,
        Code::Digit8,
        Code::Digit9,
    ];
    const FUNCTION: [Code; 24] = [
        Code::F1,
        Code::F2,
        Code::F3,
        Code::F4,
        Code::F5,
        Code::F6,
        Code::F7,
        Code::F8,
        Code::F9,
        Code::F10,
        Code::F11,
        Code::F12,
        Code::F13,
        Code::F14,
        Code::F15,
        Code::F16,
        Code::F17,
        Code::F18,
        Code::F19,
        Code::F20,
        Code::F21,
        Code::F22,
        Code::F23,
        Code::F24,
    ];
    Some(match vk {
        0x41..=0x5A => LETTERS[usize::from(vk - 0x41)],
        0x30..=0x39 => DIGITS[usize::from(vk - 0x30)],
        0x70..=0x87 => FUNCTION[usize::from(vk - 0x70)],
        0x20 => Code::Space,
        0x21 => Code::PageUp,
        0x22 => Code::PageDown,
        0x23 => Code::End,
        0x24 => Code::Home,
        0x25 => Code::ArrowLeft,
        0x26 => Code::ArrowUp,
        0x27 => Code::ArrowRight,
        0x28 => Code::ArrowDown,
        0x2D => Code::Insert,
        0x2E => Code::Delete,
        0xBA => Code::Semicolon,
        0xBB => Code::Equal,
        0xBC => Code::Comma,
        0xBD => Code::Minus,
        0xBE => Code::Period,
        0xBF => Code::Slash,
        0xC0 => Code::Backquote,
        0xDB => Code::BracketLeft,
        0xDC => Code::Backslash,
        0xDD => Code::BracketRight,
        0xDE => Code::Quote,
        _ => return None,
    })
}

/// The keys GPUI reports on their own, before the key they modify.
const MODIFIER_KEYS: [&str; 10] = [
    "shift", "control", "ctrl", "alt", "option", "platform", "cmd", "win", "function", "fn",
];

/// What `pressed` means for a listening field. `typed` turns a key GPUI
/// names by the character the layout types ("и", "!") back into its key and
/// whether that character needs Shift; on Windows the keyboard layout knows.
pub fn capture(pressed: Pressed, typed: impl Fn(char) -> Option<(Code, bool)>) -> Capture {
    if MODIFIER_KEYS.contains(&pressed.key) {
        return Capture::Wait;
    }
    let plain = !(pressed.control || pressed.alt || pressed.shift || pressed.platform);
    match pressed.key {
        "escape" if plain => return Capture::Cancel,
        "backspace" if plain => return Capture::Clear,
        _ => {}
    }
    let mut shift = pressed.shift;
    let code = code_for_key(pressed.key).or_else(|| {
        let mut chars = pressed.key.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        typed(c).map(|(code, needs_shift)| {
            shift |= needs_shift;
            code
        })
    });
    let Some(code) = code else {
        return Capture::NotAKey;
    };
    let mut mods = Modifiers::empty();
    for (on, modifier) in [
        (pressed.control, Modifiers::CONTROL),
        (pressed.alt, Modifiers::ALT),
        (shift, Modifiers::SHIFT),
        (pressed.platform, Modifiers::META),
    ] {
        if on {
            mods.insert(modifier);
        }
    }
    Capture::Combination(HotKey::new(Some(mods), code))
}

/// The hotkeys registered with the system, kept as a GPUI global so the
/// Settings window can change them. Registration happens on the main thread,
/// whose message loop receives them.
pub struct Registry {
    manager: GlobalHotKeyManager,
    registered: Vec<HotKey>,
    /// The registered ids and their actions, read by the event handler.
    ids: Arc<Mutex<Vec<(u32, Action)>>>,
    /// Actions whose combination another app holds: the field says so.
    taken: Vec<Action>,
}

impl gpui_kit::Global for Registry {}

impl Registry {
    pub fn start(bindings: &Bindings) -> Result<Registry> {
        let manager = GlobalHotKeyManager::new()?;
        let ids: Arc<Mutex<Vec<(u32, Action)>>> = Arc::default();
        let handler_ids = ids.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state != HotKeyState::Pressed {
                return;
            }
            let action = handler_ids.lock().ok().and_then(|ids| {
                ids.iter()
                    .find(|(id, _)| *id == event.id)
                    .map(|(_, action)| *action)
            });
            if let Some(action) = action {
                inbox::send(action.request());
            }
        }));
        let mut registry = Registry {
            manager,
            registered: Vec::new(),
            ids,
            taken: Vec::new(),
        };
        registry.load(bindings);
        Ok(registry)
    }

    /// Register exactly `bindings`. A combination another app holds is left
    /// out with a log line, and its field says so; the rest still work.
    pub fn load(&mut self, bindings: &Bindings) {
        self.release();
        let mut ids = Vec::new();
        for (action, hotkey) in bindings.iter() {
            match self.manager.register(hotkey) {
                Ok(()) => {
                    self.registered.push(hotkey);
                    ids.push((hotkey.id(), action));
                }
                Err(e) => {
                    log::warn!("cannot register the hotkey for {action:?}: {e}");
                    self.taken.push(action);
                }
            }
        }
        if let Ok(mut shared) = self.ids.lock() {
            *shared = ids;
        }
    }

    /// Let every combination go: a field in Settings listens for keys, and a
    /// combination the player holds would never reach it.
    pub fn release(&mut self) {
        for hotkey in self.registered.drain(..) {
            if let Err(e) = self.manager.unregister(hotkey) {
                log::warn!("cannot let the hotkey {hotkey} go: {e}");
            }
        }
        if let Ok(mut shared) = self.ids.lock() {
            shared.clear();
        }
        self.taken.clear();
    }

    /// Whether no other app holds `hotkey`: it registers, and is let go at
    /// once. Asked while the player's own are released.
    pub fn is_free(&self, hotkey: HotKey) -> bool {
        match self.manager.register(hotkey) {
            Ok(()) => {
                let _ = self.manager.unregister(hotkey);
                true
            }
            Err(e) => {
                log::info!("the hotkey {hotkey} is taken: {e}");
                false
            }
        }
    }

    /// Whether the action's combination couldn't be registered.
    pub fn is_taken(&self, action: Action) -> bool {
        self.taken.contains(&action)
    }
}

/// One line of the Keyboard page's fixed keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub action: &'static str,
    pub keys: String,
}

/// A group of the Keyboard page's fixed keys: its title and its shortcuts.
pub struct ShortcutGroup {
    pub title: &'static str,
    /// Works while another app is in front.
    pub global: bool,
    pub shortcuts: Vec<Shortcut>,
}

/// The keys that can't be changed (spec 7): the window's own and the media
/// keys, written the way this platform names its keys: Cmd on a Mac, Ctrl
/// elsewhere.
pub fn shortcut_groups(mac: bool) -> Vec<ShortcutGroup> {
    let ctrl = if mac { "Cmd" } else { "Ctrl" };
    let line = |action: &'static str, keys: String| Shortcut { action, keys };
    let plain = |action: &'static str, keys: &str| line(action, keys.to_string());
    vec![
        ShortcutGroup {
            title: "Playback",
            global: false,
            shortcuts: vec![
                plain("Previous", "Z"),
                plain("Play", "X"),
                plain("Pause", "C"),
                plain("Stop", "V"),
                plain("Next", "B"),
                plain("Play or pause", "Space"),
                plain("Back 5 seconds", "Left"),
                plain("Forward 5 seconds", "Right"),
                plain("Volume up", "Up"),
                plain("Volume down", "Down"),
                plain("Repeat", "R"),
                plain("Shuffle", "S"),
                plain("Open files", "L"),
            ],
        },
        ShortcutGroup {
            title: "Playlist",
            global: false,
            shortcuts: vec![
                line("Find a track", format!("J or {ctrl}+F")),
                plain("Queue or unqueue", "Q"),
                line(
                    "Remove from the playlist",
                    if mac { "Delete or Backspace" } else { "Del" }.to_string(),
                ),
                line("Select all", format!("{ctrl}+A")),
                line("Open an internet radio address", format!("{ctrl}+L")),
                line(
                    "File info and tags",
                    if mac { "Option+3" } else { "Alt+3" }.to_string(),
                ),
                plain("Close the search", "Esc"),
            ],
        },
        ShortcutGroup {
            title: "Window",
            global: false,
            shortcuts: vec![
                line("Larger", format!("{ctrl}+Plus")),
                line("Smaller", format!("{ctrl}+Minus")),
                line("Back to 100%", format!("{ctrl}+0")),
            ],
        },
        ShortcutGroup {
            title: "Media keys",
            global: true,
            shortcuts: vec![
                plain("Play or pause", "Play/Pause"),
                plain("Stop", "Stop"),
                plain("Previous", "Previous track"),
                plain("Next", "Next track"),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hotkey(mods: Modifiers, code: Code) -> HotKey {
        HotKey::new(Some(mods), code)
    }

    fn press(key: &str) -> Pressed<'_> {
        Pressed {
            control: false,
            alt: false,
            shift: false,
            platform: false,
            key,
        }
    }

    fn no_typed(_: char) -> Option<(Code, bool)> {
        None
    }

    #[test]
    fn the_defaults_are_shift_alt_b_n_p_and_nothing_else() {
        let defaults = Bindings::default();
        let shift_alt = Modifiers::SHIFT | Modifiers::ALT;
        assert_eq!(defaults.previous, Some(hotkey(shift_alt, Code::KeyB)));
        assert_eq!(defaults.next, Some(hotkey(shift_alt, Code::KeyN)));
        assert_eq!(defaults.play_pause, Some(hotkey(shift_alt, Code::KeyP)));
        for action in [
            Action::Stop,
            Action::VolumeUp,
            Action::VolumeDown,
            Action::ShowWindow,
        ] {
            assert_eq!(defaults.get(action), None, "{action:?}");
        }
        assert_eq!(defaults.iter().count(), 3);
    }

    #[test]
    fn every_action_keeps_its_own_combination() {
        let mut bindings = Bindings::default();
        for (i, action) in Action::ALL.into_iter().enumerate() {
            let combination = hotkey(Modifiers::CONTROL, code_for_vk(0x70 + i as u16).unwrap());
            bindings.set(action, Some(combination));
            assert_eq!(bindings.get(action), Some(combination));
        }
        assert_eq!(bindings.iter().count(), Action::ALL.len());
        bindings.set(Action::Next, None);
        assert_eq!(bindings.get(Action::Next), None);
    }

    #[test]
    fn actions_ask_for_playback_or_the_window() {
        assert_eq!(
            Action::PlayPause.request(),
            Request::Playback(Playback::PlayPause)
        );
        assert_eq!(
            Action::VolumeDown.request(),
            Request::Playback(Playback::VolumeDown)
        );
        assert_eq!(Action::ShowWindow.request(), Request::Show);
        let ids: std::collections::HashSet<&str> = Action::ALL.iter().map(|a| a.id()).collect();
        assert_eq!(ids.len(), Action::ALL.len());
    }

    #[test]
    fn a_hotkey_needs_ctrl_alt_or_win() {
        let bindings = Bindings::default();
        let refused = |mods| check(&bindings, Action::Stop, hotkey(mods, Code::KeyS));
        assert_eq!(refused(Modifiers::empty()), Err(Refusal::NeedsModifier));
        assert_eq!(refused(Modifiers::SHIFT), Err(Refusal::NeedsModifier));
        assert_eq!(refused(Modifiers::CONTROL), Ok(()));
        assert_eq!(refused(Modifiers::ALT | Modifiers::SHIFT), Ok(()));
        assert_eq!(refused(Modifiers::META), Ok(()));
    }

    #[test]
    fn a_combination_of_another_action_is_refused_but_not_its_own() {
        let bindings = Bindings::default();
        let previous = hotkey(Modifiers::SHIFT | Modifiers::ALT, Code::KeyB);
        assert_eq!(
            check(&bindings, Action::Stop, previous),
            Err(Refusal::SetFor(Action::Previous))
        );
        assert_eq!(check(&bindings, Action::Previous, previous), Ok(()));
        assert_eq!(
            Refusal::SetFor(Action::Previous).message(false),
            "Already set for Previous"
        );
        assert_eq!(Refusal::Taken.message(true), "Taken by another app");
        assert_eq!(
            Refusal::NeedsModifier.message(false),
            "Add Ctrl, Alt or Win"
        );
        assert_eq!(
            Refusal::NeedsModifier.message(true),
            "Add Cmd, Option or Control"
        );
    }

    #[test]
    fn the_field_names_keys_in_each_platform_s_words() {
        let default = hotkey(Modifiers::SHIFT | Modifiers::ALT, Code::KeyB);
        assert_eq!(describe(&default, false), "Shift+Alt+B");
        assert_eq!(describe(&default, true), "Shift+Option+B");
        let everything = hotkey(
            Modifiers::CONTROL | Modifiers::SHIFT | Modifiers::ALT | Modifiers::META,
            Code::ArrowLeft,
        );
        assert_eq!(describe(&everything, false), "Ctrl+Shift+Alt+Win+Left");
        assert_eq!(describe(&everything, true), "Control+Shift+Option+Cmd+Left");
        assert_eq!(key_name(Code::Digit7), "7");
        assert_eq!(key_name(Code::F12), "F12");
        assert_eq!(key_name(Code::PageDown), "Page Down");
        assert_eq!(key_name(Code::Slash), "/");
    }

    #[test]
    fn combinations_survive_the_settings_file() {
        let mut bindings = Bindings::default();
        bindings.set(
            Action::ShowWindow,
            Some(hotkey(Modifiers::CONTROL | Modifiers::META, Code::F9)),
        );
        bindings.set(Action::Next, None);
        let text = serde_json::to_string(&bindings).unwrap();
        assert!(text.contains(r#""next":null"#), "{text}");
        assert_eq!(serde_json::from_str::<Bindings>(&text).unwrap(), bindings);
        let partial: Bindings =
            serde_json::from_str(r#"{"stop": "control+alt+KeyS", "next": "nonsense+Key?"}"#)
                .unwrap();
        assert_eq!(
            partial.stop,
            Some(hotkey(Modifiers::CONTROL | Modifiers::ALT, Code::KeyS))
        );
        assert_eq!(partial.next, None, "unreadable text is none");
        assert_eq!(
            partial.previous,
            Bindings::default().previous,
            "a missing action has its default"
        );
    }

    #[test]
    fn esc_cancels_backspace_clears_and_a_modifier_alone_waits() {
        assert_eq!(capture(press("escape"), no_typed), Capture::Cancel);
        assert_eq!(capture(press("backspace"), no_typed), Capture::Clear);
        assert_eq!(capture(press("shift"), no_typed), Capture::Wait);
        let ctrl_backspace = Pressed {
            control: true,
            ..press("backspace")
        };
        assert_eq!(
            capture(ctrl_backspace, no_typed),
            Capture::Combination(hotkey(Modifiers::CONTROL, Code::Backspace))
        );
        assert_eq!(capture(press("§"), no_typed), Capture::NotAKey);
    }

    #[test]
    fn a_pressed_key_becomes_the_combination_the_system_registers() {
        let shift_alt_b = Pressed {
            shift: true,
            alt: true,
            ..press("b")
        };
        assert_eq!(
            capture(shift_alt_b, no_typed),
            Capture::Combination(hotkey(Modifiers::SHIFT | Modifiers::ALT, Code::KeyB))
        );
        let win_f5 = Pressed {
            platform: true,
            ..press("f5")
        };
        assert_eq!(
            capture(win_f5, no_typed),
            Capture::Combination(hotkey(Modifiers::META, Code::F5))
        );
        let ctrl_left = Pressed {
            control: true,
            ..press("left")
        };
        assert_eq!(
            capture(ctrl_left, no_typed),
            Capture::Combination(hotkey(Modifiers::CONTROL, Code::ArrowLeft))
        );
    }

    #[test]
    fn a_letter_of_another_layout_finds_its_key() {
        // Ukrainian: the key of B types "и"; Shift+1 types "!".
        let typed = |c: char| match c {
            'и' => Some((Code::KeyB, false)),
            '!' => Some((Code::Digit1, true)),
            _ => None,
        };
        let cyrillic = Pressed {
            alt: true,
            ..press("и")
        };
        assert_eq!(
            capture(cyrillic, typed),
            Capture::Combination(hotkey(Modifiers::ALT, Code::KeyB))
        );
        let shifted_digit = Pressed {
            control: true,
            // unslop-allow: the key GPUI names for Shift+1, test data, not words for people
            ..press("!")
        };
        assert_eq!(
            capture(shifted_digit, typed),
            Capture::Combination(hotkey(Modifiers::CONTROL | Modifiers::SHIFT, Code::Digit1))
        );
    }

    #[test]
    fn virtual_keys_map_to_their_keys() {
        assert_eq!(code_for_vk(0x42), Some(Code::KeyB));
        assert_eq!(code_for_vk(0x30), Some(Code::Digit0));
        assert_eq!(code_for_vk(0x87), Some(Code::F24));
        assert_eq!(code_for_vk(0xBD), Some(Code::Minus));
        assert_eq!(code_for_vk(0x25), Some(Code::ArrowLeft));
        assert_eq!(code_for_vk(0x10), None, "Shift is not a key of its own");
        assert_eq!(code_for_key("f13"), Some(Code::F13));
        assert_eq!(code_for_key("f25"), None);
        assert_eq!(code_for_key("pageup"), Some(Code::PageUp));
    }

    #[test]
    fn the_fixed_keys_name_each_platform_s_keys() {
        let mac: Vec<String> = shortcut_groups(true)
            .iter()
            .flat_map(|group| group.shortcuts.iter().map(|s| s.keys.clone()))
            .collect();
        assert!(mac.contains(&"Cmd+L".to_string()));
        assert!(mac.contains(&"J or Cmd+F".to_string()), "BS37");
        assert!(!mac.iter().any(|keys| keys.contains("Ctrl")));
        let windows: Vec<String> = shortcut_groups(false)
            .iter()
            .flat_map(|group| group.shortcuts.iter().map(|s| s.keys.clone()))
            .collect();
        assert!(windows.contains(&"J or Ctrl+F".to_string()), "BS37");
        let groups = shortcut_groups(false);
        assert_eq!(
            groups.iter().filter(|group| group.global).count(),
            1,
            "only the media keys work outside the window among the fixed keys"
        );
    }

    /// Each letter key is a line's key or one of its keys ("J or Ctrl+F").
    #[test]
    fn every_window_letter_key_is_listed() {
        let listed: Vec<String> = shortcut_groups(false)
            .iter()
            .filter(|group| !group.global)
            .flat_map(|group| group.shortcuts.iter().map(|s| s.keys.to_lowercase()))
            .flat_map(|keys| keys.split(" or ").map(str::to_string).collect::<Vec<_>>())
            .collect();
        for key in crate::ui::app::LETTER_KEYS {
            assert!(listed.iter().any(|keys| keys == key), "{key}");
        }
    }
}
