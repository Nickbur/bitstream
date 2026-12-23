//! The Settings window (spec 11, BS18, BS19): a separate square window under
//! the player's own title strip, with a sidebar of sections and a search
//! field (hidden keywords included) and the chosen section on the right,
//! built on gpui-component's `Settings`. Every change applies at once and is
//! saved: the player's settings through the player window, launch at login
//! and the Explorer menu straight into the system.

use super::Player;
use super::layout::STRIP_HEIGHT;
use super::platform;
use super::theme::{ACCENT, DANGER, INPUT, MUTED, STRIP, TEXT, hsla};
use super::title_bar::strip_button;
use super::widgets::{button, button_when, hand_over_row, tip};
use crate::audio::devices::{self, OutputDevice};
use crate::hotkeys::{self, Action, Capture, Pressed, Refusal, Registry};
use crate::settings::{ReplayGain, SCALES, TrackCard};
use crate::update::{self, Install};
use crate::vis::{Bands, Mode, ScopeStyle, Style, VisSettings};
use global_hotkey::hotkey::HotKey;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings, SettingsState,
};
use gpui_kit::*;
use std::cell::RefCell;
use std::rc::Rc;

/// The window's size at 100%, in design units.
pub const SIZE: (f32, f32) = (720., 520.);
const SIDEBAR_WIDTH: f32 = 184.;
/// The widest the output device's button gets, in rems. The item's text
/// column takes up to 60% of the 31.5 rem page and a 0.75 rem gap follows
/// it, which leaves 11.85 rem: a wider button runs past the window's edge.
const DEVICE_FIELD_WIDTH: f32 = 11.5;

/// The GitHub repository: the source, the releases, the licence notices.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// A setting the player window applies: it needs the player's own window for
/// Always on top and the scale.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    AlwaysOnTop(bool),
    Scale(u16),
    TrackCard(crate::settings::TrackCard),
    TrayAnimation(bool),
    OutputDevice(Option<String>),
    ExclusiveMode(bool),
    ReplayGain(ReplayGain),
    Resume(bool),
    Vis(VisSettings),
    UpdateCheck(bool),
    /// The guide for AI agents (spec 8.1, BS64).
    TellAiAgents(bool),
    /// A global hotkey set in Keyboard, or cleared (spec 7, BS29).
    Hotkey(Action, Option<HotKey>),
    ResetHotkeys,
}

/// An item's search words, apart from its title (spec 11: hidden keywords).
pub struct Item {
    pub id: &'static str,
    pub title: &'static str,
    pub keywords: &'static [&'static str],
}

/// Every item with a fixed title, and the words that find it.
pub const ITEMS: &[Item] = &[
    Item {
        id: "always-on-top",
        title: "Always on top",
        keywords: &["pin", "float", "above other windows"],
    },
    Item {
        id: "scale",
        title: "Scale",
        keywords: &["size", "zoom", "bigger", "smaller", "dpi"],
    },
    Item {
        id: "track-card",
        title: "Track-change card",
        keywords: &["notification", "popup", "toast", "now playing"],
    },
    Item {
        id: "tray-animation",
        title: "Animated tray icon",
        keywords: &["notification area", "menu bar", "spectrum", "motion"],
    },
    Item {
        id: "launch-at-login",
        title: "Launch at login",
        keywords: &["startup", "autostart", "boot", "sign in"],
    },
    Item {
        id: "tell-ai-agents",
        title: "Tell AI agents about Bitstream",
        keywords: &[
            "ai",
            "agent",
            "claude",
            "codex",
            "skill",
            "mcp",
            "assistant",
        ],
    },
    Item {
        id: "output-device",
        title: "Output device",
        keywords: &[
            "speakers",
            "headphones",
            "sound card",
            "audio interface",
            "dac",
        ],
    },
    Item {
        id: "exclusive-mode",
        title: "WASAPI exclusive mode",
        keywords: &["bit-perfect", "bit perfect", "mixer", "exclusive"],
    },
    Item {
        id: "replay-gain",
        title: "ReplayGain",
        keywords: &["loudness", "normalize", "volume level", "gain"],
    },
    Item {
        id: "resume",
        title: "Resume after restart",
        keywords: &["remember", "position", "continue", "last track"],
    },
    Item {
        id: "vis-mode",
        title: "Mode",
        keywords: &["visualization", "spectrum", "oscilloscope", "analyzer"],
    },
    Item {
        id: "vis-style",
        title: "Spectrum style",
        keywords: &["fire", "line", "led", "dots", "normal"],
    },
    Item {
        id: "vis-bands",
        title: "Bands",
        keywords: &["thick", "thin", "bars"],
    },
    Item {
        id: "vis-peaks",
        title: "Peaks",
        keywords: &["peak", "falling"],
    },
    Item {
        id: "vis-bar-falloff",
        title: "Bar falloff",
        keywords: &["speed", "fall", "decay"],
    },
    Item {
        id: "vis-peak-falloff",
        title: "Peak falloff",
        keywords: &["speed", "fall", "decay"],
    },
    Item {
        id: "vis-scope",
        title: "Oscilloscope style",
        keywords: &["waveform", "scope", "dots", "lines", "solid"],
    },
    Item {
        id: "default-player",
        title: "Default player",
        keywords: &[
            "make default",
            "associations",
            "default app",
            "open with",
            "file types",
        ],
    },
    Item {
        id: "explorer-menu",
        title: "Explorer context menu",
        keywords: &["right click", "context menu", "play in", "add to", "shell"],
    },
    Item {
        id: "formats",
        title: "Supported formats",
        keywords: &[
            "mp3",
            "aac",
            "m4a",
            "flac",
            "alac",
            "vorbis",
            "ogg",
            "opus",
            "wma",
            "ape",
            "wavpack",
            "musepack",
            "tta",
            "wav",
            "aiff",
            "dsd",
            "dsf",
            "ac3",
            "dts",
            "truehd",
            "mod",
            "xm",
            "s3m",
            "it",
            "mo3",
            "nsf",
            "spc",
            "gbs",
            "vgm",
            "hes",
            "kss",
            "adx",
            "hca",
            "brstm",
            "fsb",
            "wwise",
            "wem",
            "midi",
            "kar",
            "soundfont",
            "cue",
            "m3u",
            "pls",
        ],
    },
    Item {
        id: "version",
        title: "Version",
        keywords: &["about", "release"],
    },
    Item {
        id: "updates",
        title: "Updates",
        keywords: &["update", "upgrade", "new version", "check"],
    },
    Item {
        id: "update-check",
        title: "Check for updates at launch",
        keywords: &["automatic", "update", "online"],
    },
    Item {
        id: "source",
        title: "Source code",
        keywords: &["github", "open source", "repository"],
    },
    Item {
        id: "licences",
        title: "Third-party licences",
        keywords: &["license", "licence", "notices", "credits"],
    },
    Item {
        id: "log",
        title: "Log folder",
        keywords: &["logs", "debug", "diagnostics", "folder"],
    },
    Item {
        id: "hotkey-previous",
        title: "Previous",
        keywords: GLOBAL_KEYWORDS,
    },
    Item {
        id: "hotkey-play-pause",
        title: "Play or pause",
        keywords: GLOBAL_KEYWORDS,
    },
    Item {
        id: "hotkey-next",
        title: "Next",
        keywords: GLOBAL_KEYWORDS,
    },
    Item {
        id: "hotkey-stop",
        title: "Stop",
        keywords: GLOBAL_KEYWORDS,
    },
    Item {
        id: "hotkey-volume-up",
        title: "Volume up",
        keywords: GLOBAL_KEYWORDS,
    },
    Item {
        id: "hotkey-volume-down",
        title: "Volume down",
        keywords: GLOBAL_KEYWORDS,
    },
    Item {
        id: "hotkey-show-window",
        title: "Show window",
        keywords: GLOBAL_KEYWORDS,
    },
    Item {
        id: "hotkey-reset",
        title: "Defaults",
        keywords: &["reset", "global", "hotkey", "shortcut", "keys"],
    },
];

/// The words that find every global hotkey (spec 7, BS29).
const GLOBAL_KEYWORDS: &[&str] = &["global", "hotkey", "shortcut", "keys", "background"];

/// The words that find every fixed key of the Keyboard page, apart from its
/// action.
const KEYBOARD_KEYWORDS: [&str; 3] = ["shortcut", "hotkey", "keys"];

fn item_info(id: &str) -> &'static Item {
    ITEMS
        .iter()
        .find(|item| item.id == id)
        .expect("every item has an entry in ITEMS")
}

/// An item from [`ITEMS`], with its title, id and keywords.
fn item<F: gpui_kit::component::setting::AnySettingField + Styled + 'static>(
    id: &str,
    field: F,
) -> SettingItem {
    let info = item_info(id);
    SettingItem::new(info.title, field.cursor_pointer())
        .id(SharedString::from(info.id))
        .keywords(info.keywords.iter().copied())
}

/// What Settings, About knows about updates.
#[derive(Clone)]
enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(Box<update::Available>),
    Downloading(String),
    Failed(String),
}

/// The window's own state, shared with the settings' fields.
struct Local {
    devices: Vec<OutputDevice>,
    autostart: bool,
    autostart_error: Option<String>,
    explorer_menu: bool,
    explorer_error: Option<String>,
    update: UpdateStatus,
    /// The hotkey field waiting for a combination.
    listening: Option<Action>,
    /// The last combination refused, and why: the line under its field.
    refused: Option<(Action, Refusal)>,
}

pub struct SettingsWindow {
    player: Entity<Player>,
    state: Entity<SettingsState>,
    local: Rc<RefCell<Local>>,
    /// The player's settings when the window last drew them: the player
    /// redraws often, the window only when a setting changed.
    seen: crate::settings::Settings,
    focus_handle: FocusHandle,
    /// The left button went down on the title strip (macOS moves the window
    /// on the next motion).
    strip_pressed: bool,
    /// The focus of each global hotkey's field.
    hotkey_focus: Vec<(Action, FocusHandle)>,
    /// Takes the keys while a hotkey field listens.
    interceptor: Option<Subscription>,
    /// The work area of the screen the window opened on.
    room: Option<Size<Pixels>>,
}

impl SettingsWindow {
    pub fn new(player: Entity<Player>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| SettingsState::new(window, cx));
        // gpui-component's sidebar item drops its hover style while its page
        // shows, and when another page takes over it falls back on the hover
        // state it had before the click: its label turns the accent's dark
        // text on the sidebar (BS31). A pointer move after the switch has it
        // measure the pointer again.
        let shown = std::cell::Cell::new(state.read(cx).selected_index());
        cx.observe_in(
            &state,
            window,
            move |_: &mut SettingsWindow, state, window, cx| {
                let now = state.read(cx).selected_index();
                if now != shown.replace(now) {
                    refresh_hover(window);
                }
            },
        )
        .detach();
        let seen = player.read(cx).settings.clone();
        cx.observe_in(
            &player,
            window,
            |this: &mut SettingsWindow, player, window, cx| {
                let settings = player.read(cx).settings.clone();
                if settings != this.seen {
                    let rescaled = settings.scale != this.seen.scale;
                    this.seen = settings;
                    if rescaled {
                        window.resize(this.window_size());
                        // Grown where it stands, it could reach past the
                        // screen, its Close first.
                        let native = platform::native(window);
                        cx.spawn(async move |_, _| platform::keep_in_work_area(native))
                            .detach();
                    }
                    cx.notify();
                }
            },
        )
        .detach();
        // A device plugged in while the window was away shows up when it
        // comes back. Leaving the window ends a hotkey field's listening, so
        // the player's hotkeys never stay let go while the user is elsewhere.
        cx.observe_window_activation(window, |this: &mut SettingsWindow, window, cx| {
            if window.is_window_active() {
                this.local.borrow_mut().devices = output_devices();
                cx.notify();
            } else if this.local.borrow().listening.is_some() {
                this.stop_listening(None, window, cx);
            }
        })
        .detach();
        let focus_handle = cx.focus_handle();
        let hotkey_focus: Vec<(Action, FocusHandle)> = Action::ALL
            .into_iter()
            .map(|action| (action, cx.focus_handle()))
            .collect();
        // A click anywhere else ends the listening, as Esc does.
        for (action, focus) in &hotkey_focus {
            let action = *action;
            cx.on_blur(
                focus,
                window,
                move |this: &mut SettingsWindow, window, cx| {
                    if this.local.borrow().listening == Some(action) {
                        this.stop_listening(None, window, cx);
                    }
                },
            )
            .detach();
        }
        // Closed while a field listens: the player's hotkeys come back.
        cx.on_release(|this: &mut SettingsWindow, cx| {
            if this.local.borrow().listening.is_some() {
                reload_hotkeys(&this.player, None, cx);
            }
        })
        .detach();
        let sandboxed = crate::config::sandboxed();
        let local = Local {
            devices: output_devices(),
            autostart: !sandboxed && crate::autostart::is_enabled(),
            autostart_error: None,
            explorer_menu: !sandboxed && explorer_menu_on(),
            explorer_error: None,
            update: player
                .read(cx)
                .update_found
                .clone()
                .map_or(UpdateStatus::Idle, |found| {
                    UpdateStatus::Available(Box::new(found))
                }),
            listening: None,
            refused: None,
        };
        SettingsWindow {
            room: work_area(window, cx),
            player,
            state,
            local: Rc::new(RefCell::new(local)),
            seen,
            focus_handle,
            strip_pressed: false,
            hotkey_focus,
            interceptor: None,
        }
    }

    fn scale(&self) -> f32 {
        fitted_scale(self.seen.scale, SIZE, self.room)
    }

    /// The window's size at the scale the player has.
    pub fn window_size(&self) -> Size<Pixels> {
        window_size(self.seen.scale, self.room)
    }

    fn u(&self, units: f32) -> Pixels {
        px(units * self.scale())
    }

    fn title_strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let scale = self.scale();
        div()
            .id("settings-strip")
            .w_full()
            .h(self.u(STRIP_HEIGHT))
            .flex()
            .flex_none()
            .items_center()
            .bg(hsla(STRIP))
            .child(
                div()
                    .id("settings-drag")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .px(self.u(10.))
                    .window_control_area(WindowControlArea::Drag)
                    .text_size(self.u(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(MUTED))
                    .child("Settings")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.strip_pressed = true),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.strip_pressed = false),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, _| {
                        if event.pressed_button == Some(MouseButton::Left) && this.strip_pressed {
                            window.start_window_move();
                        }
                        this.strip_pressed = false;
                    })),
            )
            .child(
                strip_button("settings-close", "icons/close.svg", scale)
                    .tooltip(tip("Close (Esc)"))
                    .on_click(|_, window, _| window.remove_window()),
            )
    }

    /// A player setting changed here: the player window applies and saves it.
    fn change(player: &Entity<Player>, change: Change, cx: &mut App) {
        let player = player.clone();
        cx.defer(move |cx| apply_now(&player, change, cx));
    }

    /// A click on a hotkey field: it listens for the combination (spec 7).
    /// The player's own hotkeys are let go meanwhile, or pressing one of them
    /// would never reach the field; a keystroke interceptor takes every key
    /// of this window before its key bindings, so Esc cancels instead of
    /// closing the window.
    fn listen(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        {
            let mut local = self.local.borrow_mut();
            if local.listening == Some(action) {
                return;
            }
            local.listening = Some(action);
            local.refused = None;
        }
        if let Some((_, focus)) = self.hotkey_focus.iter().find(|(a, _)| *a == action) {
            window.focus(focus, cx);
        }
        if cx.has_global::<Registry>() {
            cx.update_global::<Registry, _>(|registry, _| registry.release());
        }
        let view = cx.entity().downgrade();
        let this_window = window.window_handle();
        self.interceptor = Some(cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != this_window {
                return;
            }
            let Some(view) = view.upgrade() else {
                return;
            };
            if view.read(cx).local.borrow().listening.is_none() {
                return;
            }
            cx.stop_propagation();
            let keystroke = event.keystroke.clone();
            view.update(cx, |this, cx| this.key_pressed(&keystroke, window, cx));
        }));
        cx.notify();
    }

    /// A key in the listening field: a combination is checked against the
    /// rules, the other actions and the other apps before it is taken; a
    /// refused one leaves the old combination and says why.
    fn key_pressed(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.local.borrow().listening else {
            return;
        };
        let pressed = Pressed {
            control: keystroke.modifiers.control,
            alt: keystroke.modifiers.alt,
            shift: keystroke.modifiers.shift,
            platform: keystroke.modifiers.platform,
            key: &keystroke.key,
        };
        let change = match hotkeys::capture(pressed, super::platform::typed_key) {
            Capture::Wait => return,
            Capture::Cancel => None,
            Capture::Clear => Some(Change::Hotkey(action, None)),
            Capture::NotAKey => {
                self.local.borrow_mut().refused = Some((action, Refusal::NotAKey));
                None
            }
            Capture::Combination(hotkey) => {
                let bindings = self.player.read(cx).settings.hotkeys.clone();
                let checked = hotkeys::check(&bindings, action, hotkey).and_then(|()| {
                    let free = cx
                        .try_global::<Registry>()
                        .is_none_or(|registry| registry.is_free(hotkey));
                    if free { Ok(()) } else { Err(Refusal::Taken) }
                });
                match checked {
                    Ok(()) => Some(Change::Hotkey(action, Some(hotkey))),
                    Err(refusal) => {
                        self.local.borrow_mut().refused = Some((action, refusal));
                        None
                    }
                }
            }
        };
        self.stop_listening(change, window, cx);
    }

    /// The field stops listening, with the change it took if any; the
    /// player's hotkeys are registered again either way.
    fn stop_listening(
        &mut self,
        change: Option<Change>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.local.borrow_mut().listening.take().is_none() {
            return;
        }
        self.interceptor = None;
        window.blur(cx);
        reload_hotkeys(&self.player, change, cx);
        cx.notify();
    }

    fn general_page(&self, cx: &mut Context<Self>) -> SettingPage {
        let player = self.player.clone();
        let local = self.local.clone();
        let view = cx.entity().downgrade();
        let ctrl = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        let scales = SCALES
            .iter()
            .map(|scale| (scale.to_string().into(), format!("{scale}%").into()))
            .collect();
        let autostart_description = match &local.borrow().autostart_error {
            Some(error) => autostart_failed(error, cfg!(target_os = "macos")),
            None => "Starts Bitstream hidden in the tray when you sign in.".to_string(),
        };
        SettingPage::new("General").resettable(false).group(
            SettingGroup::new().items([
                item(
                    "always-on-top",
                    SettingField::switch(
                        {
                            let player = player.clone();
                            move |cx| player.read(cx).settings.always_on_top
                        },
                        {
                            let player = player.clone();
                            move |on, cx| Self::change(&player, Change::AlwaysOnTop(on), cx)
                        },
                    ),
                )
                .description("Keeps the player above other windows."),
                item(
                    "scale",
                    SettingField::dropdown(
                        scales,
                        {
                            let player = player.clone();
                            move |cx| player.read(cx).settings.scale.to_string().into()
                        },
                        {
                            let player = player.clone();
                            move |value: SharedString, cx| {
                                if let Ok(scale) = value.parse::<u16>() {
                                    Self::change(&player, Change::Scale(scale), cx);
                                }
                            }
                        },
                    ),
                )
                .description(format!(
                    "Enlarges the whole player. {ctrl}+Plus and {ctrl}+Minus change it too."
                )),
                item(
                    "track-card",
                    SettingField::dropdown(
                        TrackCard::ALL
                            .into_iter()
                            .map(|choice| (choice.label().into(), choice.label().into()))
                            .collect::<Vec<(SharedString, SharedString)>>(),
                        {
                            let player = player.clone();
                            move |cx| player.read(cx).settings.track_card.label().into()
                        },
                        {
                            let player = player.clone();
                            move |value: SharedString, cx| {
                                let choice = TrackCard::from_label(&value);
                                Self::change(&player, Change::TrackCard(choice), cx);
                            }
                        },
                    ),
                )
                .description(
                    "A card by the tray when the track changes. Clicking it opens the player. Always shows it with the player open too; the second choice only while the player is hidden or minimized.",
                ),
                item(
                    "tray-animation",
                    SettingField::switch(
                        {
                            let player = player.clone();
                            move |cx| player.read(cx).settings.tray_animation
                        },
                        {
                            let player = player.clone();
                            move |on, cx| Self::change(&player, Change::TrayAnimation(on), cx)
                        },
                    ),
                )
                .description(tray_description()),
                item(
                    "launch-at-login",
                    SettingField::switch(
                        {
                            let local = local.clone();
                            move |_| local.borrow().autostart
                        },
                        {
                            let local = local.clone();
                            move |on, cx| {
                                set_autostart(&local, on);
                                notify(&view, cx);
                            }
                        },
                    ),
                )
                .description(autostart_description),
                item(
                    "tell-ai-agents",
                    SettingField::switch(
                        {
                            let player = player.clone();
                            move |cx| player.read(cx).settings.tell_ai_agents
                        },
                        {
                            let player = player.clone();
                            move |on, cx| Self::change(&player, Change::TellAiAgents(on), cx)
                        },
                    ),
                )
                .description(
                    "Puts a short guide where AI agents look for one (.agents and .claude in your home folder), so they know how to control the player. Off takes it away.",
                ),
            ]),
        )
    }

    fn playback_page(&self) -> SettingPage {
        let player = self.player.clone();
        let local = self.local.borrow();
        let ids: Vec<String> = local.devices.iter().map(|d| d.id.clone()).collect();
        let mut options: Vec<(SharedString, SharedString)> =
            vec![("".into(), "System default".into())];
        options.extend(
            local
                .devices
                .iter()
                .map(|device| (device.id.clone().into(), device.name.clone().into())),
        );
        let gains = ReplayGain::ALL
            .iter()
            .map(|mode| (mode.label().into(), mode.label().into()))
            .collect();
        let mut items = vec![
            item(
                "output-device",
                SettingField::scrollable_dropdown(
                    options,
                    {
                        let player = player.clone();
                        move |cx| {
                            let preference = player.read(cx).settings.output_device.clone();
                            devices::chosen(preference.as_deref(), &ids)
                                .unwrap_or("")
                                .to_string()
                                .into()
                        }
                    },
                    {
                        let player = player.clone();
                        move |value: SharedString, cx| {
                            let device = (!value.is_empty()).then(|| value.to_string());
                            Self::change(&player, Change::OutputDevice(device), cx);
                        }
                    },
                )
                // A long device name ends in "..." on the button; the list
                // shows more of it (unslop 5.8).
                .max_w(rems(DEVICE_FIELD_WIDTH)),
            )
            .description(
                "With the system default, playback follows it without stopping, to headphones when they are plugged in.",
            ),
        ];
        if cfg!(windows) {
            items.push(
                item(
                    "exclusive-mode",
                    SettingField::switch(
                        {
                            let player = player.clone();
                            move |cx| player.read(cx).settings.exclusive_mode
                        },
                        {
                            let player = player.clone();
                            move |on, cx| Self::change(&player, Change::ExclusiveMode(on), cx)
                        },
                    ),
                )
                .description(
                    "Sends each track to the device at its own sample rate, past the system mixer: bit for bit at full volume with the equalizer and ReplayGain off. While Bitstream plays, other apps can't use the device.",
                ),
            );
        }
        items.push(
            item(
                "replay-gain",
                SettingField::dropdown(
                    gains,
                    {
                        let player = player.clone();
                        move |cx| player.read(cx).settings.replay_gain.label().into()
                    },
                    {
                        let player = player.clone();
                        move |value: SharedString, cx| {
                            let mode = ReplayGain::from_label(&value);
                            Self::change(&player, Change::ReplayGain(mode), cx);
                        }
                    },
                ),
            )
            .description(
                "Evens out loudness with the gain tags of each track or of its whole album.",
            ),
        );
        items.push(
            item(
                "resume",
                SettingField::switch(
                    {
                        let player = player.clone();
                        move |cx| player.read(cx).settings.resume
                    },
                    {
                        let player = player.clone();
                        move |on, cx| Self::change(&player, Change::Resume(on), cx)
                    },
                ),
            )
            .description("Opens the last track where it was, paused."),
        );
        SettingPage::new("Playback")
            .resettable(false)
            .group(SettingGroup::new().items(items))
    }

    fn visualization_page(&self) -> SettingPage {
        let player = self.player.clone();
        let speeds = ["Slowest", "Slower", "Medium", "Faster", "Fastest"];
        /// A dropdown over one of the visualization's settings.
        fn choice(
            player: &Entity<Player>,
            id: &'static str,
            options: Vec<&'static str>,
            get: fn(&VisSettings) -> usize,
            set: fn(&mut VisSettings, usize),
        ) -> SettingItem {
            let labels: Vec<(SharedString, SharedString)> = options
                .iter()
                .map(|label| ((*label).into(), (*label).into()))
                .collect();
            let read = player.clone();
            let write = player.clone();
            let names = options.clone();
            item(
                id,
                SettingField::dropdown(
                    labels,
                    move |cx| names[get(&read.read(cx).settings.vis)].into(),
                    move |value: SharedString, cx| {
                        let Some(index) = options.iter().position(|label| *label == value.as_ref())
                        else {
                            return;
                        };
                        let mut vis = write.read(cx).settings.vis;
                        set(&mut vis, index);
                        SettingsWindow::change(&write, Change::Vis(vis), cx);
                    },
                ),
            )
        }
        const MODES: [Mode; 3] = [Mode::Spectrum, Mode::Scope, Mode::Off];
        const STYLES: [Style; 3] = [Style::Normal, Style::Fire, Style::Line];
        const BANDS: [Bands; 2] = [Bands::Thick, Bands::Thin];
        const SCOPES: [ScopeStyle; 3] = [ScopeStyle::Dots, ScopeStyle::Lines, ScopeStyle::Solid];
        let peaks = {
            let read = player.clone();
            let write = player.clone();
            item(
                "vis-peaks",
                SettingField::switch(
                    move |cx| read.read(cx).settings.vis.peaks,
                    move |on, cx| {
                        let mut vis = write.read(cx).settings.vis;
                        vis.peaks = on;
                        SettingsWindow::change(&write, Change::Vis(vis), cx);
                    },
                ),
            )
        };
        SettingPage::new("Visualization")
            .resettable(false)
            .description("The same settings as a right click on the visualization.")
            .group(SettingGroup::new().items([
                choice(
                    &player,
                    "vis-mode",
                    vec!["Spectrum", "Oscilloscope", "Off"],
                    |vis| MODES.iter().position(|m| *m == vis.mode).unwrap_or(0),
                    |vis, i| vis.mode = MODES[i],
                ),
                choice(
                    &player,
                    "vis-style",
                    vec!["Normal", "Fire", "Line"],
                    |vis| STYLES.iter().position(|s| *s == vis.style).unwrap_or(0),
                    |vis, i| vis.style = STYLES[i],
                ),
                choice(
                    &player,
                    "vis-bands",
                    vec!["Thick", "Thin"],
                    |vis| BANDS.iter().position(|b| *b == vis.bands).unwrap_or(0),
                    |vis, i| vis.bands = BANDS[i],
                ),
                peaks,
                choice(
                    &player,
                    "vis-bar-falloff",
                    speeds.to_vec(),
                    |vis| usize::from(vis.bar_falloff.min(4)),
                    |vis, i| vis.bar_falloff = i as u8,
                ),
                choice(
                    &player,
                    "vis-peak-falloff",
                    speeds.to_vec(),
                    |vis| usize::from(vis.peak_falloff.min(4)),
                    |vis, i| vis.peak_falloff = i as u8,
                ),
                choice(
                    &player,
                    "vis-scope",
                    vec!["Dots", "Lines", "Solid"],
                    |vis| SCOPES.iter().position(|s| *s == vis.scope).unwrap_or(0),
                    |vis, i| vis.scope = SCOPES[i],
                ),
            ]))
    }

    /// Keyboard (spec 7, 11, BS29): the global hotkeys, set here, then the
    /// fixed keys of the window and the media keys, read only.
    fn keyboard_page(&self, cx: &mut Context<Self>) -> SettingPage {
        let mac = cfg!(target_os = "macos");
        let view = cx.entity().downgrade();
        let mut global = Vec::new();
        for (action, focus) in &self.hotkey_focus {
            let (action, focus) = (*action, focus.clone());
            let local = self.local.clone();
            let view = view.clone();
            let player = self.player.clone();
            let id = format!("hotkey-{}", action.id());
            let info = item_info(&id);
            global.push(
                SettingItem::new(
                    info.title,
                    SettingField::render(move |_, _, cx| {
                        hotkey_field(action, &focus, &local, &view, &player, cx)
                    }),
                )
                .id(SharedString::from(info.id))
                .keywords(info.keywords.iter().copied()),
            );
        }
        let reset = {
            let player = self.player.clone();
            let local = self.local.clone();
            let info = item_info("hotkey-reset");
            SettingItem::new(
                info.title,
                SettingField::render(move |_, _, _| {
                    let player = player.clone();
                    let local = local.clone();
                    button("reset-hotkeys")
                        .label("Reset to defaults")
                        .small()
                        .on_click(move |_, _, cx| {
                            local.borrow_mut().refused = None;
                            reload_hotkeys(&player, Some(Change::ResetHotkeys), cx);
                        })
                }),
            )
            .id(SharedString::from(info.id))
            .keywords(info.keywords.iter().copied())
            .description(if mac {
                "Shift+Option+B, N and P for previous, next and play or pause; the rest none."
            } else {
                "Shift+Alt+B, N and P for previous, next and play or pause; the rest none."
            })
        };
        global.push(reset);
        let mut page = SettingPage::new("Keyboard")
            .resettable(false)
            .description("The global hotkeys are yours to set. The keys in the window can't be changed.")
            .group(
                SettingGroup::new()
                    .title("Global, in every app")
                    .description(if mac {
                        "Click a field and press the keys: Esc cancels, Backspace clears. A hotkey needs Cmd, Option or Control and works while another app is in front."
                    } else {
                        "Click a field and press the keys: Esc cancels, Backspace clears. A hotkey needs Ctrl, Alt or Win and works while another app is in front."
                    })
                    .items(global),
            );
        let groups = hotkeys::shortcut_groups(mac);
        for (g, group) in groups.into_iter().enumerate() {
            let description = group
                .global
                .then_some("Through the system's media controls, in every app.");
            let items = group
                .shortcuts
                .into_iter()
                .enumerate()
                .map(|(i, shortcut)| {
                    let keys = shortcut.keys.clone();
                    let mut keywords: Vec<&'static str> = KEYBOARD_KEYWORDS.to_vec();
                    if group.global {
                        keywords.push("global");
                    }
                    SettingItem::new(
                        shortcut.action,
                        SettingField::render(move |_, _, _| Kbd::label(keys.clone()).outline()),
                    )
                    .id(SharedString::from(format!("key-{g}-{i}")))
                    .keywords(keywords)
                });
            let mut settings_group = SettingGroup::new().title(group.title).items(items);
            if let Some(description) = description {
                settings_group = settings_group.description(description);
            }
            page = page.group(settings_group);
        }
        page
    }

    fn file_types_page(&self, cx: &mut Context<Self>) -> SettingPage {
        let local = self.local.clone();
        let view = cx.entity().downgrade();
        let mut items = Vec::new();
        #[cfg(windows)]
        items.push(
            item(
                "default-player",
                SettingField::render(|_, _, _| {
                    button("make-default-player")
                        .label("Make default player")
                        .small()
                        .on_click(|_, _, cx| {
                            let registered = crate::associations::is_registered();
                            cx.open_url(&crate::associations::default_apps_page(registered));
                        })
                }),
            )
            .description(
                "Opens Bitstream's page of Default apps in Windows Settings: Windows lets only you choose the default player, for each file type.",
            ),
        );
        #[cfg(not(windows))]
        items.push(
            item("default-player", SettingField::render(|_, _, _| div()))
                .description(DEFAULT_PLAYER_IN_FINDER),
        );
        if cfg!(windows) {
            let description = match &local.borrow().explorer_error {
                Some(error) => explorer_failed(error),
                None => "Play in Bitstream and Add to Bitstream on audio files. On Windows 11 they are under Show more options.".to_string(),
            };
            items.push(
                item(
                    "explorer-menu",
                    SettingField::switch(
                        {
                            let local = local.clone();
                            move |_| local.borrow().explorer_menu
                        },
                        {
                            let local = local.clone();
                            move |on, cx| {
                                set_explorer_menu(&local, on);
                                notify(&view, cx);
                            }
                        },
                    ),
                )
                .description(description),
            );
        }
        let info = item_info("formats");
        items.push(
            SettingItem::render(|_, _, cx| formats_list(cx))
                .id(SharedString::from(info.id))
                .keywords(info.keywords.iter().copied().chain([info.title])),
        );
        SettingPage::new("File types")
            .resettable(false)
            .group(SettingGroup::new().items(items))
    }

    fn about_page(&self, cx: &mut Context<Self>) -> SettingPage {
        let player = self.player.clone();
        let local = self.local.clone();
        let view = cx.entity().downgrade();
        let version = env!("CARGO_PKG_VERSION");
        let status = local.borrow().update.clone();
        let line = match &status {
            UpdateStatus::Idle => None,
            UpdateStatus::Checking => Some("Checking...".to_string()),
            UpdateStatus::UpToDate => Some(format!("Bitstream {version} is the latest version.")),
            UpdateStatus::Available(available) => {
                Some(format!("Bitstream {} is out.", available.version))
            }
            UpdateStatus::Downloading(version) => {
                Some(format!("Downloading Bitstream {version}..."))
            }
            UpdateStatus::Failed(line) => Some(line.clone()),
        };
        let updates = {
            let view = view.clone();
            let status = status.clone();
            SettingField::render(move |_, _, _| update_controls(&status, &view))
        };
        let mut updates = item("updates", updates);
        if let Some(line) = line {
            updates = updates.description(line);
        }
        let log_dir = self.player.read(cx).data_dir.clone();
        SettingPage::new("About").resettable(false).group(
            SettingGroup::new().items([
                item(
                    "version",
                    SettingField::render(move |_, _, cx| {
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("Bitstream {version}"))
                    }),
                ),
                updates,
                item(
                    "update-check",
                    SettingField::switch(
                        {
                            let player = player.clone();
                            move |cx| player.read(cx).settings.update_check
                        },
                        {
                            let player = player.clone();
                            move |on, cx| Self::change(&player, Change::UpdateCheck(on), cx)
                        },
                    ),
                )
                .description("Asks GitHub for a newer version when Bitstream starts. Nothing else goes online."),
                item(
                    "source",
                    SettingField::render(|_, _, _| {
                        button("open-source")
                            .label("github.com/Nickbur/bitstream")
                            .small()
                            .link()
                            .on_click(|_, _, cx| cx.open_url(REPOSITORY))
                    }),
                )
                .description("MIT or Apache-2.0."),
                item(
                    "licences",
                    SettingField::render(|_, _, _| {
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("open-licences")
                                    .label("Rust crates")
                                    .small()
                                    .on_click(|_, _, cx| {
                                        cx.open_url(&notices_url(CRATE_NOTICES));
                                    }),
                            )
                            .child(
                                button("open-native-licences")
                                    .label("Native libraries")
                                    .small()
                                    .on_click(|_, _, cx| {
                                        cx.open_url(&notices_url(NATIVE_NOTICES));
                                    }),
                            )
                    }),
                )
                .description(
                    "The licences of the code Bitstream is built with: the Rust crates in its binary, and the decoders and the MIDI sound bank beside it.",
                ),
                item(
                    "log",
                    SettingField::render(move |_, _, _| {
                        let log_dir = log_dir.clone();
                        button("open-log-folder")
                            .label("Open the log folder")
                            .small()
                            .on_click(move |_, _, cx| cx.open_with_system(&log_dir))
                    }),
                )
                .description("Bitstream writes what went wrong there. Nothing is sent anywhere."),
            ]),
        )
    }
}

/// Apply a player setting through the player's window, which Always on top
/// and the scale need.
fn apply_now(player: &Entity<Player>, change: Change, cx: &mut App) {
    let Some(handle) = player.read(cx).window_handle else {
        return;
    };
    let result = handle.update(cx, |_, window, cx| {
        player.update(cx, |player, cx| player.apply(change, window, cx));
    });
    if let Err(e) = result {
        log::warn!("cannot change the setting: {e}");
    }
}

/// Apply a hotkey change, if any, then register the player's hotkeys as the
/// settings now have them.
fn reload_hotkeys(player: &Entity<Player>, change: Option<Change>, cx: &mut App) {
    let player = player.clone();
    cx.defer(move |cx| {
        if let Some(change) = change {
            apply_now(&player, change, cx);
        }
        let bindings = player.read(cx).settings.hotkeys.clone();
        if cx.has_global::<Registry>() {
            cx.update_global::<Registry, _>(|registry, _| registry.load(&bindings));
        }
    });
}

/// A global hotkey's field: the combination, "Not set", or "Press a
/// combination" while it listens; a refusal or a combination another app
/// holds in `danger` under it.
fn hotkey_field(
    action: Action,
    focus: &FocusHandle,
    local: &Rc<RefCell<Local>>,
    view: &WeakEntity<SettingsWindow>,
    player: &Entity<Player>,
    cx: &App,
) -> impl IntoElement + use<> {
    let mac = cfg!(target_os = "macos");
    let (listening, refused) = {
        let local = local.borrow();
        let refused = local
            .refused
            .filter(|(refused, _)| *refused == action)
            .map(|(_, refusal)| refusal);
        (local.listening == Some(action), refused)
    };
    let current = player.read(cx).settings.hotkeys.get(action);
    let taken = !listening
        && cx
            .try_global::<Registry>()
            .is_some_and(|registry| registry.is_taken(action));
    let message = refused
        .or(taken.then_some(Refusal::Taken))
        .map(|refusal| refusal.message(mac));
    let (text, color) = match (listening, current) {
        (true, _) => ("Press a combination".to_string(), ACCENT),
        (false, Some(hotkey)) => (hotkeys::describe(&hotkey, mac), TEXT),
        (false, None) => ("Not set".to_string(), MUTED),
    };
    let view = view.clone();
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap_1()
        .child(
            div()
                .id(SharedString::from(format!("hotkey-field-{}", action.id())))
                .track_focus(focus)
                .min_w(rems(10.))
                .h(rems(1.75))
                .px_2()
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(hsla(if listening { ACCENT } else { INPUT }))
                .bg(cx.theme().background)
                .text_sm()
                .text_color(hsla(color))
                .cursor_pointer()
                .child(text)
                .on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.listen(action, window, cx));
                }),
        )
        .children(
            field_note(listening, message)
                .map(|(note, color)| div().text_xs().text_color(hsla(color)).child(note)),
        )
}

/// Send the pointer's own position as a move once the two frames after a
/// page switch are drawn, so every hover state is measured again (the
/// sidebar's faded label, BS31).
fn refresh_hover(window: &Window) {
    window.on_next_frame(|window, _| {
        window.on_next_frame(|window, cx| {
            let event = MouseMoveEvent {
                position: window.mouse_position(),
                pressed_button: None,
                modifiers: window.modifiers(),
            };
            window.dispatch_event(PlatformInput::MouseMove(event), cx);
        });
    });
}

/// What a waiting field says when nothing arrives: Windows hands a
/// combination another app registered to that app, so the field can't refuse
/// it (spec BS31, §7).
const WAITING_NOTE: &str = "If nothing shows, another app holds this combination";

/// The line under a hotkey field and its colour: a refusal in `danger`, else
/// the waiting note in `muted` while the field waits, else none.
fn field_note(listening: bool, refusal: Option<String>) -> Option<(String, u32)> {
    match refusal {
        Some(refusal) => Some((refusal, DANGER)),
        None if listening => Some((WAITING_NOTE.to_string(), MUTED)),
        None => None,
    }
}

/// The Settings window's scale for the player's: the same, but not below
/// 100%. Below it the component stacks each item's title over its control (a
/// page narrower than 480 px), and the text gets small (the 75% and 85%
/// steps).
pub(super) fn settings_scale(player: u16) -> u16 {
    player.max(100)
}

/// The work area of the screen `window` is on: without the taskbar and the
/// Dock.
pub(super) fn work_area(window: &Window, cx: &App) -> Option<Size<Pixels>> {
    let display = window.display(cx).or_else(|| cx.primary_display());
    display.map(|display| display.visible_bounds().size)
}

/// The scale a window of `design` units at 100% is drawn at: the player's
/// (`settings_scale`), made smaller where the work area `room` has no space
/// for it, so no part of the window lies off the screen.
pub(super) fn fitted_scale(player: u16, design: (f32, f32), room: Option<Size<Pixels>>) -> f32 {
    let scale = f32::from(settings_scale(player)) / 100.;
    room.map_or(scale, |room| {
        scale
            .min(f32::from(room.width) / design.0)
            .min(f32::from(room.height) / design.1)
    })
}

/// The window's size for the player's scale of `scale` percent on a screen
/// with `room`.
pub fn window_size(scale: u16, room: Option<Size<Pixels>>) -> Size<Pixels> {
    let scale = fitted_scale(scale, SIZE, room);
    size(px(SIZE.0 * scale), px(SIZE.1 * scale))
}

/// The animated tray icon's line in General: how to keep it in sight, and
/// when it stands still.
fn tray_description() -> &'static str {
    if cfg!(target_os = "macos") {
        "The menu bar icon shows the spectrum while music plays. It stands still with Reduce motion on."
    } else {
        "The tray icon shows the spectrum while music plays; pin it on the taskbar to see it. It stands still with animations turned off in Windows."
    }
}

/// The notices of the Rust crates compiled into the binary (`cargo about`).
const CRATE_NOTICES: &str = "THIRD-PARTY-NOTICES";
/// The notices of the native libraries and the MIDI sound bank that ship
/// beside the binary (spec 10, 14; `scripts/native-notices.mjs`).
const NATIVE_NOTICES: &str = "NATIVE-NOTICES";

/// A notices file of this exact version: both files ship with every package
/// too, but a link works for the portable and development builds alike (as
/// in Cronch).
fn notices_url(file: &str) -> String {
    format!("{REPOSITORY}/blob/v{}/{file}", env!("CARGO_PKG_VERSION"))
}

/// The system's output devices; a debug scenario adds one with a very long
/// name (spec 13).
fn output_devices() -> Vec<OutputDevice> {
    let list = devices::list();
    #[cfg(debug_assertions)]
    let list = [list, crate::scenario::devices()].concat();
    list
}

/// Launch at login couldn't be changed: why, and where the system keeps the
/// same switch.
fn autostart_failed(error: &str, mac: bool) -> String {
    let place = if mac {
        "System Settings, General, Login Items"
    } else {
        "Windows Settings, Apps, Startup"
    };
    format!("Couldn't change it: {error}. {place} has the same switch.")
}

/// The Explorer menu couldn't be changed.
fn explorer_failed(error: &str) -> String {
    format!("Couldn't change it: {error}. The log folder in About has the details.")
}

/// The update check failed: no network, or GitHub didn't answer.
fn check_failed(error: &str) -> String {
    format!("Couldn't check for updates: {error}. Try again later.")
}

/// The downloaded update didn't install; Check now offers it again.
fn install_failed(error: &str) -> String {
    format!("The update didn't install: {error}. Check now offers it again.")
}

/// Redraw the window after a change that isn't a player setting.
fn notify(view: &WeakEntity<SettingsWindow>, cx: &mut App) {
    let _ = view.update(cx, |_, cx| cx.notify());
}

fn set_autostart(local: &Rc<RefCell<Local>>, on: bool) {
    // A debug scenario leaves the system's login item alone (spec 13).
    if crate::config::sandboxed() {
        local.borrow_mut().autostart = on;
        return;
    }
    let result = if on {
        crate::autostart::enable()
    } else {
        crate::autostart::disable()
    };
    let mut local = local.borrow_mut();
    local.autostart_error = result.err().map(|e| {
        log::warn!("cannot change launch at login: {e:#}");
        e.to_string()
    });
    // The system's login item is the only record of it.
    local.autostart = crate::autostart::is_enabled();
}

/// macOS has no page for the default player: this is how it is chosen.
#[cfg(not(windows))]
pub(crate) const DEFAULT_PLAYER_IN_FINDER: &str = "In Finder, select an audio file, open Get Info, choose Bitstream under Open with and click Change All.";

#[cfg(windows)]
pub(crate) fn explorer_menu_on() -> bool {
    std::env::current_exe().is_ok_and(|exe| crate::explorer::is_installed(&exe))
}

#[cfg(not(windows))]
pub(crate) fn explorer_menu_on() -> bool {
    false
}

#[cfg(windows)]
fn set_explorer_menu(local: &Rc<RefCell<Local>>, on: bool) {
    // A debug scenario leaves the Explorer menu alone (spec 13).
    if crate::config::sandboxed() {
        local.borrow_mut().explorer_menu = on;
        return;
    }
    let result = match std::env::current_exe() {
        Ok(exe) if on => crate::explorer::install(&exe),
        Ok(_) => crate::explorer::remove(),
        Err(e) => Err(e.into()),
    };
    let mut local = local.borrow_mut();
    local.explorer_error = result.err().map(|e| {
        log::warn!("cannot change the Explorer menu: {e:#}");
        e.to_string()
    });
    local.explorer_menu = explorer_menu_on();
}

#[cfg(not(windows))]
fn set_explorer_menu(_: &Rc<RefCell<Local>>, _: bool) {}

/// Spec 10's table as text: what the full player plays.
const FORMATS: [(&str, &str); 7] = [
    (
        "Common",
        "MP3, AAC and M4A, FLAC, ALAC, Vorbis, Opus, WMA (Pro and Lossless too), APE, WavPack, Musepack, TTA, WAV, AIFF, DSD (DSF, DFF)",
    ),
    (
        "Surround and video",
        "AC3, E-AC3, DTS (DTS-HD MA too), TrueHD, the sound of video files",
    ),
    (
        "Trackers",
        "MOD, XM, S3M, IT, MPTM, MO3, 669, MED, OKT and the other tracker formats",
    ),
    (
        "Game consoles",
        "NSF, NSFE, SPC, SP2, GBS, VGM, VGZ, GYM, HES, KSS, AY, SAP",
    ),
    (
        "Game audio",
        "ADX, HCA, BRSTM, BCSTM, BFSTM, FSB, Wwise, XWB, AWB and the other formats vgmstream reads",
    ),
    (
        "MIDI",
        "MID, MIDI, KAR, RMI, played with the GeneralUser GS SoundFont",
    ),
    ("Playlists", "M3U, M3U8, PLS, CUE sheets; internet radio"),
];

fn formats_list(cx: &App) -> impl IntoElement + use<> {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().text_sm().child("Supported formats"))
        .children(FORMATS.iter().map(|(kind, formats)| {
            div()
                .flex()
                .flex_col()
                .text_sm()
                .child(div().text_color(cx.theme().muted_foreground).child(*kind))
                .child(*formats)
        }))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Not supported: SID, audio CDs, files with DRM."),
        )
}

/// The buttons beside Updates: Check now, or what to do with a version that
/// is out.
fn update_controls(status: &UpdateStatus, view: &WeakEntity<SettingsWindow>) -> AnyElement {
    let busy = matches!(
        status,
        UpdateStatus::Checking | UpdateStatus::Downloading(_)
    );
    let mut row = div().flex().gap_2();
    if let UpdateStatus::Available(available) = status {
        let page = update::release_page(&available.version);
        row = row.child(
            button("update-notes")
                .label("What's new")
                .small()
                .ghost()
                .on_click(move |_, _, cx| cx.open_url(&page)),
        );
        row = if update::install_kind() == Install::Installer {
            let available = available.as_ref().clone();
            let view = view.clone();
            row.child(
                button("update-install")
                    .label("Install and restart")
                    .small()
                    .primary()
                    .on_click(move |_, _, cx| {
                        let available = available.clone();
                        let _ = view.update(cx, |this, cx| this.install_update(available, cx));
                    }),
            )
        } else {
            // A portable copy or a build from source updates the way it was
            // installed; the release page has every download.
            let page = update::release_page(&available.version);
            row.child(
                button("update-download")
                    .label("Download")
                    .small()
                    .on_click(move |_, _, cx| cx.open_url(&page)),
            )
        };
    } else {
        let view = view.clone();
        row = row.child(
            button_when(!busy, "update-check-now")
                .label("Check now")
                .small()
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.check_for_update(cx));
                }),
        );
    }
    row.into_any_element()
}

impl SettingsWindow {
    /// Check now: ask the release feed off the window's thread.
    fn check_for_update(&mut self, cx: &mut Context<Self>) {
        self.local.borrow_mut().update = UpdateStatus::Checking;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async { update::check(&update::Feed::official(), env!("CARGO_PKG_VERSION")) });
        cx.spawn(
            async move |this: WeakEntity<SettingsWindow>, cx: &mut AsyncApp| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.local.borrow_mut().update = match result {
                        Ok(Some(available)) => UpdateStatus::Available(Box::new(available)),
                        Ok(None) => UpdateStatus::UpToDate,
                        Err(e) => {
                            log::warn!("update check failed: {e}");
                            UpdateStatus::Failed(check_failed(&e))
                        }
                    };
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Download and verify the update, start its installer, then quit the
    /// normal way so the playlist is saved before the files are replaced.
    fn install_update(&mut self, available: update::Available, cx: &mut Context<Self>) {
        self.local.borrow_mut().update = UpdateStatus::Downloading(available.version.clone());
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let bytes = update::download(&available)?;
            update::start_install(&available, bytes)
        });
        cx.spawn(
            async move |this: WeakEntity<SettingsWindow>, cx: &mut AsyncApp| match task.await {
                Ok(()) => {
                    log::info!("update installer started; quitting");
                    cx.update(|cx| cx.quit());
                }
                Err(e) => {
                    log::warn!("update install failed: {e}");
                    let _ = this.update(cx, |this, cx| {
                        this.local.borrow_mut().update =
                            UpdateStatus::Failed(install_failed(&e.to_string()));
                        cx.notify();
                    });
                }
            },
        )
        .detach();
    }
}

#[cfg(test)]
impl SettingsWindow {
    /// Show page `page` of the sidebar, as a click on it does.
    pub(crate) fn select_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.set_selected_index(
                gpui_kit::component::setting::SelectIndex {
                    page_ix: page,
                    group_ix: None,
                },
                cx,
            );
        });
        cx.notify();
    }

    /// A click on the hotkey field of `action`.
    pub(crate) fn listen_for(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.listen(action, window, cx);
    }

    pub(crate) fn listening(&self) -> Option<Action> {
        self.local.borrow().listening
    }

    /// The version About offers to install, if any.
    pub(crate) fn update_offered(&self) -> Option<String> {
        match &self.local.borrow().update {
            UpdateStatus::Available(available) => Some(available.version.clone()),
            _ => None,
        }
    }
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The scale (spec BS4) enlarges this window too: the component's
        // sizes are in rems.
        let scale = self.scale();
        window.set_rem_size(px(16. * scale));
        let font = cx.theme().font_family.clone();
        let pages = [
            self.general_page(cx),
            self.playback_page(),
            self.visualization_page(),
            self.keyboard_page(cx),
            self.file_types_page(cx),
            self.about_page(cx),
        ];
        let sidebar = StyleRefinement::default().bg(hsla(STRIP));
        div()
            .id("settings-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_family(font)
            .track_focus(&self.focus_handle)
            .key_context("SettingsWindow")
            .on_action(|_: &CloseSettings, window, _| window.remove_window())
            .child(self.title_strip(cx))
            .child(
                div().flex_1().min_h_0().child(
                    Settings::new("bitstream-settings")
                        .state(&self.state)
                        .sidebar_width(px(SIDEBAR_WIDTH * scale))
                        .sidebar_style(&sidebar)
                        .pages(pages.map(|page| page.icon(hand_over_row()))),
                ),
            )
    }
}

actions!(
    bitstream,
    [
        /// Esc in the Settings window closes it.
        CloseSettings
    ]
);

/// Esc closes the Settings window, once the search field has no use for it.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        CloseSettings,
        Some("SettingsWindow"),
    )]);
}

#[cfg(test)]
mod tests {
    use super::{
        CRATE_NOTICES, DANGER, FORMATS, ITEMS, MUTED, NATIVE_NOTICES, SIDEBAR_WIDTH, SIZE,
        WAITING_NOTE, autostart_failed, check_failed, explorer_failed, field_note, fitted_scale,
        install_failed, notices_url, output_devices, settings_scale, window_size,
    };
    use gpui_kit::{px, size};
    use std::path::Path;

    #[test]
    fn the_window_stays_at_100_percent_or_more_so_its_items_stay_side_by_side() {
        assert_eq!(settings_scale(85), 100);
        assert_eq!(settings_scale(75), 100);
        assert_eq!(settings_scale(150), 150);
        // gpui-component stacks a page 480 px wide or less.
        let page = SIZE.0 - SIDEBAR_WIDTH;
        assert!(page * f32::from(settings_scale(75)) / 100. > 480.);
        let at_85 = window_size(85, None);
        assert_eq!((f32::from(at_85.width), f32::from(at_85.height)), SIZE);
    }

    #[test]
    fn the_window_is_drawn_no_larger_than_the_work_area() {
        // 1920 x 1080 at Windows' 150% with its taskbar: 1280 x 672.
        let laptop = Some(size(px(1280.), px(672.)));
        for player in [150, 200] {
            let fitted = window_size(player, laptop);
            assert!((f32::from(fitted.height) - 672.).abs() < 0.01, "{fitted:?}");
            assert!(f32::from(fitted.width) < 1280., "in proportion: {fitted:?}");
        }
        assert_eq!(fitted_scale(100, SIZE, laptop), 1., "it fits as it is");
        assert_eq!(fitted_scale(200, SIZE, None), 2.);
        let narrow = Some(size(px(720.), px(2000.)));
        assert_eq!(fitted_scale(200, SIZE, narrow), 1., "the width holds too");
    }

    #[test]
    fn a_waiting_field_says_another_app_may_hold_the_keys_and_a_refusal_goes_first() {
        assert_eq!(
            field_note(true, None),
            Some((WAITING_NOTE.to_string(), MUTED))
        );
        assert_eq!(
            field_note(false, Some("Already set for Next".into())),
            Some(("Already set for Next".to_string(), DANGER))
        );
        assert_eq!(
            field_note(true, Some("Add Ctrl, Alt or Win".into())),
            Some(("Add Ctrl, Alt or Win".to_string(), DANGER))
        );
        assert_eq!(field_note(false, None), None);
    }

    /// The component's rule: every word typed, any case, inside the title or
    /// a keyword.
    fn search(query: &str) -> Vec<&'static str> {
        let query = query.to_lowercase();
        ITEMS
            .iter()
            .filter(|item| {
                item.title.to_lowercase().contains(&query)
                    || item
                        .keywords
                        .iter()
                        .any(|k| k.to_lowercase().contains(&query))
            })
            .map(|item| item.id)
            .collect()
    }

    #[test]
    fn hidden_keywords_find_the_setting_people_mean() {
        assert_eq!(search("headphones"), ["output-device"]);
        assert_eq!(search("startup"), ["launch-at-login"]);
        assert_eq!(search("bit-perfect"), ["exclusive-mode"]);
        assert_eq!(search("loudness"), ["replay-gain"]);
        assert_eq!(search("Right Click"), ["explorer-menu"]);
        assert_eq!(search("flac"), ["formats"]);
        assert_eq!(search("licence"), ["licences"]);
        assert_eq!(search("License"), ["licences"]);
        assert!(search("github").contains(&"source"));
        assert!(search("zoom").contains(&"scale"));
        assert!(search("notification").contains(&"track-card"));
        assert!(search("oscilloscope").contains(&"vis-mode"));
    }

    #[test]
    fn every_item_has_a_unique_id_and_some_keywords() {
        let mut ids: Vec<&str> = ITEMS.iter().map(|item| item.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ITEMS.len());
        for item in ITEMS {
            assert!(!item.keywords.is_empty(), "{}", item.id);
            assert!(
                item.keywords.iter().all(|k| *k == k.to_lowercase()),
                "{}",
                item.id
            );
        }
    }

    #[test]
    fn every_global_hotkey_has_its_item_and_is_found_as_one() {
        for action in crate::hotkeys::Action::ALL {
            let id = format!("hotkey-{}", action.id());
            let item = ITEMS.iter().find(|item| item.id == id).expect("listed");
            assert_eq!(item.title, action.label());
        }
        let found = search("hotkey");
        for action in crate::hotkeys::Action::ALL {
            assert!(found.contains(&format!("hotkey-{}", action.id()).as_str()));
        }
        assert!(found.contains(&"hotkey-reset"));
        assert!(search("background").contains(&"hotkey-show-window"));
        assert_eq!(search("reset"), ["hotkey-reset"]);
    }

    #[test]
    fn the_notices_links_name_this_version() {
        for file in [CRATE_NOTICES, NATIVE_NOTICES] {
            assert_eq!(
                notices_url(file),
                format!(
                    "https://github.com/Nickbur/bitstream/blob/v{}/{file}",
                    env!("CARGO_PKG_VERSION")
                )
            );
            // The file the link points at is the one in the repository.
            assert!(Path::new(env!("CARGO_MANIFEST_DIR")).join(file).is_file());
        }
    }

    #[test]
    fn the_formats_list_covers_spec_10_and_is_searchable() {
        let text: String = FORMATS.iter().map(|(_, formats)| *formats).collect();
        for format in [
            "MP3", "FLAC", "Opus", "DSD", "TrueHD", "MOD", "NSF", "MIDI", "CUE",
        ] {
            assert!(text.contains(format), "{format}");
            assert!(
                search(&format.to_lowercase()).contains(&"formats"),
                "{format}"
            );
        }
    }

    #[test]
    fn a_failed_switch_or_update_says_where_to_go_next() {
        assert_eq!(
            autostart_failed("access is denied", false),
            "Couldn't change it: access is denied. Windows Settings, Apps, Startup has the same switch."
        );
        assert!(autostart_failed("denied", true).contains("System Settings, General, Login Items"));
        assert!(explorer_failed("denied").ends_with("The log folder in About has the details."));
        assert_eq!(
            check_failed("no connection"),
            "Couldn't check for updates: no connection. Try again later."
        );
        assert_eq!(
            install_failed("the signature doesn't match"),
            "The update didn't install: the signature doesn't match. Check now offers it again."
        );
    }

    #[test]
    fn outside_a_scenario_only_the_system_s_devices_are_listed() {
        assert!(
            output_devices()
                .iter()
                .all(|device| !device.id.starts_with("bitstream-scenario"))
        );
    }
}
