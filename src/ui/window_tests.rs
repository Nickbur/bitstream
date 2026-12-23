//! The player window off screen (spec 14, owner's choice E4-G1): GPUI's test
//! platform opens the real window, with its real engine at zero volume,
//! without showing anything; the tests press its keys and buttons where the
//! layout puts them and read what it shows. The OS-level parts (the native
//! menus, hiding to the tray, the file dialogs) have no window to act on here
//! and return at once; the file dialogs are never opened.

use super::app::{
    CloseBar, CycleRepeat, FindTrack, Next, OpenFileInfo, OpenSettings, OpenUrl, Pause, Play,
    PlayPause, Previous, QueueTracks, Quit, RemoveTracks, ScaleDown, ScaleReset, ScaleUp, SeekBack,
    SeekForward, SelectAllTracks, Stop, ToggleAlwaysOnTop, ToggleShuffle, VolumeDown, VolumeUp,
};
use super::card::{Card, card_text};
use super::equalizer::{PresetAction, PresetCommand};
use super::layout;
use super::playlist_ops::{ListAction, ListCommand};
use super::settings_window::{Change, SettingsWindow};
use super::tag_window::TagWindow;
use super::vis_menu::SetVis;
use super::widgets::probes;
use super::{Bar, Player};
use crate::audio::{Status, fixtures};
use crate::inbox::Playback;
use crate::instance::Open;
use crate::playlist::{CopyText, Repeat, SortKey};
use crate::settings::Settings;
use crate::vis::VisSettings;
use gpui_kit::{
    AppContext as _, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, point, px,
};
use std::path::PathBuf;
use std::sync::MutexGuard;
use std::time::Duration;

mod from_outside;

/// A data folder of one test, deleted at the end.
pub(crate) struct Folder(pub PathBuf);

impl Folder {
    pub(crate) fn new(name: &str) -> Folder {
        let dir =
            std::env::temp_dir().join(format!("bitstream-window-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp folder");
        Folder(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A short tone file the tests' FFmpeg writes, with tags.
fn tone(name: &str, title: &str) -> PathBuf {
    let mut args = fixtures::tone(44_100, 30.);
    for part in [
        "-metadata",
        &format!("title={title}"),
        "-metadata",
        "artist=Kalyna Drift",
        "-metadata",
        "album=Podil at Six",
        "-c:a",
        "flac",
    ] {
        args.push(part.to_string());
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    fixtures::make(name, &args)
}

/// The player window of one test, its data folder and the machine's output
/// device, which the window's engine opens (silent).
pub(crate) struct Window {
    pub player: Entity<Player>,
    pub cx: VisualTestContext,
    _app: TestAppContext,
    _folder: Folder,
    _device: MutexGuard<'static, ()>,
}

impl Window {
    /// Open the player window on a fresh data folder named `name`.
    pub(crate) fn open(name: &str, settings: Settings) -> Window {
        Window::open_with(name, settings, false)
    }

    /// The player inside the component library's root view, as the real
    /// window has it: the root carries the layer text selection needs.
    fn open_in_root(name: &str, settings: Settings) -> Window {
        Window::open_with(name, settings, true)
    }

    fn open_with(name: &str, settings: Settings, in_root: bool) -> Window {
        Window::open_prepared(name, settings, in_root, |_| {})
    }

    /// `prepare` puts files into the data folder before the player starts,
    /// as a playlist saved by an earlier run.
    fn open_prepared(
        name: &str,
        settings: Settings,
        in_root: bool,
        prepare: impl FnOnce(&std::path::Path),
    ) -> Window {
        let device = fixtures::device();
        let folder = Folder::new(name);
        prepare(&folder.0);
        let mut app = TestAppContext::single();
        app.update(|cx| {
            gpui_kit::init(cx);
            super::theme::apply(cx);
            super::app::bind_keys(cx);
            super::settings_window::bind_keys(cx);
        });
        let data = folder.0.clone();
        let built = std::rc::Rc::new(std::cell::RefCell::new(None));
        let slot = built.clone();
        let mut cx = if in_root {
            let handle = app.add_window(move |window, cx| {
                let player = cx.new(|cx| Player::new(window, cx, settings, data, true, false));
                *slot.borrow_mut() = Some(player.clone());
                gpui_kit::base::Root::new(player, window, cx)
            });
            VisualTestContext::from_window(*handle, &app)
        } else {
            let handle = app
                .add_window(move |window, cx| Player::new(window, cx, settings, data, true, false));
            *slot.borrow_mut() = Some(handle.root(&mut app).expect("the player view"));
            VisualTestContext::from_window(*handle, &app)
        };
        let player = built.borrow_mut().take().expect("the player view");
        // The guide for AI agents goes into the test's folder, never the
        // real home.
        let home = folder.0.join("home");
        // The system's Reduce motion is on for some machines the tests run on;
        // a window under test moves unless a test turns motion down itself.
        player.update(&mut cx, |player, _| {
            player.home = Some(home);
            player.read_reduce_motion = || false;
            player.reduce_motion = false;
        });
        let mut window = Window {
            player,
            cx,
            _app: app,
            _folder: folder,
            _device: device,
        };
        window.settle();
        window
    }

    /// Silent settings: the engine plays at zero volume.
    pub(crate) fn silent() -> Settings {
        Settings {
            volume: 0.,
            ..Settings::default()
        }
    }

    /// Let every pending task and redraw run.
    pub(crate) fn settle(&mut self) {
        self.cx.run_until_parked();
    }

    /// Let the engine work for a moment, then take what it reports.
    fn wait(&mut self, millis: u64) {
        std::thread::sleep(Duration::from_millis(millis));
        self.player.update(&mut self.cx, |player, cx| {
            player.take_engine_events(cx);
            cx.notify();
        });
        self.settle();
    }

    pub(crate) fn act(&mut self, action: impl gpui_kit::Action) {
        self.cx.dispatch_action(action);
        self.settle();
    }

    /// A click at a point in design units of the window at 100%.
    pub(crate) fn click(&mut self, x: f32, y: f32) {
        self.cx.simulate_click(at(x, y), Modifiers::none());
        self.settle();
    }

    fn right_click(&mut self, x: f32, y: f32) {
        self.cx
            .simulate_mouse_down(at(x, y), MouseButton::Right, Modifiers::none());
        self.cx
            .simulate_mouse_up(at(x, y), MouseButton::Right, Modifiers::none());
        self.settle();
    }

    fn double_click(&mut self, x: f32, y: f32) {
        use gpui_kit::{MouseDownEvent, MouseUpEvent};
        for click_count in [1, 2] {
            self.cx.simulate_event(MouseDownEvent {
                position: at(x, y),
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count,
                first_mouse: false,
            });
            self.cx.simulate_event(MouseUpEvent {
                position: at(x, y),
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count,
            });
        }
        self.settle();
    }

    /// A press at one point, a move to another with the button held, and
    /// the release there.
    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        use gpui_kit::MouseMoveEvent;
        self.cx
            .simulate_mouse_down(at(from.0, from.1), MouseButton::Left, Modifiers::none());
        self.cx.simulate_event(MouseMoveEvent {
            position: at(to.0, to.1),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        });
        self.cx
            .simulate_mouse_up(at(to.0, to.1), MouseButton::Left, Modifiers::none());
        self.settle();
    }

    fn hover(&mut self, x: f32, y: f32) {
        use gpui_kit::MouseMoveEvent;
        self.cx.simulate_event(MouseMoveEvent {
            position: at(x, y),
            pressed_button: None,
            modifiers: Modifiers::none(),
        });
        self.settle();
    }

    /// Draw the window now, so a scroll asked for takes effect.
    fn draw(&mut self) {
        self.update(|_, _, cx| cx.notify());
    }

    pub(crate) fn read<R>(&mut self, read: impl FnOnce(&Player) -> R) -> R {
        self.player.read_with(&self.cx, |player, _| read(player))
    }

    pub(crate) fn update<R>(
        &mut self,
        update: impl FnOnce(&mut Player, &mut gpui_kit::Window, &mut gpui_kit::Context<Player>) -> R,
    ) -> R {
        let result = self.player.update_in(&mut self.cx, update);
        self.settle();
        result
    }

    /// Files added at the end of the playlist, the first playing when `play`.
    fn add(&mut self, files: Vec<PathBuf>, play: bool) {
        self.update(|player, _, cx| player.open(Open { files, play }, cx));
        // Finding the files runs on the background executor.
        for _ in 0..50 {
            if self.read(|player| player.adding.is_none()) {
                break;
            }
            self.wait(20);
        }
        self.finish_reading();
    }

    /// Let the background reader fill in the rows' tags, as the player's
    /// tick would.
    pub(crate) fn finish_reading(&mut self) {
        for _ in 0..200 {
            self.update(|player, _, cx| player.drive_reader(cx));
            if self.read(|player| player.playlist.unread_count() == 0) {
                return;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

/// A point of the window in design units at 100%.
fn at(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

/// The centre of a transport button: Previous, Play, Pause, Stop, Next.
fn transport(i: usize) -> (f32, f32) {
    let x = layout::PREVIOUS_X + i as f32 * (layout::BUTTON.0 + 2.) + layout::BUTTON.0 / 2.;
    (x, main_y(layout::BUTTONS_Y + layout::BUTTON.1 / 2.))
}

/// A y of the main section, from the window's top.
fn main_y(y: f32) -> f32 {
    layout::STRIP_HEIGHT + y
}

/// A y of the section under the main one (the playlist, or the equalizer
/// over it).
fn section_y(y: f32) -> f32 {
    layout::SECTIONS_TOP + y
}

/// Three tone files of the tests' FFmpeg.
fn three_tones() -> Vec<PathBuf> {
    vec![
        tone("window-one.flac", "First Light"),
        tone("window-two.flac", "Late Trams"),
        tone("window-three.flac", "Podil at Six"),
    ]
}

#[test]
fn the_keys_play_pause_stop_and_move_between_tracks() {
    let mut window = Window::open("keys", Window::silent());
    window.add(three_tones(), true);
    window.wait(300);
    assert_eq!(window.read(|player| player.playlist.len()), 3);
    assert!(window.read(|player| player.track.is_some()));
    for action in [
        &Pause as &dyn gpui_kit::Action,
        &PlayPause,
        &PlayPause,
        &Next,
        &Previous,
        &SeekForward,
        &SeekBack,
        &VolumeUp,
        &VolumeDown,
        &Stop,
        &PlayPause,
        &Play,
    ] {
        let action = action.boxed_clone();
        window
            .cx
            .update(|window, cx| window.dispatch_action(action, cx));
        window.settle();
    }
    window.wait(200);
    // On a machine without an audio output the engine reads the short
    // tones through at once and finds itself stopped (as a build server
    // does); the keys are checked where a track really plays.
    let playing = window.read(|player| player.engine.output_rate()) > 0;
    if playing {
        assert_ne!(
            window.read(|player| player.engine.status()),
            Status::Stopped
        );
    }
    // The letters of the window (spec 7) reach the same actions.
    window.cx.simulate_keystrokes("c");
    window.settle();
    window.cx.simulate_keystrokes("x b z v");
    window.settle();
    window.wait(100);
    assert_eq!(
        window.read(|player| player.engine.status()),
        Status::Stopped
    );
}

#[test]
fn shuffle_repeat_scale_and_the_sections_answer_their_keys() {
    let mut window = Window::open("modes", Window::silent());
    window.act(ToggleShuffle);
    assert!(window.read(|player| player.settings.shuffle));
    window.act(CycleRepeat);
    window.act(CycleRepeat);
    assert_eq!(window.read(|player| player.settings.repeat), Repeat::One);
    window.act(CycleRepeat);
    window.act(ScaleUp);
    assert!(window.read(|player| player.settings.scale) > 100);
    window.act(ScaleDown);
    window.act(ScaleDown);
    window.act(ScaleReset);
    assert_eq!(window.read(|player| player.settings.scale), 100);
    window.act(ToggleAlwaysOnTop);
    assert!(window.read(|player| player.settings.always_on_top));
    window.act(ToggleAlwaysOnTop);
    // Close hides the window to the tray: without an OS window here, nothing
    // to hide. (GPUI's test window can't be minimized, so Minimize isn't
    // pressed; on macOS hiding is the app's own, which the test platform
    // doesn't do either.)
    #[cfg(windows)]
    window.act(super::app::HideWindow);
    window.act(SetVis(VisSettings::default()));
}

#[test]
fn the_main_sections_controls_take_clicks() {
    let mut window = Window::open("clicks", Window::silent());
    window.add(three_tones(), false);
    // Play, then Pause, Next, Previous, Stop.
    for i in [1, 2, 4, 0, 3, 1] {
        let (x, y) = transport(i);
        window.click(x, y);
    }
    window.wait(200);
    assert!(window.read(|player| player.track.is_some()));
    // Shuffle and Repeat.
    let y = transport(0).1;
    window.click(layout::SHUFFLE_X + 15., y);
    assert!(window.read(|player| player.settings.shuffle));
    window.click(layout::REPEAT_X + 15., y);
    assert_eq!(window.read(|player| player.settings.repeat), Repeat::All);
    // The seek bar, the volume wedge and the balance scale.
    window.click(
        layout::SEEK.0 + layout::SEEK.2 / 2.,
        main_y(layout::SEEK.1 + 6.),
    );
    window.drag(
        (layout::VOLUME.0 + 20., main_y(layout::VOLUME.1 + 11.)),
        (layout::VOLUME.0 + 2., main_y(layout::VOLUME.1 + 11.)),
    );
    window.drag(
        (layout::BALANCE.0 + 32., main_y(layout::BALANCE.1 + 11.)),
        (layout::BALANCE.0 + 10., main_y(layout::BALANCE.1 + 11.)),
    );
    assert!(window.read(|player| player.settings.balance) < 0.);
    // The clock switches to the time left; the visualization cycles.
    window.click(
        layout::LEFT_GLASS.0 + layout::CLOCK.0 + 30.,
        main_y(layout::LEFT_GLASS.1 + layout::CLOCK.1 + 10.),
    );
    for _ in 0..3 {
        window.click(
            layout::LEFT_GLASS.0 + layout::VIS.0 + 70.,
            main_y(layout::LEFT_GLASS.1 + layout::VIS.1 + 18.),
        );
    }
    window.right_click(
        layout::LEFT_GLASS.0 + layout::VIS.0 + 70.,
        main_y(layout::LEFT_GLASS.1 + layout::VIS.1 + 18.),
    );
    window.hover(
        layout::RIGHT_GLASS.0 + 50.,
        main_y(layout::RIGHT_GLASS.1 + 15.),
    );
    // The title strip: the menu and Minimize.
    window.click(16., 12.);
    // EQ and PL.
    window.click(layout::EQ_TOGGLE_X + 15., y);
    assert!(window.read(|player| player.settings.show_equalizer));
    window.click(layout::PL_TOGGLE_X + 15., y);
    assert!(!window.read(|player| player.settings.show_playlist));
    window.click(layout::PL_TOGGLE_X + 15., y);
    window.click(layout::EQ_TOGGLE_X + 15., y);
    window.act(Stop);
}

#[test]
fn the_equalizer_takes_its_switches_sliders_and_presets() {
    let mut window = Window::open(
        "equalizer",
        Settings {
            show_equalizer: true,
            ..Window::silent()
        },
    );
    window.add(vec![tone("window-eq.flac", "Steppe Run")], true);
    let row = section_y(layout::EQ_ON.1 + 10.);
    // On, then off and on again; Auto on.
    window.click(layout::EQ_ON.0 + 15., row);
    window.click(layout::EQ_ON.0 + 15., row);
    window.click(layout::EQ_AUTO.0 + 20., row);
    assert!(window.read(|player| player.eq.auto));
    // The presets button (a native menu, nothing to show here) and its
    // commands.
    window.click(layout::EQ_PRESETS.0 + 30., row);
    window.act(PresetAction(PresetCommand::Load("Rock".to_string())));
    let slider_top = section_y(layout::EQ_SLIDER_TOP);
    // A band dragged up, the preamp down, a double click back to zero.
    let band = layout::EQ_BAND_X + layout::EQ_SLIDER_WIDTH / 2.;
    window.drag((band, slider_top + 31.), (band, slider_top + 5.));
    let preamp = layout::EQ_PREAMP_X + layout::EQ_SLIDER_WIDTH / 2.;
    window.drag((preamp, slider_top + 31.), (preamp, slider_top + 55.));
    window.double_click(band, slider_top + 20.);
    window.act(PresetAction(PresetCommand::Save));
    assert_eq!(
        window.read(|player| player.bar.clone()),
        Some(Bar::PresetName(None))
    );
    window.cx.simulate_input("Night Walk");
    window.cx.simulate_keystrokes("enter");
    window.settle();
    assert!(window.read(|player| player.eq.presets.iter().any(|p| p.name == "Night Walk")));
    window.act(PresetAction(PresetCommand::Rename(
        "Night Walk".to_string(),
    )));
    window.cx.simulate_input(" Home");
    window.cx.simulate_keystrokes("enter");
    window.settle();
    // A name taken by a built-in preset is refused with a line.
    window.act(PresetAction(PresetCommand::Save));
    window.cx.simulate_input("Rock");
    window.cx.simulate_keystrokes("enter");
    window.settle();
    window.act(CloseBar);
    window.act(PresetAction(PresetCommand::Delete(
        "Night Walk Home".to_string(),
    )));
    window.act(PresetAction(PresetCommand::Reset));
    window.act(Stop);
}

#[test]
fn the_playlist_selects_searches_queues_and_runs_its_commands() {
    let mut window = Window::open("playlist", Window::silent());
    let files = three_tones();
    window.add(files.clone(), false);
    let row = |k: usize| section_y(layout::PL_LIST_TOP + 9. + 18. * k as f32);
    // A click selects, Ctrl and Shift extend, a double click plays.
    window.click(100., row(0));
    window
        .cx
        .simulate_click(at(100., row(2)), Modifiers::control());
    window.settle();
    window
        .cx
        .simulate_click(at(100., row(1)), Modifiers::shift());
    window.settle();
    window.double_click(100., row(1));
    window.wait(150);
    assert!(window.read(|player| player.track.is_some()));
    window.right_click(100., row(0));
    window.hover(120., row(2));
    // The keys of the list.
    window.act(SelectAllTracks);
    window.act(QueueTracks);
    window.act(QueueTracks);
    window.act(FindTrack);
    assert_eq!(window.read(|player| player.bar.clone()), Some(Bar::Search));
    window.cx.simulate_input("trams");
    window.settle();
    assert_eq!(window.read(|player| player.view.len()), 1);
    window.cx.simulate_keystrokes("enter");
    window.settle();
    window.act(OpenUrl);
    window.cx.simulate_input("not an address");
    window.cx.simulate_keystrokes("enter");
    window.settle();
    window.act(CloseBar);
    // The menus' commands (the file dialogs aside).
    for command in [
        ListCommand::SelectAll,
        ListCommand::InvertSelection,
        ListCommand::SelectNone,
        ListCommand::Sort(SortKey::Title),
        ListCommand::Sort(SortKey::FileName),
        ListCommand::Sort(SortKey::Path),
        ListCommand::ShuffleList,
        ListCommand::Reverse,
        ListCommand::SelectAll,
        ListCommand::Queue,
        ListCommand::FileInfo,
        ListCommand::Play,
        ListCommand::AddUrl,
        ListCommand::RemoveMissing,
    ] {
        window.act(ListAction(command));
    }
    window.act(CloseBar);
    // The bottom buttons open their native menus.
    let buttons = section_y(window.read(|player| player.settings.playlist_height) - 19.);
    let mut x = layout::PL_X;
    for (_, width) in layout::PL_BUTTONS {
        window.click(x + width / 2., buttons);
        x += width + layout::PL_BUTTON_GAP;
    }
    // The playlist's edge stretches it.
    let edge = section_y(window.read(|player| player.settings.playlist_height) - 2.);
    window.drag((200., edge), (200., edge + 40.));
    window.act(ListAction(ListCommand::SelectAll));
    window.act(ListAction(ListCommand::DeleteFromDisk));
    window.act(ListAction(ListCommand::RemoveUnselected));
    window.act(RemoveTracks);
    window.act(ListAction(ListCommand::Clear));
    assert_eq!(window.read(|player| player.playlist.len()), 0);
    // The files are still there: nothing was moved to the Recycle Bin.
    assert!(files.iter().all(|file| file.is_file()));
}

/// A newer version the check at launch found waits in Settings, About,
/// ready to install, instead of only in the log (spec 12).
#[test]
fn a_version_found_at_launch_is_offered_in_about() {
    let mut window = Window::open("update-found", Window::silent());
    window.update(|player, _, _| player.update_found = Some(crate::update::tests::found()));
    window.act(OpenSettings);
    let handle = window
        .read(|player| player.settings_window)
        .expect("the Settings window is open");
    let mut cx = VisualTestContext::from_window(handle, &window.cx);
    let settings = cx
        .update(|window, cx| {
            gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<SettingsWindow>()
        })
        .expect("a Settings window");
    assert_eq!(
        settings.read_with(&cx, |settings, _| settings.update_offered()),
        Some("1.2.0".to_string())
    );
}

#[test]
fn the_settings_window_opens_shows_every_page_and_applies_changes() {
    let mut window = Window::open("settings", Window::silent());
    window.act(OpenSettings);
    let handle = window
        .read(|player| player.settings_window)
        .expect("the Settings window is open");
    let mut cx = VisualTestContext::from_window(handle, &window.cx);
    // gpui_kit::open_window puts the view inside the component library's
    // root view.
    let settings = cx
        .update(|window, cx| {
            gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<SettingsWindow>()
        })
        .expect("a Settings window");
    for page in 0..6 {
        settings.update(&mut cx, |settings, cx| settings.select_page(page, cx));
        cx.run_until_parked();
    }
    for change in [
        Change::TrackCard(crate::settings::TrackCard::Off),
        Change::TrayAnimation(false),
        Change::Resume(false),
        Change::UpdateCheck(false),
        Change::ReplayGain(crate::settings::ReplayGain::Album),
        Change::Vis(VisSettings::default()),
        Change::Scale(125),
        Change::AlwaysOnTop(true),
        Change::OutputDevice(None),
        Change::ResetHotkeys,
    ] {
        window.update(|player, window, cx| player.apply(change, window, cx));
    }
    assert_eq!(
        window.read(|player| player.settings.track_card),
        crate::settings::TrackCard::Off
    );
    assert_eq!(window.read(|player| player.settings.scale), 125);
    // A hotkey field takes a combination, refuses one without Ctrl, Alt or
    // Win, clears with Backspace and stops listening with Esc (spec 7).
    use crate::hotkeys::Action;
    let listen = |cx: &mut VisualTestContext, action: Action| {
        settings.update_in(cx, |settings, window, cx| {
            settings.listen_for(action, window, cx)
        });
        cx.run_until_parked();
    };
    listen(&mut cx, Action::Stop);
    assert_eq!(
        settings.read_with(&cx, |s, _| s.listening()),
        Some(Action::Stop)
    );
    cx.simulate_keystrokes("ctrl-alt-s");
    cx.run_until_parked();
    assert_eq!(settings.read_with(&cx, |s, _| s.listening()), None);
    window.settle();
    assert!(window.read(|player| player.settings.hotkeys.get(Action::Stop).is_some()));
    listen(&mut cx, Action::VolumeUp);
    cx.simulate_keystrokes("shift-u");
    cx.run_until_parked();
    listen(&mut cx, Action::Stop);
    cx.simulate_keystrokes("backspace");
    cx.run_until_parked();
    window.settle();
    assert!(window.read(|player| player.settings.hotkeys.get(Action::Stop).is_none()));
    listen(&mut cx, Action::ShowWindow);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(settings.read_with(&cx, |s, _| s.listening()), None);
    // Opening it again brings the open one up.
    window.act(OpenSettings);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
}

/// What the pointer looks like at a point of a window: an arrow when nobody
/// says.
fn pointer(cx: &mut VisualTestContext, x: f32, y: f32) -> String {
    cx.simulate_mouse_move(at(x, y), None, Modifiers::none());
    cx.run_until_parked();
    let id = cx.update(|window, _| window.window_handle().window_id().as_u64());
    let state = cx.read(gpui_kit::App::debug_state);
    let windows = state["windows"].as_array().expect("a list of windows");
    let this = windows.iter().find(|window| window["id"] == id);
    let style = this.expect("this window")["cursor_style"].as_str();
    style.unwrap_or("Arrow").to_string()
}

/// Where the hand begins and ends on the way down a window.
fn hands_down(cx: &mut VisualTestContext, x: f32) -> Vec<(f32, f32)> {
    const STEP: f32 = 2.;
    let height = cx.update(|window, _| f32::from(window.viewport_size().height));
    let mut hands: Vec<(f32, f32)> = Vec::new();
    let mut y = layout::STRIP_HEIGHT;
    while y < height {
        if pointer(cx, x, y) == "PointingHand" {
            match hands.last_mut() {
                Some((_, end)) if *end == y => *end = y + STEP,
                _ => hands.push((y, y + STEP)),
            }
        }
        y += STEP;
    }
    hands
}

#[test]
fn the_pointer_is_a_hand_over_what_can_be_pressed() {
    const HAND: &str = "PointingHand";
    let mut window = Window::open("hand", Window::silent());
    window.update(|player, _, cx| {
        player.playlist.append(crate::playlist::test_entries(3));
        player.refresh_view(cx);
    });
    window.draw();
    let (top, ..) = list_place(&mut window);
    let (play_x, play_y) = transport(1);
    let cx = &mut window.cx;
    assert_eq!(pointer(cx, play_x, play_y), HAND, "Play");
    assert_eq!(pointer(cx, 60., top + 4.), HAND, "a track");
    let strip = layout::STRIP_HEIGHT / 2.;
    assert_eq!(pointer(cx, 10., strip), HAND, "the menu");
    assert_eq!(pointer(cx, 200., strip), "Arrow", "the title strip");
    assert_eq!(pointer(cx, layout::WIDTH - 10., strip), "Arrow", "close");

    window.act(OpenSettings);
    let handle = window
        .read(|player| player.settings_window)
        .expect("the Settings window is open");
    let mut cx = VisualTestContext::from_window(handle, &window.cx);
    let menu = hands_down(&mut cx, 40.);
    assert_eq!(menu.len(), 6, "the pages: {menu:?}");
    let fields = hands_down(&mut cx, 690.);
    assert!(fields.len() > 2, "the switches and choices: {fields:?}");
    let (top, end) = menu[4];
    cx.simulate_click(at(40., (top + end) / 2.), Modifiers::none());
    cx.run_until_parked();
    let others = hands_down(&mut cx, 690.);
    assert_ne!(others, fields, "a press goes through to the page");
}

/// The window's top edge stretches the playlist both ways under the resize
/// pointer and covers the strip's drag area only along the top (spec 2,
/// BS66). With the playlist hidden the window keeps its height: no edge.
#[test]
fn the_top_edge_stretches_the_playlist_up_and_down() {
    let mut window = Window::open("top-edge", Window::silent());
    window.draw();
    let edge = layout::PL_GRIP / 2.;
    let first = window.read(|player| player.settings.playlist_height);
    let cx = &mut window.cx;
    assert_eq!(pointer(cx, 200., edge), "ResizeUpDown", "the top edge");
    let strip = layout::STRIP_HEIGHT / 2.;
    assert_eq!(pointer(cx, 200., strip), "Arrow", "the strip under it");

    window.drag((200., edge), (200., edge - 40.));
    assert_eq!(
        window.read(|player| player.settings.playlist_height),
        first + 40.,
        "up: taller"
    );
    // The test window takes a new size into its bounds but tells nobody.
    let tall = window
        .cx
        .update(|window, _| f32::from(window.bounds().size.height));
    assert_eq!(tall, layout::SECTIONS_TOP + first + 40., "the window grew");
    window.drag((200., edge), (200., edge + 60.));
    let shorter = first - 20.;
    assert_eq!(
        window.read(|player| player.settings.playlist_height),
        shorter,
        "down: shorter"
    );
    assert!(window.read(|player| player.drag.is_none()));
    let saved = window.read(|player| Settings::load(&player.settings_path));
    assert_eq!(
        saved.playlist_height, shorter,
        "saved as the button came up"
    );

    let buttons = main_y(layout::BUTTONS_Y + layout::BUTTON.1 / 2.);
    window.click(layout::PL_TOGGLE_X + 15., buttons);
    assert!(!window.read(|player| player.settings.show_playlist));
    assert_eq!(pointer(&mut window.cx, 200., edge), "Arrow", "no edge");
    window.drag((200., edge), (200., edge - 40.));
    assert_eq!(
        window.read(|player| player.settings.playlist_height),
        shorter,
        "nothing to stretch"
    );
}

#[test]
fn a_button_of_file_info_has_the_hand_once_it_can_be_pressed() {
    let mut window = Window::open_in_root("hand-tags", Window::silent());
    open_tags_for(
        &mut window,
        &[tagged("hand.flac", "First Light", "Kalyna Drift")],
    );
    let (mut cx, _) = tag_window(&mut window);
    let hands = |cx: &mut VisualTestContext| {
        let size = cx.update(|window, _| window.viewport_size());
        let row = f32::from(size.height) - 20.;
        let across = (0..f32::from(size.width) as i32).step_by(4);
        across
            .filter(|x| pointer(cx, *x as f32, row) == "PointingHand")
            .count()
    };
    let before = hands(&mut cx);
    assert!(before > 0, "Close");
    type_tag(&mut window, "Title", "Second Light");
    assert!(hands(&mut cx) > before, "Save");
}

#[test]
fn the_window_tells_the_outside_what_plays_and_takes_its_requests() {
    let mut window = Window::open(
        "outside",
        Settings {
            resume: true,
            ..Window::silent()
        },
    );
    window.add(vec![tone("window-outside.flac", "Kyiv Rain")], true);
    window.wait(200);
    let (tooltip, playing) = window.read(|player| player.tray_state());
    assert!(tooltip.contains("Kyiv Rain"));
    assert!(playing);
    let outside = window.read(|player| player.outside());
    assert!(outside.card.is_some());
    for playback in [
        Playback::Pause,
        Playback::Play,
        Playback::PlayPause,
        Playback::PlayPause,
        Playback::VolumeUp,
        Playback::VolumeDown,
        Playback::Next,
        Playback::Previous,
        Playback::Stop,
    ] {
        window.update(|player, _, cx| player.playback(playback, cx));
    }
    window.update(|player, _, _| {
        player.save_resume();
        player.resume_last();
    });
    window.update(|player, window, cx| player.window_moved(window, cx));
    window.update(|player, _, _| player.save_position_if_due());
    window.update(|player, _, _| player.set_track_number(u64::MAX, 7));
}

#[test]
fn the_card_draws_its_lines_and_cover() {
    let mut app = TestAppContext::single();
    app.update(|cx| {
        gpui_kit::init(cx);
        super::theme::apply(cx);
    });
    let meta = crate::media::TrackMeta {
        title: Some("Obijmy".to_string()),
        artist: Some("Okean Elzy".to_string()),
        album: Some("Gloria".to_string()),
        duration: Some(252.),
        ..Default::default()
    };
    let text = card_text(Some(12), 1199, &meta, Some(7), "07 Obijmy.flac");
    let handle = app.add_window(move |_, _| Card {
        text,
        cover: None,
        scale: 1.25,
    });
    let cx = VisualTestContext::from_window(*handle, &app);
    cx.run_until_parked();
    let card = handle.root(&mut app).expect("the card");
    card.read_with(&cx, |card, _| assert_eq!(card.text.title, "7. Obijmy"));
}

/// "Play in Bitstream" and "Add to Bitstream" on files the list already has
/// (spec 8, spec 6 "No duplicates"): playing picks the entry that is there;
/// adding only selects it and leaves what plays alone.
#[test]
fn opening_a_known_file_plays_or_selects_it_and_adds_nothing() {
    let mut window = Window::open("open-known", Window::silent());
    let files = three_tones();
    let state = |window: &mut Window| {
        window.read(|player| {
            (
                player.playlist.len(),
                player.playlist.current().map(|(index, _)| index),
                player.engine.status(),
                player
                    .playlist
                    .entries()
                    .iter()
                    .position(|entry| entry.selected),
            )
        })
    };
    // Play, new file: added to the end and plays.
    window.add(files[..2].to_vec(), true);
    window.wait(200);
    assert_eq!(state(&mut window), (2, Some(0), Status::Playing, None));
    window.add(files[2..].to_vec(), true);
    window.wait(200);
    assert_eq!(state(&mut window), (3, Some(2), Status::Playing, None));
    // Add, file already in the list: selected, nothing starts, the playing
    // track plays on.
    window.add(files[1..2].to_vec(), false);
    window.wait(200);
    assert_eq!(state(&mut window), (3, Some(2), Status::Playing, Some(1)));
    // Add, new file: added to the end, nothing starts.
    let extra = tone("window-four.flac", "Dnipro Ferry");
    window.add(vec![extra], false);
    window.wait(200);
    assert_eq!(state(&mut window).0, 4);
    assert_eq!(state(&mut window).1, Some(2));
    assert_eq!(state(&mut window).2, Status::Playing);
    // Play, file already in the list: that entry plays, nothing is added.
    window.add(files[0..1].to_vec(), true);
    window.wait(200);
    let (len, current, status, _) = state(&mut window);
    assert_eq!((len, current, status), (4, Some(0), Status::Playing));
}

#[test]
fn opening_a_known_file_starts_it_from_stop_and_from_pause() {
    let mut window = Window::open("open-known-idle", Window::silent());
    let files = three_tones();
    window.add(files.clone(), false);
    window.wait(100);
    assert_eq!(
        window.read(|player| player.engine.status()),
        Status::Stopped
    );
    // Play on a file of a list that has not played yet.
    window.add(files[1..2].to_vec(), true);
    window.wait(200);
    assert_eq!(
        window.read(|player| player.engine.status()),
        Status::Playing
    );
    assert_eq!(
        window.read(|player| player.playlist.current().map(|(i, _)| i)),
        Some(1)
    );
    // Paused on that very track: Play restarts it and it plays.
    window.act(Pause);
    window.wait(100);
    assert_eq!(window.read(|player| player.engine.status()), Status::Paused);
    window.add(files[1..2].to_vec(), true);
    window.wait(200);
    assert_eq!(
        window.read(|player| player.engine.status()),
        Status::Playing
    );
    // Add on the paused-then-playing track changes nothing.
    window.add(files[1..2].to_vec(), false);
    window.wait(100);
    assert_eq!(
        window.read(|player| player.engine.status()),
        Status::Playing
    );
    // Stopped: Add leaves it stopped, Play starts the entry.
    window.act(Stop);
    window.wait(100);
    window.add(files[2..3].to_vec(), false);
    window.wait(100);
    assert_eq!(
        window.read(|player| player.engine.status()),
        Status::Stopped
    );
    window.add(files[2..3].to_vec(), true);
    window.wait(200);
    assert_eq!(
        window.read(|player| player.engine.status()),
        Status::Playing
    );
}

#[test]
fn the_row_menu_copies_the_selected_tracks_paths_and_names() {
    let mut window = Window::open("copy-paths", Window::silent());
    let files = three_tones();
    window.add(files.clone(), false);
    window.update(|player, _, _| player.playlist.select_only(&[0, 2]));
    window.act(ListAction(ListCommand::Copy(CopyText::Path)));
    let paths = files[0].display().to_string() + "\n" + &files[2].display().to_string();
    assert_eq!(
        window.cx.read_from_clipboard().and_then(|item| item.text()),
        Some(paths)
    );
    window.act(ListAction(ListCommand::Copy(CopyText::Name)));
    assert_eq!(
        window.cx.read_from_clipboard().and_then(|item| item.text()),
        Some("window-one.flac\nwindow-three.flac".to_string())
    );
}

/// The File info window of the player, once it is open and has read its
/// tracks.
fn tag_window(window: &mut Window) -> (VisualTestContext, Entity<TagWindow>) {
    for _ in 0..100 {
        if let Some((handle, view)) = window.read(|player| player.tag_window.clone())
            && let Some(view) = view.upgrade()
        {
            let loaded = view.read_with(&window.cx, |tags, _| tags.is_loaded());
            if loaded {
                return (VisualTestContext::from_window(handle, &window.cx), view);
            }
        }
        window.wait(20);
    }
    panic!("the File info window did not open");
}

fn tag_text(window: &mut Window, label: &str) -> String {
    let (cx, view) = tag_window(window);
    view.read_with(&cx, |tags, cx| tags.text_of(label, cx))
}

/// Type into a box of the open File info window.
fn type_tag(window: &mut Window, label: &str, text: &str) {
    let (mut cx, view) = tag_window(window);
    view.update_in(&mut cx, |tags, window, cx| {
        tags.type_into(label, text, window, cx)
    });
    cx.run_until_parked();
}

/// Press Save in the open File info window and wait for the files.
fn save_tags(window: &mut Window) {
    let (mut cx, view) = tag_window(window);
    view.update_in(&mut cx, |tags, window, cx| tags.save(false, window, cx));
    for _ in 0..100 {
        window.wait(20);
        if !view.read_with(&cx, |tags, _| tags.is_dirty()) {
            break;
        }
    }
    window.wait(100);
}

fn select_rows(window: &mut Window, rows: &[usize]) {
    window.update(|player, _, _| player.playlist.select_only(rows));
}

/// A fixture of the tag tests: its own file, so no other test sees the tags
/// written to it.
fn tagged(name: &str, title: &str, artist: &str) -> PathBuf {
    let mut args = fixtures::tone(44_100, 1.);
    for part in [
        "-metadata",
        &format!("title={title}"),
        "-metadata",
        &format!("artist={artist}"),
        "-c:a",
        "flac",
    ] {
        args.push(part.to_string());
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    fixtures::make(name, &args)
}

/// BS44: File info opens from Alt+3 and from the row menu, for the selected
/// tracks, and shows their tags.
#[test]
fn file_info_opens_by_alt_3_and_by_the_menu() {
    let mut window = Window::open_in_root("tags-open", Window::silent());
    window.add(
        vec![tagged("tags-open.flac", "Rain over Podil", "Kalyna Drift")],
        false,
    );
    select_rows(&mut window, &[0]);
    window.cx.simulate_keystrokes("alt-3");
    assert_eq!(tag_text(&mut window, "Title"), "Rain over Podil");
    assert_eq!(tag_text(&mut window, "Artist"), "Kalyna Drift");
    let (cx, view) = tag_window(&mut window);
    assert_eq!(view.read_with(&cx, |tags, _| tags.heading()), "File info");
    // Again, from the menu: the same window comes up, not a second one.
    window.act(ListAction(ListCommand::FileInfo));
    assert_eq!(tag_text(&mut window, "Title"), "Rain over Podil");
}

/// BS44: a title typed and saved is in the file and in the playlist row.
#[test]
fn a_saved_title_is_in_the_file_and_in_the_row() {
    let mut window = Window::open_in_root("tags-save", Window::silent());
    let path = tagged("tags-save.flac", "Old Title", "Kalyna Drift");
    window.add(vec![path.clone()], false);
    select_rows(&mut window, &[0]);
    window.act(OpenFileInfo);
    type_tag(&mut window, "Title", "New Title");
    type_tag(&mut window, "Year", "2012");
    save_tags(&mut window);
    let fields = crate::tags::read(&path).unwrap();
    assert_eq!(fields.title.as_deref(), Some("New Title"));
    assert_eq!(fields.year.as_deref(), Some("2012"));
    assert_eq!(fields.artist.as_deref(), Some("Kalyna Drift"), "kept");
    let row = window.read(|player| player.playlist.get(0).unwrap().meta.title.clone());
    assert_eq!(row.as_deref(), Some("New Title"));
    // The window shows what the file says now, and nothing is waiting.
    assert_eq!(tag_text(&mut window, "Title"), "New Title");
    let (cx, view) = tag_window(&mut window);
    assert!(!view.read_with(&cx, |tags, _| tags.is_dirty()));
}

/// BS44: with several tracks a field that differs stays as it is unless it
/// is typed into, and what is typed goes to every file.
#[test]
fn several_tracks_keep_what_differs_and_take_what_is_typed() {
    let mut window = Window::open_in_root("tags-many", Window::silent());
    let files = [
        tagged("tags-many-a.flac", "First Light", "Kalyna Drift"),
        tagged("tags-many-b.flac", "Late Trams", "Kalyna Drift"),
        tagged("tags-many-c.flac", "Podil at Six", "Dnipro Ferry"),
    ];
    window.add(files.to_vec(), false);
    select_rows(&mut window, &[0, 1, 2]);
    window.act(OpenFileInfo);
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.heading()),
        "File info, 3 tracks"
    );
    assert_eq!(tag_text(&mut window, "Title"), "", "the titles differ");
    assert_eq!(tag_text(&mut window, "Artist"), "", "so do the artists");
    type_tag(&mut window, "Genre", "Rock");
    save_tags(&mut window);
    let read = |path: &PathBuf| crate::tags::read(path).unwrap();
    let titles: Vec<_> = files.iter().map(|f| read(f).title.unwrap()).collect();
    assert_eq!(titles, ["First Light", "Late Trams", "Podil at Six"]);
    let artists: Vec<_> = files.iter().map(|f| read(f).artist.unwrap()).collect();
    assert_eq!(artists, ["Kalyna Drift", "Kalyna Drift", "Dnipro Ferry"]);
    assert!(
        files
            .iter()
            .all(|f| read(f).genre.as_deref() == Some("Rock"))
    );
}

/// Whether File info's question is open.
fn tags_asking(window: &mut Window) -> bool {
    let (cx, view) = tag_window(window);
    view.read_with(&cx, |tags, _| tags.is_asking())
}

/// Press a button of File info's question.
fn answer_tags(window: &mut Window, button: &str) {
    let (mut cx, _) = tag_window(window);
    let bounds = probes::drawn(button).expect("the question's button");
    cx.simulate_click(bounds.center(), Modifiers::none());
    window.settle();
}

/// BS44: closing with typed changes asks first; Cancel stays, Don't save
/// closes and writes nothing.
#[test]
fn closing_with_unsaved_changes_asks_first() {
    let mut window = Window::open_in_root("tags-ask", Window::silent());
    let path = tagged("tags-ask.flac", "Kept Title", "Kalyna Drift");
    window.add(vec![path.clone()], false);
    select_rows(&mut window, &[0]);
    window.act(OpenFileInfo);
    // Nothing typed: it closes at once.
    let (mut cx, view) = tag_window(&mut window);
    type_tag(&mut window, "Title", "Typed Title");
    view.update_in(&mut cx, |tags, window, cx| tags.request_close(window, cx));
    window.settle();
    assert!(tags_asking(&mut window), "it asks");
    // Esc cancels the question, not the window.
    press(&mut cx, "escape");
    window.settle();
    assert!(!tags_asking(&mut window));
    assert!(view.read_with(&cx, |tags, _| tags.is_dirty()), "still open");
    view.update_in(&mut cx, |tags, window, cx| tags.request_close(window, cx));
    window.settle();
    answer_tags(&mut window, "answer Don't save");
    window.wait(50);
    let open = window
        .read(|player| player.tag_window.clone())
        .is_some_and(|(handle, _)| handle.update(&mut window._app, |_, _, _| ()).is_ok());
    assert!(!open, "the window closed");
    assert_eq!(
        crate::tags::read(&path).unwrap().title.as_deref(),
        Some("Kept Title")
    );
}

/// BS44: a station can't be edited: its window says why and its boxes are
/// off; mixed with files, only the files are written.
#[test]
fn a_station_is_shown_disabled_with_the_reason() {
    let mut window = Window::open_in_root("tags-station", Window::silent());
    let path = tagged("tags-station.flac", "A File", "Kalyna Drift");
    window.add(vec![path.clone()], false);
    window.update(|player, _, cx| {
        let station = crate::playlist::Entry::new(
            crate::playlist::Location::Url("http://radio.example.com/jazz".into()),
            crate::media::TrackMeta {
                title: Some("Night Jazz".into()),
                ..Default::default()
            },
        );
        player.playlist.append(vec![station]);
        player.refresh_view(cx);
    });
    select_rows(&mut window, &[1]);
    window.act(OpenFileInfo);
    let (mut cx, view) = tag_window(&mut window);
    assert_eq!(tag_text(&mut window, "Title"), "Night Jazz");
    let line = view
        .read_with(&cx, |tags, _| tags.line())
        .expect("a reason");
    assert!(line.contains("station"), "{line}");
    type_tag(&mut window, "Title", "Cannot");
    assert!(
        !view.read_with(&cx, |tags, _| tags.is_dirty()),
        "nothing to write"
    );
    // A file and a station together: the file is edited, one is skipped.
    window.update(|player, window, cx| {
        player.playlist.select_only(&[0, 1]);
        player.open_tag_window(window, cx);
    });
    window.wait(100);
    let (cx2, view2) = tag_window(&mut window);
    let line = view2
        .read_with(&cx2, |tags, _| tags.line())
        .expect("a count");
    assert!(line.starts_with("1 of 2 tracks can't be edited"), "{line}");
    let _ = &mut cx;
}

/// The stream info's bitrate follows the second heard while a compressed
/// file plays, and stays where it was when paused (spec 3).
#[test]
fn the_stream_info_shows_the_live_bitrate_of_a_variable_bitrate_file() {
    let input: Vec<String> = [
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=44100:duration=6",
        "-f",
        "lavfi",
        "-i",
        "anoisesrc=d=6:a=0.4:r=44100",
        "-filter_complex",
        "[0:a][1:a]concat=n=2:v=0:a=1",
        "-c:a",
        "libmp3lame",
        "-q:a",
        "2",
    ]
    .iter()
    .map(|part| part.to_string())
    .collect();
    let args: Vec<&str> = input.iter().map(String::as_str).collect();
    let vbr = fixtures::make("window-vbr.mp3", &args);
    let mut window = Window::open("live-bitrate", Window::silent());
    window.add(vec![vbr], true);
    let info = |window: &mut Window| {
        window.update(|player, _, cx| {
            if player.read_live_bitrate() {
                cx.notify();
            }
        });
        window.read(|player| {
            let track = player.track.as_ref().expect("a track plays");
            let live = player.live_kbps_of(track.id);
            (
                crate::format::stream_info(&track.meta, live),
                live,
                track.meta.kbps,
            )
        })
    };
    // Nothing is read for the first quarter of a second: the file's average.
    let (text, live, average) = info(&mut window);
    assert_eq!(live, None);
    assert!(text.contains(&format!("{} kbps", average.expect("an average"))));
    // A machine without an audio output (a build server) never decodes
    // far enough for a live value; the average above is all it shows.
    if window.read(|player| player.engine.output_rate()) > 0 {
        let mut shown = None;
        for _ in 0..40 {
            window.wait(100);
            if let (text, Some(live), _) = info(&mut window) {
                assert!(text.contains(&format!("{live} kbps")), "{text:?}");
                shown = Some(live);
                break;
            }
        }
        let first = shown.expect("a live bitrate within four seconds");
        // The tone is cheap; the average of the file is higher than what plays.
        assert!(average.unwrap() > first, "{first} kbps");
        // Paused: the last value stays.
        window.act(Pause);
        window.wait(1_200);
        assert_eq!(info(&mut window).1, Some(first));
    }
}

/// Past 999 rows each number stays on its row's line: the column is as wide
/// as "1000." measured. A width counted per digit runs short of the font's
/// digits and puts the number on a second line, above the row's text.
#[test]
fn row_numbers_past_999_stay_on_their_rows_line() {
    let mut window = Window::open("row-numbers", Window::silent());
    window.update(|player, _, cx| {
        let mut entries = crate::playlist::test_entries(1200);
        for entry in &mut entries {
            entry.meta.duration = Some(196.);
        }
        player.playlist.append(entries);
        player.refresh_view(cx);
    });
    window.draw();
    window.update(|player, _, _| {
        player
            .list_scroll
            .scroll_to_item(990, gpui_kit::ScrollStrategy::Top);
    });
    window.draw();
    probes::forget();
    window.draw();
    let scale = window.read(Player::scale);
    let label = window.cx.update(|window, _| {
        let text = "1000.";
        let run = gpui_kit::TextRun {
            len: text.len(),
            font: window.text_style().font(),
            color: gpui_kit::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(
                text.into(),
                px(super::playlist_view::ROW_TEXT * scale),
                &[run],
                None,
            )
            .width
    });
    let drawn: Vec<_> = (980..1020)
        .filter_map(|row| {
            let number = probes::drawn(&format!("row number {row}"))?;
            let length = probes::drawn(&format!("row length {row}"))?;
            Some((row, number, length))
        })
        .collect();
    let rows: Vec<usize> = drawn.iter().map(|(row, ..)| *row).collect();
    assert!(
        rows.contains(&998) && rows.contains(&999),
        "999. and 1000. drawn: {rows:?}"
    );
    let right = drawn[0].1.right();
    for (row, number, length) in drawn {
        assert!(
            number.size.width >= label,
            "row {row}: {number:?}, label {label:?}"
        );
        // One line, level with the length on the same row.
        assert!(
            (number.size.height - length.size.height).abs() < px(0.5),
            "row {row}: {number:?} beside {length:?}"
        );
        assert!(
            (number.center().y - length.center().y).abs() < px(0.5),
            "row {row}: {number:?} beside {length:?}"
        );
        assert_eq!(number.right(), right, "row {row}");
    }
}

/// Where the list's viewport is in the window and how far the list is
/// scrolled, in pixels: what a row's place on the screen follows from.
fn list_place(window: &mut Window) -> (f32, f32, f32) {
    window.read(|player| {
        let state = player.list_scroll.0.borrow();
        (
            f32::from(state.base_handle.bounds().origin.y),
            f32::from(state.base_handle.offset().y),
            layout::PL_ROW_HEIGHT,
        )
    })
}

/// A playlist of forty rows with the window at 100%, scrolled to the tenth
/// row.
fn long_playlist(name: &str) -> Window {
    let mut window = Window::open(name, Window::silent());
    window.update(|player, _, cx| {
        player.playlist.append(crate::playlist::test_entries(40));
        player.refresh_view(cx);
    });
    window.draw();
    window.update(|player, _, _| {
        player
            .list_scroll
            .scroll_to_item(10, gpui_kit::ScrollStrategy::Top);
    });
    window.draw();
    window
}

fn toggle_equalizer(window: &mut Window) {
    window.click(layout::EQ_TOGGLE_X + 15., transport(0).1);
}

/// BS40: the equalizer opens over the playlist and nothing in it moves: not
/// the rows, not the scroll position, not the window's height.
#[test]
fn the_equalizer_opens_over_the_playlist_without_moving_it() {
    let mut window = long_playlist("eq-over");
    let size = window.cx.update(|window, _| window.viewport_size());
    let before = list_place(&mut window);
    toggle_equalizer(&mut window);
    assert!(window.read(|player| player.settings.show_equalizer));
    assert_eq!(list_place(&mut window), before, "while it is open");
    assert_eq!(window.cx.update(|window, _| window.viewport_size()), size);
    toggle_equalizer(&mut window);
    assert!(!window.read(|player| player.settings.show_equalizer));
    assert_eq!(list_place(&mut window), before, "after it closes");
    assert_eq!(window.cx.update(|window, _| window.viewport_size()), size);
}

/// BS40: a row scrolled into view lands below the equalizer, not under it.
#[test]
fn a_row_scrolled_into_view_lands_below_the_equalizer() {
    let mut window = long_playlist("eq-reveal");
    toggle_equalizer(&mut window);
    // From the bottom of the list up to a row above the visible ones.
    window.update(|player, _, _| {
        player
            .list_scroll
            .scroll_to_item(39, gpui_kit::ScrollStrategy::Bottom);
    });
    window.draw();
    window.update(|player, _, _| player.reveal(15));
    window.draw();
    let (top, offset, item) = list_place(&mut window);
    let row_top = top + offset + 15. * item;
    let equalizer_bottom = layout::SECTIONS_TOP + layout::EQUALIZER_HEIGHT;
    assert!(
        row_top >= equalizer_bottom,
        "row 15 starts at {row_top}, the equalizer ends at {equalizer_bottom}"
    );
}

/// How far the middle of row `row` is from the middle of the visible part of
/// the list (below the equalizer), in design units.
fn off_centre(window: &mut Window, row: usize) -> f32 {
    let covered = window.read(|player| player.rows_covered()) as f32;
    let (top, offset, item) = list_place(window);
    let height = window.read(|player| {
        f32::from(
            player
                .list_scroll
                .0
                .borrow()
                .base_handle
                .bounds()
                .size
                .height,
        )
    });
    let view_top = top + covered * item;
    let middle = (view_top + top + height) / 2.;
    top + offset + row as f32 * item + item / 2. - middle
}

/// BS43: the track that starts playing sits in the middle of the visible
/// list, with the equalizer closed and open; near the start of the list it
/// goes as close to the middle as scrolling allows.
#[test]
fn the_playing_track_is_centred_in_the_visible_list() {
    let mut window = long_playlist("centre");
    for equalizer in [false, true] {
        if equalizer {
            toggle_equalizer(&mut window);
        }
        window.update(|player, _, _| player.playlist.set_current(20));
        window.act(Next);
        window.draw();
        let now = window
            .read(|player| player.playlist.current().map(|(index, _)| index))
            .expect("a track is current");
        assert_eq!(now, 21);
        let away = off_centre(&mut window, now);
        assert!(
            away.abs() <= layout::PL_ROW_HEIGHT,
            "{away} units off, equalizer {equalizer}"
        );
    }
    // The first rows cannot reach the middle: the list stays at its start.
    window.update(|player, _, _| player.reveal(0));
    window.draw();
    assert_eq!(list_place(&mut window).1, 0.);
    // Nor the last ones: the list ends at its last row.
    window.update(|player, _, _| player.reveal(39));
    window.draw();
    let (top, offset, item) = list_place(&mut window);
    let height = window.read(|player| {
        f32::from(
            player
                .list_scroll
                .0
                .borrow()
                .base_handle
                .bounds()
                .size
                .height,
        )
    });
    assert!(
        (top + offset + 40. * item - (top + height)).abs() < 1.,
        "the last row ends the view"
    );
}

/// BS40: the search row opens right under the equalizer, over the list, and
/// the rows stay where they are.
#[test]
fn the_search_row_opens_under_the_equalizer_without_moving_the_rows() {
    let mut window = long_playlist("eq-search");
    toggle_equalizer(&mut window);
    let before = list_place(&mut window);
    window.act(FindTrack);
    assert_eq!(window.read(|player| player.bar.clone()), Some(Bar::Search));
    assert_eq!(list_place(&mut window), before);
    assert_eq!(
        window.read(|player| super::playlist_covered(&player.settings, true)),
        layout::EQUALIZER_HEIGHT,
        "the equalizer stays"
    );
    window.act(CloseBar);
    assert_eq!(list_place(&mut window), before);
}

/// BS40: a spectrum peak is drawn in the light `text` colour, apart from the
/// bars' colours, in every style that shows peaks.
#[test]
fn a_spectrum_peak_is_drawn_in_the_light_text_colour() {
    use super::theme::{TEXT, hsla};
    use crate::vis::Style;
    let mut window = Window::open("peak-colour", Window::silent());
    for style in [Style::Normal, Style::Fire, Style::Line] {
        let lit = window.update(|player, _, _| {
            player.settings.vis.style = style;
            player.bars.levels = vec![0.3; 30];
            player.bars.peaks = vec![0.9; 30];
            player.spectrum_segments()
        });
        let light = hsla(TEXT);
        let peaks = lit
            .iter()
            .filter(|segment| segment.lit && segment.color == light)
            .count();
        let mut columns: Vec<f32> = lit.iter().map(|s| f32::from(s.bounds.origin.x)).collect();
        columns.dedup();
        assert_eq!(
            peaks,
            columns.len(),
            "one light peak segment per band in {style:?}"
        );
        let bars = lit
            .iter()
            .filter(|segment| segment.lit && segment.color != light)
            .count();
        assert!(bars > 0, "the bars keep their own colours in {style:?}");
    }
}

/// BS42: in shuffle, Next after Previous plays the track Previous came from,
/// through the real buttons and the engine.
#[test]
fn shuffle_next_after_previous_returns_to_the_track_it_left() {
    let mut window = Window::open("shuffle-history", Window::silent());
    window.add(three_tones(), true);
    window.act(ToggleShuffle);
    let now = |window: &mut Window| {
        window.read(|player| player.playlist.current().map(|(index, _)| index))
    };
    window.act(Next);
    let second = now(&mut window);
    window.act(Next);
    let third = now(&mut window);
    assert_ne!(second, third);
    window.act(Previous);
    assert_eq!(now(&mut window), second);
    window.act(Next);
    assert_eq!(now(&mut window), third, "forward again, not a new pick");
    assert!(window.read(|player| player.track.is_some()));
}

/// BS47: while the visualization moves, only its own part is drawn each
/// frame: the playlist, the equalizer and the buttons are not laid out
/// again.
#[test]
fn the_playlist_is_not_drawn_again_while_the_visualization_moves() {
    use super::live::{Piece, renders};
    let mut window = Window::open("frames", Window::silent());
    window.add(three_tones(), true);
    window.wait(300);
    assert!(window.read(|player| player.engine.status() == Status::Playing));
    let asked = renders::frames_asked();
    let before = (
        renders::count(Piece::Left),
        renders::count(Piece::Playlist),
        renders::count(Piece::Main),
    );
    // About a second of frames, a few milliseconds apart.
    for _ in 0..60 {
        window
            ._app
            .executor()
            .advance_clock(std::time::Duration::from_millis(17));
        window.settle();
    }
    let after = (
        renders::count(Piece::Left),
        renders::count(Piece::Playlist),
        renders::count(Piece::Main),
    );
    assert!(
        after.0 - before.0 >= 20,
        "the visualization drew {:?}",
        (before, after)
    );
    // Frames are asked for with the pacing timer (`vis::frame_delay`, tested
    // on its own), not drawn at every display refresh. The test's clock is
    // fake while the time a draw takes is real, so only that it runs shows.
    let asked = renders::frames_asked() - asked;
    assert!(asked >= 20, "{asked} frames asked for");
    assert!(
        after.1 - before.1 <= 2,
        "the playlist drew again: {:?}",
        (before, after)
    );
    // The main section follows the position once a second, not each frame.
    assert!(
        after.2 - before.2 <= 4,
        "the main section drew again: {:?}",
        (before, after)
    );
}

/// How often the window is drawn over a second of the test's clock, in steps
/// of a millisecond, as a display of 120 Hz or more would show each draw.
fn draws_in_a_second(window: &mut Window) -> usize {
    use super::live::{Piece, renders};
    let before = renders::count(Piece::Left);
    for _ in 0..1000 {
        window
            ._app
            .executor()
            .advance_clock(Duration::from_millis(1));
        window.settle();
    }
    renders::count(Piece::Left) - before
}

/// BS47: the visualization and a scrolling title move in the same frames.
/// With a timer each, started apart, the window was drawn twice as often.
#[test]
fn a_scrolling_title_adds_no_frames_to_the_visualization() {
    let mut window = Window::open("frame-rate", Window::silent());
    window.add(three_tones(), true);
    window.wait(300);
    // The visualization moves only while sound plays, and without an audio
    // output (a build server) the title line holds the "No sound output"
    // notice: there are no frames to compare.
    if window.read(|player| player.engine.output_rate()) == 0 {
        return;
    }
    let name = |window: &mut Window, title: String| {
        window.update(|player, _, cx| {
            let track = player.track.as_mut().expect("a track plays");
            track.meta.artist = None;
            track.meta.title = Some(title);
            cx.notify();
        });
    };
    name(&mut window, "A".into());
    assert!(!window.read(|player| player.title_scrolling));
    let alone = draws_in_a_second(&mut window);
    // The title starts to move in the middle of a frame.
    window
        ._app
        .executor()
        .advance_clock(Duration::from_millis(7));
    window.settle();
    name(&mut window, "A title far too long for its glass ".repeat(4));
    assert!(window.read(|player| player.title_scrolling));
    let both = draws_in_a_second(&mut window);
    println!("draws a second: {alone} with the visualization, {both} with the title too");
    assert!(
        both <= alone * 6 / 5,
        "{alone} draws a second, then {both} once the title moved"
    );
}

/// A key pressed and let go, as a button needs for Enter.
fn press(cx: &mut VisualTestContext, key: &'static str) {
    let keystroke = gpui_kit::Keystroke::parse(key).expect("a key");
    cx.simulate_event(gpui_kit::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
    cx.run_until_parked();
}

/// U2: a touchpad tap presses and releases before the next frame is drawn.
#[test]
fn a_tap_ends_a_sliders_drag_before_any_frame() {
    use gpui_kit::{InputEvent as _, MouseDownEvent, MouseUpEvent};
    let mut window = Window::open("tap", Window::silent());
    window.add(vec![tone("window-tap.flac", "First Light")], true);
    window.wait(300);
    let tap = |window: &mut Window, position: Point<Pixels>| {
        // Both events in one go: no draw comes between them.
        window.cx.update(|window, cx| {
            let down = MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(down.to_platform_input(), cx);
            let up = MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(up.to_platform_input(), cx);
        });
        window.settle();
        assert_eq!(window.read(|player| player.drag), None);
    };
    let (x, y, width, _) = layout::SEEK;
    tap(&mut window, at(x + width / 2., main_y(y + 6.)));
    assert!(
        window.read(|player| player.seek_hold.is_some()),
        "it sought"
    );
    let (x, y, width, _) = layout::VOLUME;
    tap(&mut window, at(x + width / 2., main_y(y + 11.)));
    let saved = window.read(|player| Settings::load(&player.settings_path));
    assert!((saved.volume - 0.5).abs() < 0.02, "saved: {}", saved.volume);
    window.act(Stop);
}

/// U3: a notch of the wheel is one step; a trackpad's small moves add up.
#[test]
fn the_wheel_steps_the_volume_by_notches_not_by_events() {
    use gpui_kit::{ScrollDelta, ScrollEvent};
    let mut window = Window::open("wheel", Window::silent());
    window.update(|player, _, _| player.set_volume(0.5));
    let (x, y, width, _) = layout::VOLUME;
    let scroll = |window: &mut Window, delta: ScrollDelta| {
        window.cx.simulate_event(ScrollEvent {
            position: at(x + width / 2., main_y(y + 11.)),
            delta,
            ..Default::default()
        });
        window.settle();
        window.read(|player| player.settings.volume)
    };
    let pixels = |y: f32| ScrollDelta::Pixels(point(px(0.), px(y)));
    for _ in 0..3 {
        assert_eq!(scroll(&mut window, pixels(5.)), 0.5, "not yet a step");
    }
    assert!((scroll(&mut window, pixels(5.)) - 0.55).abs() < 1e-4);
    scroll(&mut window, pixels(15.));
    assert!(
        (scroll(&mut window, pixels(-15.)) - 0.55).abs() < 1e-4,
        "turning back starts afresh"
    );
    let notch = super::platform::wheel_lines_per_notch().unwrap_or(1.);
    let down = ScrollDelta::Lines(point(0., -notch));
    assert!((scroll(&mut window, down) - 0.5).abs() < 1e-4);
}

/// U7: with nothing playing the visualization is fed silence, so it comes to
/// rest whatever the tap still holds.
#[test]
fn the_visualization_comes_to_rest_when_nothing_plays() {
    use crate::vis::Mode;
    let mut window = Window::open("silence", Window::silent());
    for mode in [Mode::Scope, Mode::Spectrum] {
        window.update(|player, _, _| {
            player.settings.vis.mode = mode;
            player.engine.fill_tap(0.8);
            player.advance_vis();
        });
        assert!(window.read(|player| !player.vis_moving()), "{mode:?}");
        assert!(window.read(|player| player.samples.iter().all(|&s| s == 0.)));
    }
}

/// U8: the engine changes its status on its own thread; the buttons follow
/// even when the redraw after the press came first.
#[test]
fn the_lit_button_follows_a_status_that_changes_later() {
    use super::live::{Piece, renders};
    let mut window = Window::open("late-status", Window::silent());
    window.add(vec![tone("window-late.flac", "First Light")], true);
    window.wait(300);
    window.update(|player, _, cx| player.tick(false, cx));
    // Paused with no redraw asked for, as when the press's redraw was too
    // early to see it.
    window.read(|player| player.engine.pause());
    std::thread::sleep(Duration::from_millis(200));
    assert!(window.read(|player| player.engine.status() == Status::Paused));
    let drawn = renders::count(Piece::Main);
    window.update(|player, _, cx| player.tick(false, cx));
    assert!(renders::count(Piece::Main) > drawn);
}

/// U10, U11, U16: a station's line with a long name scrolls; standing still
/// under reduce motion, the whole line is in a tooltip.
#[test]
fn a_cut_title_line_still_says_what_is_happening() {
    let mut window = Window::open("cut-title", Window::silent());
    let title_at = (
        layout::RIGHT_GLASS.0 + layout::TITLE.0 + 100.,
        main_y(layout::RIGHT_GLASS.1 + layout::TITLE.1 + 10.),
    );
    window.draw();
    assert!(!window.read(|player| player.title_scrolling), "the hint");
    let pointer_at = |window: &mut Window| pointer(&mut window.cx, title_at.0, title_at.1);
    assert_eq!(pointer_at(&mut window), "Arrow", "nothing to open");

    let name = "Very Long Station Name of the Night Broadcast";
    window.update(|player, _, cx| {
        let mut entry = crate::playlist::Entry::new(
            crate::playlist::Location::Url("http://radio.example.com/live".into()),
            crate::media::TrackMeta::default(),
        );
        entry.meta.title = Some(name.into());
        player.playlist.append(vec![entry]);
        player.refresh_view(cx);
        player.playlist.set_current(0);
        let entry = player.playlist.get(0).expect("the station");
        player.track = Some(super::Track::of(entry));
        player.link = Some(super::Link::Connecting);
        cx.notify();
    });
    assert!(window.read(|player| player.title_scrolling));
    assert_eq!(pointer_at(&mut window), "PointingHand", "File info");

    window.update(|player, _, cx| {
        player.read_reduce_motion = || true;
        player.reduce_motion = true;
        cx.notify();
    });
    assert!(!window.read(|player| player.title_scrolling));
    let whole = "Very Long Station Name of the Night Broadcast: connecting...";
    assert_eq!(crate::format::connecting(name), whole);
    window.hover(title_at.0, title_at.1);
    rest(&mut window);
    assert!(probes::drawn(whole).is_some(), "the whole line");
}

/// Let the pointer rest long enough for a tooltip to show.
fn rest(window: &mut Window) {
    window
        ._app
        .executor()
        .advance_clock(Duration::from_millis(700));
    window.settle();
    window.draw();
}

/// U12: with a cover the widest stream info is cut, never wrapped or run past
/// the glass.
#[test]
fn a_wide_stream_info_stays_on_its_one_row() {
    let mut window = Window::open("wide-info", Window::silent());
    let cover = png_bytes(48, 48, 90);
    window.add(vec![with_cover("wide-info.flac", Some(&cover))], true);
    window.wait(500);
    window.update(|player, _, cx| {
        let track = player.track.as_mut().expect("a track plays");
        track.meta.format = Some(crate::media::Format::Flac);
        track.meta.bit_depth = Some(24);
        track.meta.kbps = Some(4608);
        track.meta.sample_rate = Some(192_000);
        track.meta.channels = Some(6);
        player.live_kbps = None;
        player.live_read = Some(std::time::Instant::now());
        player.engine.stop();
        cx.notify();
    });
    window.wait(100);
    assert!(
        window.read(|player| player.title_cover.as_ref().is_some_and(|c| c.1.is_some())),
        "the cover shows"
    );
    probes::forget();
    window.draw();
    let row = probes::drawn("stream-info").expect("the row");
    let items: Vec<_> = (0..4)
        .filter_map(|i| probes::drawn(&format!("stream-info {i}")))
        .collect();
    assert!(items.len() >= 3, "{items:?}");
    for item in items {
        assert!(item.right() <= row.right() + px(0.5), "{item:?} in {row:?}");
        assert!(item.size.height <= row.size.height + px(0.5), "{item:?}");
    }
}

/// U15: the buttons that show only an icon say what they do and their key.
#[test]
fn every_icon_button_names_itself_and_its_key_on_hover() {
    let mut window = Window::open("tips", Window::silent());
    let strip = layout::STRIP_HEIGHT / 2.;
    let row = transport(0).1;
    let (minimize, close) = if cfg!(target_os = "macos") {
        ("Minimize (Cmd+M)", "Close (Cmd+W)")
    } else {
        ("Minimize", "Close (Alt+F4)")
    };
    // The test's window is the screen's width, wider than the player.
    let width = window
        .cx
        .update(|window, _| f32::from(window.viewport_size().width));
    let buttons = [
        (transport(0), "Previous (Z)"),
        (transport(1), "Play (X)"),
        (transport(2), "Pause (C)"),
        (transport(3), "Stop (V)"),
        (transport(4), "Next (B)"),
        ((layout::OPEN_X + 15., row), "Open files (L)"),
        ((layout::SHUFFLE_X + 15., row), "Shuffle (S)"),
        ((layout::REPEAT_X + 15., row), "Repeat (R)"),
        ((16., strip), "Menu"),
        ((width - 48., strip), minimize),
        ((width - 16., strip), close),
    ];
    for ((x, y), says) in buttons {
        window.hover(x, y);
        rest(&mut window);
        assert!(probes::drawn(says).is_some(), "{says}");
    }
}

static BINNED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn note_binned(files: &[PathBuf]) -> anyhow::Result<()> {
    BINNED.lock().unwrap().extend_from_slice(files);
    Ok(())
}

/// Spec 16: Delete from disk asks in the player's own panel. Nothing goes
/// before the answer; Esc, Cancel and an Enter that never left Cancel keep
/// everything, and while it is open the keys and the rows do nothing.
#[test]
fn delete_from_disk_asks_in_the_players_own_panel() {
    let mut window = Window::open("delete-asks", Window::silent());
    let files = three_tones();
    window.add(files.clone(), false);
    window.update(|player, _, _| player.to_bin = note_binned);
    select_rows(&mut window, &[0]);
    let asking = |window: &mut Window| window.read(|player| player.question.is_some());
    let click = |window: &mut Window, button: &str| {
        let bounds = probes::drawn(button).expect("the button");
        window.cx.simulate_click(bounds.center(), Modifiers::none());
        window.settle();
    };
    let ask = |window: &mut Window| {
        window.act(ListAction(ListCommand::DeleteFromDisk));
        assert!(asking(window), "it asks");
    };
    let go = if cfg!(target_os = "macos") {
        "answer Move to Trash"
    } else {
        "answer Move to Recycle Bin"
    };
    let (top, ..) = list_place(&mut window);

    ask(&mut window);
    assert!(!window._app.has_pending_prompt(), "no system prompt");
    // The window's keys, and the second row under the panel's layer.
    window.cx.simulate_keystrokes("x delete s");
    window.click(30., top + layout::PL_ROW_HEIGHT + 4.);
    assert_eq!(window.read(|player| player.playlist.len()), 3);
    assert!(window.read(|player| player.track.is_none()));
    assert!(window.read(|player| !player.settings.shuffle));
    assert!(window.read(|player| !player.playlist.entries()[1].selected));
    press(&mut window.cx, "escape");
    assert!(!asking(&mut window), "Esc cancels");

    ask(&mut window);
    click(&mut window, "answer Cancel");
    assert!(!asking(&mut window));

    ask(&mut window);
    press(&mut window.cx, "enter");
    assert!(!asking(&mut window), "Enter pressed Cancel");

    assert!(BINNED.lock().unwrap().is_empty());
    assert_eq!(window.read(|player| player.playlist.len()), 3);
    // The keys are the window's again.
    window.act(ToggleShuffle);
    window.cx.simulate_keystrokes("s");
    window.settle();
    assert!(window.read(|player| !player.settings.shuffle));

    // A press elsewhere in the window leaves the keys with the question.
    ask(&mut window);
    window.click(200., layout::STRIP_HEIGHT / 2.);
    window.draw();
    press(&mut window.cx, "tab");
    press(&mut window.cx, "enter");
    window.wait(100);
    assert_eq!(BINNED.lock().unwrap().as_slice(), &files[..1]);
    assert_eq!(window.read(|player| player.playlist.len()), 2);
    assert!(!asking(&mut window));

    // And by the button itself; hiding the playlist takes a question along.
    BINNED.lock().unwrap().clear();
    select_rows(&mut window, &[0]);
    ask(&mut window);
    click(&mut window, go);
    window.wait(100);
    assert_eq!(BINNED.lock().unwrap().as_slice(), &files[1..2]);
    select_rows(&mut window, &[0]);
    ask(&mut window);
    window.click(layout::PL_TOGGLE_X + 15., transport(0).1);
    assert!(!window.read(|player| player.settings.show_playlist));
    assert!(window.read(|player| player.question.is_none()));
    assert_eq!(window.read(|player| player.playlist.len()), 1);
}

/// U13: File info on a large scale is no larger than the screen's work area,
/// and drawn smaller as a whole.
#[test]
fn file_info_is_scaled_to_fit_the_screen() {
    let settings = Settings {
        scale: 200,
        ..Window::silent()
    };
    let mut window = Window::open_in_root("fit-screen", settings);
    open_tags_for(
        &mut window,
        &[tagged("fit.flac", "First Light", "Kalyna Drift")],
    );
    let (mut cx, _) = tag_window(&mut window);
    // The test's screen is 1920 x 1080.
    let size = cx.update(|window, _| window.viewport_size());
    let (width, height) = super::tag_window::SIZE;
    assert_eq!(f32::from(size.height), 1080.);
    assert!((f32::from(size.width) - width * 1080. / height).abs() < 1.);
}

/// Whether a DLL is loaded in this process.
#[cfg(windows)]
fn loaded(dll: &str) -> bool {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let name: Vec<u16> = dll.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `name` is a NUL-terminated wide string that lives through the call.
    unsafe { !GetModuleHandleW(name.as_ptr()).is_null() }
}

/// The libraries of the tracker, chip, game and MIDI decoders, by the DLL
/// that is loaded when a file needs one.
#[cfg(windows)]
const DELAYED: [&str; 4] = [
    "libopenmpt.dll",
    "gme.dll",
    "libvgmstream.dll",
    "libfluidsynth-3.dll",
];

/// The part of the start-up test that runs in a process of its own: the
/// other tests of this binary load libraries too.
#[cfg(windows)]
#[test]
fn start_up_with_a_saved_playlist_probe() {
    if std::env::var_os("BITSTREAM_START_UP_PROBE").is_none() {
        return;
    }
    let files: Vec<PathBuf> = ["a", "b", "c"]
        .iter()
        .map(|name| {
            let mut args = fixtures::tone(44_100, 2.);
            args.extend(["-c:a", "libmp3lame", "-b:a", "128k"].map(String::from));
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            fixtures::make(&format!("start-up-{name}.mp3"), &args)
        })
        .collect();
    // The playlist a previous run saved: ordinary MP3 files with their tags.
    let saved = files.clone();
    let mut window = Window::open_prepared("start-up", Window::silent(), true, move |data| {
        let entries: Vec<crate::playlist::Entry> = saved
            .iter()
            .map(|path| {
                crate::playlist::Entry::new(
                    crate::playlist::Location::File(path.clone()),
                    crate::media::read(path),
                )
            })
            .collect();
        let json = crate::playlist::store::to_json(&entries, &Default::default()).unwrap();
        crate::config::write_atomic(&crate::config::playlist_path(data), &json).unwrap();
    });
    assert_eq!(window.read(|player| player.playlist.len()), 3);
    for dll in DELAYED {
        assert!(!loaded(dll), "{dll} was loaded by the player starting up");
    }
    // The supported-extension list, a track played, the title and the card.
    assert!(crate::audio::extensions().any(|e| e == "mp3"));
    window.act(Play);
    window.wait(400);
    assert!(window.read(|player| player.engine.status() == Status::Playing));
    window.update(|player, _, _| {
        let _ = player.outside();
    });
    for dll in DELAYED {
        assert!(!loaded(dll), "{dll} was loaded by playing an MP3");
    }
}

/// BS47: starting up with a saved playlist of MP3 files and playing one
/// loads none of the tracker, chip, game and MIDI libraries.
#[cfg(windows)]
#[test]
fn starting_up_and_playing_an_mp3_loads_none_of_the_four_libraries() {
    if std::env::var_os("BITSTREAM_START_UP_PROBE").is_some() {
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "ui::window_tests::start_up_with_a_saved_playlist_probe",
            "--nocapture",
        ])
        .env("BITSTREAM_START_UP_PROBE", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

thread_local! {
    /// What the Show in Explorer command asked the file manager to open.
    static REVEALED: std::cell::RefCell<Vec<crate::playlist::Reveal>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn record_reveal(folders: &[crate::playlist::Reveal]) {
    REVEALED.with(|seen| seen.borrow_mut().extend(folders.iter().cloned()));
}

/// BS48: Show in Explorer hands the file manager each folder once, with its
/// selected files; no window opens in the test.
#[test]
fn show_in_explorer_hands_the_folders_and_files_to_the_file_manager() {
    let mut window = Window::open("reveal", Window::silent());
    let files = three_tones();
    window.add(files.clone(), false);
    window.update(|player, _, _| player.reveal = record_reveal);
    select_rows(&mut window, &[0, 2]);
    window.act(ListAction(ListCommand::ShowInFiles));
    let seen = REVEALED.with(|seen| seen.borrow().clone());
    assert_eq!(seen.len(), 1, "one folder, once: {seen:?}");
    assert_eq!(seen[0].folder, files[0].parent().unwrap());
    assert_eq!(seen[0].files, [files[0].clone(), files[2].clone()]);
    // A file that is gone with its folder: a notice, nothing opened.
    REVEALED.with(|seen| seen.borrow_mut().clear());
    window.update(|player, _, cx| {
        let gone = crate::playlist::Entry::new(
            crate::playlist::Location::File(PathBuf::from("Z:/no-such-folder/Vesna.flac")),
            crate::media::TrackMeta::default(),
        );
        player.playlist.append(vec![gone]);
        player.refresh_view(cx);
        player.playlist.select_only(&[3]);
    });
    window.act(ListAction(ListCommand::ShowInFiles));
    assert!(REVEALED.with(|seen| seen.borrow().is_empty()));
    let notice = window.read(|player| player.notice.clone().map(|(line, _)| line));
    assert_eq!(
        notice.as_deref(),
        Some("Vesna.flac: the file and its folder are gone")
    );
}

/// BS48: the item is in the row menu and greyed when nothing selected has a
/// file.
#[test]
fn show_in_explorer_is_greyed_for_a_station() {
    let mut window = Window::open("reveal-grey", Window::silent());
    window.add(three_tones(), false);
    window.update(|player, _, cx| {
        let station = crate::playlist::Entry::new(
            crate::playlist::Location::Url("http://radio.example.com/jazz".into()),
            crate::media::TrackMeta::default(),
        );
        player.playlist.append(vec![station]);
        player.refresh_view(cx);
    });
    select_rows(&mut window, &[3]);
    assert!(!window.read(|player| player.playlist.has_revealable()));
    select_rows(&mut window, &[0, 3]);
    assert!(window.read(|player| player.playlist.has_revealable()));
    assert!(crate::reveal::LABEL.starts_with("Show in "));
}

fn png_bytes(width: u32, height: u32, shade: u8) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, shade])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A track of its own with `cover` already in the file, or none.
fn with_cover(name: &str, cover: Option<&[u8]>) -> PathBuf {
    let path = tagged(name, name, "Kalyna Drift");
    if let Some(png) = cover {
        let jpeg = crate::tags::normalize_cover(png).unwrap();
        let edit = crate::tags::Edit {
            cover: crate::tags::CoverChange::Replace(jpeg),
            ..Default::default()
        };
        crate::tags::write(&path, &edit).unwrap();
    }
    path
}

fn open_tags_for(window: &mut Window, files: &[PathBuf]) {
    window.add(files.to_vec(), false);
    let rows: Vec<usize> = (0..files.len()).collect();
    select_rows(window, &rows);
    window.act(OpenFileInfo);
}

fn cover_kind(window: &mut Window) -> &'static str {
    let (cx, view) = tag_window(window);
    view.read_with(&cx, |tags, _| tags.cover_kind())
}

/// Run `act` on the open File info window and let its background work end.
fn on_tags(
    window: &mut Window,
    act: impl FnOnce(&mut TagWindow, &mut gpui_kit::Window, &mut gpui_kit::Context<TagWindow>),
) {
    let (mut cx, view) = tag_window(window);
    view.update_in(&mut cx, act);
    for _ in 0..10 {
        window.wait(20);
    }
}

static PICKED: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

fn pick_the_prepared_file() -> Option<PathBuf> {
    PICKED.lock().unwrap().clone()
}

/// BS45: Replace... takes a picture file, shows it at once, and Save puts it
/// in the file as a JPEG that fits 1000 x 1000.
#[test]
fn a_cover_replaced_from_a_file_is_shown_and_saved() {
    let mut window = Window::open_in_root("cover-replace", Window::silent());
    let path = with_cover("cover-replace.flac", None);
    open_tags_for(&mut window, std::slice::from_ref(&path));
    assert_eq!(cover_kind(&mut window), "none");
    let picture =
        std::env::temp_dir().join(format!("bitstream-cover-pick-{}.png", std::process::id()));
    std::fs::write(&picture, png_bytes(2400, 1200, 40)).unwrap();
    *PICKED.lock().unwrap() = Some(picture.clone());
    on_tags(&mut window, |tags, _, cx| {
        tags.pick_image = pick_the_prepared_file;
        tags.choose_cover(cx);
    });
    assert_eq!(cover_kind(&mut window), "new", "shown before Save");
    assert_eq!(
        crate::tags::read(&path).unwrap().cover,
        None,
        "not written yet"
    );
    save_tags(&mut window);
    let stored = crate::tags::read(&path).unwrap().cover.expect("the cover");
    assert_eq!(stored.mime, "image/jpeg");
    let picture_size = image::load_from_memory(&stored.data).unwrap();
    assert_eq!((picture_size.width(), picture_size.height()), (1000, 500));
    assert_eq!(cover_kind(&mut window), "one");
    let _ = std::fs::remove_file(picture);
}

/// BS45: Paste takes the picture on the clipboard.
#[test]
fn a_cover_pasted_from_the_clipboard_is_saved() {
    let mut window = Window::open_in_root("cover-paste", Window::silent());
    let path = with_cover("cover-paste.flac", None);
    open_tags_for(&mut window, std::slice::from_ref(&path));
    let png = png_bytes(300, 200, 90);
    window
        .cx
        .write_to_clipboard(gpui_kit::ClipboardItem::new_image(
            &gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png),
        ));
    on_tags(&mut window, |tags, _, cx| tags.paste_cover(cx));
    assert_eq!(cover_kind(&mut window), "new");
    save_tags(&mut window);
    let stored = crate::tags::read(&path).unwrap().cover.expect("the cover");
    let picture = image::load_from_memory(&stored.data).unwrap();
    assert_eq!((picture.width(), picture.height()), (300, 200));
}

/// BS45: Remove takes the cover out when Save comes.
#[test]
fn a_removed_cover_leaves_the_file_on_save() {
    let mut window = Window::open_in_root("cover-remove", Window::silent());
    let path = with_cover("cover-remove.flac", Some(&png_bytes(64, 64, 10)));
    open_tags_for(&mut window, std::slice::from_ref(&path));
    assert_eq!(cover_kind(&mut window), "one");
    on_tags(&mut window, |tags, _, cx| tags.remove_cover(cx));
    assert_eq!(cover_kind(&mut window), "none");
    assert!(crate::tags::read(&path).unwrap().cover.is_some(), "not yet");
    save_tags(&mut window);
    assert_eq!(crate::tags::read(&path).unwrap().cover, None);
}

/// BS45: tracks with different covers say so.
#[test]
fn different_covers_are_several() {
    let mut window = Window::open_in_root("cover-several", Window::silent());
    let files = [
        with_cover("cover-several-a.flac", Some(&png_bytes(48, 48, 20))),
        with_cover("cover-several-b.flac", Some(&png_bytes(48, 48, 200))),
    ];
    open_tags_for(&mut window, &files);
    assert_eq!(cover_kind(&mut window), "several");
}

/// BS45: the same cover on every track shows once.
#[test]
fn the_same_cover_on_every_track_shows_once() {
    let mut window = Window::open_in_root("cover-same", Window::silent());
    let shared = png_bytes(48, 48, 20);
    let twins = [
        with_cover("cover-same-a.flac", Some(&shared)),
        with_cover("cover-same-b.flac", Some(&shared)),
    ];
    open_tags_for(&mut window, &twins);
    assert_eq!(cover_kind(&mut window), "one");
}

static BUSY_FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// A writer that finds the file in use the first time, as a playing track
/// is, and writes it after that.
fn busy_once(path: &std::path::Path, edit: &crate::tags::Edit) -> Result<(), crate::tags::Error> {
    if BUSY_FIRST.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err(crate::tags::Error::Busy);
    }
    crate::tags::write(path, edit)
}

/// BS45: an edit of the playing file waits, and is written once the track is
/// stopped.
#[test]
fn an_edit_of_the_playing_file_is_written_when_it_stops() {
    let mut window = Window::open_in_root("tags-busy", Window::silent());
    let path = tagged("tags-busy.flac", "Before", "Kalyna Drift");
    window.add(vec![path.clone()], true);
    window.wait(300);
    assert!(window.read(|player| player.engine.status() == Status::Playing));
    window.update(|player, _, _| player.write_tags = busy_once);
    select_rows(&mut window, &[0]);
    window.act(OpenFileInfo);
    type_tag(&mut window, "Title", "After");
    save_tags(&mut window);
    let (cx, view) = tag_window(&mut window);
    let line = view
        .read_with(&cx, |tags, _| tags.line())
        .expect("a notice");
    assert_eq!(
        line,
        "tags-busy.flac is playing: its changes are written when it ends"
    );
    assert_eq!(
        crate::tags::read(&path).unwrap().title.as_deref(),
        Some("Before"),
        "not written while it plays"
    );
    assert_eq!(window.read(|player| player.pending_tags.len()), 1);
    assert!(
        !view.read_with(&cx, |tags, _| tags.is_dirty()),
        "counts as saved"
    );
    // Playing on: nothing is written. Stopped: the retry writes it.
    window.update(|player, _, cx| player.retry_pending_tags(cx));
    assert_eq!(window.read(|player| player.pending_tags.len()), 1);
    window.act(Stop);
    for _ in 0..20 {
        window.wait(50);
        if window.read(|player| player.engine.status() == Status::Stopped) {
            break;
        }
    }
    // The engine lets the file go a moment after Stop: a retry that finds
    // it in use waits for the next look.
    for _ in 0..20 {
        window.update(|player, _, cx| {
            player.tags_retry_at = None;
            player.retry_pending_tags(cx);
        });
        for _ in 0..5 {
            window.wait(20);
        }
        if window.read(|player| player.pending_tags.is_empty()) {
            break;
        }
    }
    assert_eq!(window.read(|player| player.pending_tags.len()), 0);
    assert_eq!(
        crate::tags::read(&path).unwrap().title.as_deref(),
        Some("After")
    );
    let row = window.read(|player| player.playlist.get(0).unwrap().meta.title.clone());
    assert_eq!(row.as_deref(), Some("After"), "the row shows it too");
}

/// Add `files` and wait only for the rows, not for their tags.
fn add_rows_only(window: &mut Window, files: Vec<PathBuf>) {
    window.update(|player, _, cx| player.open(Open { files, play: false }, cx));
    for _ in 0..100 {
        if window.read(|player| player.adding.is_none() && !player.playlist.is_empty()) {
            return;
        }
        window.wait(20);
    }
}

/// BS49: the rows are there with the files' names before any tag is read,
/// and the reader fills them in.
#[test]
fn rows_show_at_once_and_the_reader_fills_in_their_tags() {
    let mut window = Window::open("instant-rows", Window::silent());
    let files = vec![
        tagged("instant-a.flac", "Rain over Podil", "Kalyna Drift"),
        tagged("instant-b.flac", "Late Trams", "Dnipro Ferry"),
    ];
    add_rows_only(&mut window, files);
    assert_eq!(window.read(|player| player.playlist.len()), 2);
    assert_eq!(window.read(|player| player.playlist.unread_count()), 2);
    let names = window.read(|player| {
        player
            .playlist
            .entries()
            .iter()
            .map(|entry| (entry.name(), entry.meta.duration))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        names,
        [
            ("instant-a".to_string(), None),
            ("instant-b".to_string(), None)
        ],
        "the file's name, no length yet"
    );
    window.finish_reading();
    let rows = window.read(|player| {
        player
            .playlist
            .entries()
            .iter()
            .map(|entry| (entry.name(), entry.meta.duration.is_some()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        rows,
        [
            ("Kalyna Drift - Rain over Podil".to_string(), true),
            ("Dnipro Ferry - Late Trams".to_string(), true)
        ]
    );
    assert_eq!(
        window.read(|player| player.reading),
        None,
        "the line is gone"
    );
}

/// BS49: Play on a row whose tags are not read yet plays at once, and the
/// row reads its tags as it starts.
#[test]
fn a_row_not_read_yet_plays_at_once() {
    let mut window = Window::open("instant-play", Window::silent());
    add_rows_only(
        &mut window,
        vec![tagged("instant-play.flac", "Podil at Six", "Kalyna Drift")],
    );
    assert_eq!(window.read(|player| player.playlist.unread_count()), 1);
    window.act(Play);
    window.wait(300);
    assert!(window.read(|player| player.engine.status() == Status::Playing));
    window.finish_reading();
    let title = window.read(|player| player.track.as_ref().and_then(|t| t.meta.title.clone()));
    assert_eq!(
        title.as_deref(),
        Some("Podil at Six"),
        "the title shows once read"
    );
}

/// BS49: an opened playlist file shows its titles and lengths at once.
#[test]
fn a_playlist_file_shows_its_titles_and_lengths_at_once() {
    let mut window = Window::open("instant-m3u", Window::silent());
    let song = tagged("instant-m3u.flac", "Tagged in the file", "Kalyna Drift");
    let list = std::env::temp_dir().join(format!("bitstream-instant-{}.m3u", std::process::id()));
    std::fs::write(
        &list,
        format!(
            "#EXTM3U\n#EXTINF:42,Named in the list\n{}\n#EXTINF:300,Gone - Missing\nmissing.mp3\n",
            song.display()
        ),
    )
    .unwrap();
    add_rows_only(&mut window, vec![list.clone()]);
    let rows = window.read(|player| {
        player
            .playlist
            .entries()
            .iter()
            .map(|entry| (entry.name(), entry.meta.duration))
            .collect::<Vec<_>>()
    });
    let _ = std::fs::remove_file(list);
    assert_eq!(
        rows,
        [
            ("Named in the list".to_string(), Some(42.)),
            ("Gone - Missing".to_string(), Some(300.))
        ]
    );
}

/// BS49: a playlist saved half read is finished by the next start.
#[test]
fn a_half_read_playlist_is_finished_at_the_next_start() {
    let files = [
        tagged("instant-start-a.flac", "First Light", "Kalyna Drift"),
        tagged("instant-start-b.flac", "Late Trams", "Kalyna Drift"),
    ];
    let saved = files.to_vec();
    let mut window = Window::open_prepared("instant-start", Window::silent(), false, move |data| {
        let entries: Vec<crate::playlist::Entry> = saved
            .iter()
            .map(|path| {
                let mut entry = crate::playlist::Entry::new(
                    crate::playlist::Location::File(path.clone()),
                    Default::default(),
                );
                entry.unread = true;
                entry
            })
            .collect();
        let json = crate::playlist::store::to_json(&entries, &Default::default()).unwrap();
        crate::config::write_atomic(&crate::config::playlist_path(data), &json).unwrap();
    });
    assert_eq!(window.read(|player| player.playlist.unread_count()), 2);
    window.finish_reading();
    let titles = window.read(|player| {
        player
            .playlist
            .entries()
            .iter()
            .map(|entry| entry.meta.title.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        titles,
        [
            Some("First Light".to_string()),
            Some("Late Trams".to_string())
        ]
    );
}

/// BS49: what is in sight is what the reader reads first, and follows the
/// scroll.
#[test]
fn the_rows_in_sight_follow_the_scroll() {
    let mut window = long_playlist("instant-visible");
    let first = window.read(|player| player.visible_rows().first().copied());
    assert_eq!(first, Some(10), "scrolled to the tenth row");
    window.update(|player, _, _| {
        player
            .list_scroll
            .scroll_to_item(25, gpui_kit::ScrollStrategy::Top);
    });
    window.draw();
    let moved = window.read(|player| player.visible_rows());
    assert_eq!(moved.first().copied(), Some(25));
    assert!(moved.len() >= 5);
}

/// The list's viewport: where it starts in the window, its height, and how
/// far it is scrolled, in pixels.
fn list_view(window: &mut Window) -> (f32, f32, f32) {
    window.read(|player| {
        let state = player.list_scroll.0.borrow();
        (
            f32::from(state.base_handle.bounds().origin.y),
            f32::from(state.base_handle.bounds().size.height),
            f32::from(state.base_handle.offset().y),
        )
    })
}

/// BS50: a track picked by hand with a double click doesn't move the list.
#[test]
fn a_double_clicked_row_does_not_move_the_list() {
    let mut window = long_playlist("hand-pick");
    let before = list_place(&mut window);
    let (top, _, offset) = list_view(&mut window);
    let row = 12;
    let y = top + offset + row as f32 * layout::PL_ROW_HEIGHT + layout::PL_ROW_HEIGHT / 2.;
    window.double_click(100., y);
    window.draw();
    assert_eq!(
        window.read(|player| player.playlist.current().map(|(index, _)| index)),
        Some(row),
        "the row started"
    );
    assert_eq!(
        list_place(&mut window),
        before,
        "the list stayed where it was"
    );
}

/// BS50: a row that shows only in part scrolls just enough to show whole.
#[test]
fn a_partly_hidden_row_picked_by_hand_scrolls_just_enough() {
    let mut window = long_playlist("hand-pick-partial");
    let row_height = layout::PL_ROW_HEIGHT;
    // Half a row past the whole ones: the last row in sight shows in part.
    window.update(|player, _, _| {
        let state = player.list_scroll.0.borrow();
        state.base_handle.set_offset(gpui_kit::point(
            gpui_kit::px(0.),
            gpui_kit::px(-(10. * row_height + 9.)),
        ));
    });
    window.draw();
    let (top, height, offset) = list_view(&mut window);
    let scrolled = -offset;
    let partly = ((scrolled + height) / row_height).floor() as usize;
    assert!(
        (scrolled + height) % row_height > 1.,
        "the row at the bottom is cut: {scrolled} {height}"
    );
    let y = top + height - 3.;
    window.double_click(100., y);
    window.draw();
    let (_, _, moved) = list_view(&mut window);
    let delta = (-moved) - scrolled;
    assert!(delta > 0. && delta < row_height, "scrolled by {delta}");
    assert!(
        (-moved) + height >= (partly + 1) as f32 * row_height - 0.5,
        "the row shows whole now"
    );
    assert_eq!(
        window.read(|player| player.playlist.current().map(|(index, _)| index)),
        Some(partly)
    );
}

/// MusicBrainz's answer in these tests, or why it didn't come.
struct FakeMusicBrainz(Result<&'static str, &'static str>);

impl crate::lookup::musicbrainz::Client for FakeMusicBrainz {
    fn get(&self, _: &str) -> Result<String, crate::lookup::musicbrainz::Error> {
        match self.0 {
            Ok(body) => Ok(body.to_string()),
            Err(why) => Err(crate::lookup::musicbrainz::Error::Offline(why.to_string())),
        }
    }
}

const FOUND: &str = r#"{"recordings": [
  {"title": "Obijmy", "length": 1000,
   "artist-credit": [{"name": "Okean Elzy"}],
   "releases": [{"title": "Gloria", "date": "2005-03-01",
                 "artist-credit": [{"name": "Okean Elzy"}],
                 "media": [{"position": 1, "track-count": 12, "track": [{"number": "3"}]}]}],
   "genres": [{"name": "rock", "count": 3}]},
  {"title": "Obijmy (live)", "artist-credit": [{"name": "Okean Elzy"}],
   "releases": [{"title": "Live", "date": "2012"}]}
]}"#;

fn search_with(window: &mut Window, answer: Result<&'static str, &'static str>) {
    on_tags(window, |tags, window, cx| {
        tags.client = std::sync::Arc::new(FakeMusicBrainz(answer));
        tags.find_info(window, cx);
    });
}

/// BS44: Find info searches, the best candidate fills the empty fields and
/// offers the ones that differ; ticking takes the found value; Save writes.
#[test]
fn find_info_fills_empty_fields_and_offers_the_ones_that_differ() {
    let mut window = Window::open_in_root("find-info", Window::silent());
    let path = tagged("find-info.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    assert_eq!(tag_text(&mut window, "Album"), "");
    search_with(&mut window, Ok(FOUND));
    // The empty fields were filled at once; the one that differs was not.
    assert_eq!(tag_text(&mut window, "Album"), "Gloria");
    assert_eq!(tag_text(&mut window, "Year"), "2005");
    assert_eq!(tag_text(&mut window, "Genre"), "rock");
    assert_eq!(tag_text(&mut window, "Track"), "3");
    assert_eq!(
        tag_text(&mut window, "Title"),
        "Obijmy",
        "the same: unchanged"
    );
    assert_eq!(
        tag_text(&mut window, "Artist"),
        "Kalyna Drift",
        "kept until ticked"
    );
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.offers_summary()),
        [("Artist".to_string(), "Okean Elzy".to_string(), false)]
    );
    assert_eq!(view.read_with(&cx, |tags, _| tags.found_count()), 2);
    // Nothing is written before Save.
    assert_eq!(crate::tags::read(&path).unwrap().album, None);
    on_tags(&mut window, |tags, window, cx| {
        tags.tick_offer(0, true, window, cx)
    });
    assert_eq!(
        tag_text(&mut window, "Artist"),
        "Okean Elzy",
        "ticked: replaced"
    );
    on_tags(&mut window, |tags, window, cx| {
        tags.tick_offer(0, false, window, cx)
    });
    assert_eq!(
        tag_text(&mut window, "Artist"),
        "Kalyna Drift",
        "unticked: back"
    );
    on_tags(&mut window, |tags, window, cx| {
        tags.tick_offer(0, true, window, cx)
    });
    save_tags(&mut window);
    let fields = crate::tags::read(&path).unwrap();
    assert_eq!(fields.album.as_deref(), Some("Gloria"));
    assert_eq!(fields.year.as_deref(), Some("2005"));
    assert_eq!(fields.artist.as_deref(), Some("Okean Elzy"));
    assert_eq!(fields.track, Some(3));
}

/// BS44: picking another candidate takes the first one's values out.
#[test]
fn another_candidate_replaces_what_the_first_put_in() {
    let mut window = Window::open_in_root("find-info-other", Window::silent());
    let path = tagged("find-info-other.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    search_with(&mut window, Ok(FOUND));
    assert_eq!(tag_text(&mut window, "Album"), "Gloria");
    on_tags(&mut window, |tags, window, cx| tags.pick(1, window, cx));
    assert_eq!(tag_text(&mut window, "Album"), "Live");
    assert_eq!(tag_text(&mut window, "Year"), "2012");
    assert_eq!(
        tag_text(&mut window, "Genre"),
        "",
        "the first's genre is out"
    );
    assert_eq!(tag_text(&mut window, "Track"), "");
}

/// BS44: nothing found changes nothing, and says so.
#[test]
fn find_info_with_no_match_says_so_and_changes_nothing() {
    let mut window = Window::open_in_root("find-info-none", Window::silent());
    let path = tagged("find-info-none.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    search_with(&mut window, Ok(r#"{"recordings": []}"#));
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.line()).as_deref(),
        Some("MusicBrainz knows no recording like this")
    );
    assert!(!view.read_with(&cx, |tags, _| tags.is_dirty()));
    assert_eq!(tag_text(&mut window, "Album"), "");
}

/// BS44: no network gives a plain message.
#[test]
fn find_info_offline_says_why() {
    let mut window = Window::open_in_root("find-info-offline", Window::silent());
    let path = tagged("find-info-offline.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    search_with(&mut window, Err("no connection"));
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.line()).as_deref(),
        Some("Couldn't reach MusicBrainz: no connection")
    );
}

/// What AcoustID says in these tests, or how it fails.
enum Heard {
    Recording(&'static str),
    Nothing,
    Offline,
    BadKey,
}

struct FakeAcoustid(Heard);

impl crate::lookup::acoustid::Client for FakeAcoustid {
    fn lookup(
        &self,
        print: &crate::lookup::fingerprint::Fingerprint,
    ) -> Result<String, crate::lookup::acoustid::Error> {
        use crate::lookup::acoustid::Error;
        // A track whose fingerprint text says "quiet" is one nobody knows.
        match &self.0 {
            Heard::Recording(id) if !print.encoded.contains("quiet") => Ok(format!(
                r#"{{"status": "ok", "results": [{{"score": 0.96, "recordings": [{{"id": "{id}"}}]}}]}}"#
            )),
            Heard::Recording(_) | Heard::Nothing => {
                Ok(r#"{"status": "ok", "results": []}"#.to_string())
            }
            Heard::Offline => Err(Error::Offline("no connection".into())),
            Heard::BadKey => Err(Error::InvalidKey),
        }
    }
}

/// A listener that hears every file as its own name, 252 seconds long.
fn hears(answer: Heard) -> crate::lookup::Sound {
    crate::lookup::Sound {
        listen: std::sync::Arc::new(|path| {
            Ok(crate::lookup::fingerprint::Fingerprint {
                encoded: path.file_name().unwrap().to_string_lossy().into_owned(),
                seconds: 252,
            })
        }),
        client: std::sync::Arc::new(FakeAcoustid(answer)),
    }
}

/// MusicBrainz with a recording AcoustID can name, and the text search.
struct SoundMusicBrainz;

impl crate::lookup::musicbrainz::Client for SoundMusicBrainz {
    fn get(&self, url: &str) -> Result<String, crate::lookup::musicbrainz::Error> {
        if url.contains("/recording/") {
            return Ok(r#"{"id": "rec-sound", "title": "Obijmy", "length": 252000,
                "artist-credit": [{"name": "Okean Elzy"}],
                "releases": [{"id": "rel-gloria", "title": "Gloria", "date": "2005-03-01",
                              "status": "Official",
                              "release-group": {"primary-type": "Album", "secondary-types": []},
                              "media": [{"position": 1, "track-count": 12, "track": [{"number": "3"}]}]}]}"#
                .to_string());
        }
        FakeMusicBrainz(Ok(FOUND)).get(url)
    }
}

fn find_by_sound(window: &mut Window, heard: Heard) {
    on_tags(window, |tags, window, cx| {
        tags.client = std::sync::Arc::new(SoundMusicBrainz);
        tags.sound = Some(hears(heard));
        tags.find_info(window, cx);
    });
}

/// BS44: Find info recognises the track by its sound: that candidate comes
/// first and fills the fields, marked "by sound" and sure, with the text
/// search's candidates after it.
#[test]
fn find_info_recognises_a_track_by_its_sound_and_lists_it_first() {
    let mut window = Window::open_in_root("find-info-sound", Window::silent());
    let path = tagged("Track 07.flac", "Track 07", "");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    find_by_sound(&mut window, Heard::Recording("rec-sound"));
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.found_sources()),
        ["by sound", "by name", "by name"]
    );
    assert!(
        view.read_with(&cx, |tags, _| tags.found_sure())[0],
        "0.96 and 252 s against 252 s"
    );
    assert_eq!(tag_text(&mut window, "Album"), "Gloria");
    assert_eq!(tag_text(&mut window, "Track"), "3");
    assert_eq!(
        tag_text(&mut window, "Title"),
        "Track 07",
        "the wrong tag is offered, not overwritten"
    );
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.offers_summary())
            .iter()
            .find(|(field, _, _)| field == "Title")
            .map(|(_, found, _)| found.clone()),
        Some("Obijmy".to_string())
    );
    assert_eq!(view.read_with(&cx, |tags, _| tags.line()), None);
}

/// BS44: when the sound is not known the text search's candidates are all
/// there is, and nothing is said about it.
#[test]
fn find_info_falls_back_to_the_name_when_sound_knows_nothing() {
    let mut window = Window::open_in_root("find-info-quiet", Window::silent());
    let path = tagged("find-info-quiet.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    find_by_sound(&mut window, Heard::Nothing);
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.found_sources()),
        ["by name", "by name"]
    );
    assert_eq!(view.read_with(&cx, |tags, _| tags.line()), None);
}

/// BS44: AcoustID unreachable: the text search runs and the line says so.
#[test]
fn find_info_says_when_acoustid_was_unreachable() {
    let mut window = Window::open_in_root("find-info-acoustid-off", Window::silent());
    let path = tagged("find-info-acoustid-off.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    find_by_sound(&mut window, Heard::Offline);
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.line()).as_deref(),
        Some("AcoustID was unreachable, found by name only")
    );
    assert_eq!(view.read_with(&cx, |tags, _| tags.found_count()), 2);
}

/// BS44: a refused client key: the text search runs and the line says
/// recognition by sound isn't available.
#[test]
fn find_info_says_when_recognition_by_sound_is_not_available() {
    let mut window = Window::open_in_root("find-info-bad-key", Window::silent());
    let path = tagged("find-info-bad-key.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    find_by_sound(&mut window, Heard::BadKey);
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.line()).as_deref(),
        Some("Recognition by sound isn't available")
    );
    assert_eq!(view.read_with(&cx, |tags, _| tags.found_count()), 2);
}

/// BS44: while the track's sound is fingerprinted the line says so.
#[test]
fn the_line_says_the_track_is_listened_to_while_it_is() {
    let mut window = Window::open_in_root("find-info-listening", Window::silent());
    let path = tagged("find-info-listening.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    on_tags(&mut window, |tags, _, _| tags.show_listening());
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.line()).as_deref(),
        Some("Listening to the track...")
    );
}

/// MusicBrainz for the table tests that count the text searches.
struct CountingSoundMusicBrainz;

static TEXT_SEARCHES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl crate::lookup::musicbrainz::Client for CountingSoundMusicBrainz {
    fn get(&self, url: &str) -> Result<String, crate::lookup::musicbrainz::Error> {
        if url.contains("/recording/") {
            return SoundMusicBrainz.get(url);
        }
        TEXT_SEARCHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        TableMusicBrainz.get(url)
    }
}

/// BS45: in the table a row sound recognises makes no text request; the
/// rows it doesn't know are searched by name, and each row says which.
#[test]
fn the_table_searches_by_name_only_the_rows_sound_did_not_find() {
    TEXT_SEARCHES.store(0, std::sync::atomic::Ordering::SeqCst);
    let (mut window, files) = table_window("table-sound");
    window.update(|player, _, _| {
        player.lookup_client = Some(std::sync::Arc::new(CountingSoundMusicBrainz));
        // The first file is the only one the sound is known for.
        player.lookup_sound = Some(crate::lookup::Sound {
            listen: std::sync::Arc::new(|path| {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                Ok(crate::lookup::fingerprint::Fingerprint {
                    encoded: if name.ends_with("-a.flac") {
                        name
                    } else {
                        format!("quiet-{name}")
                    },
                    seconds: 252,
                })
            }),
            client: std::sync::Arc::new(FakeAcoustid(Heard::Recording("rec-sound"))),
        });
    });
    assert_eq!(files.len(), 3);
    find_for_all(&mut window);
    wait_for_table(&mut window);
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.table_sources()),
        [Some(("by sound", true)), Some(("by name", false)), None]
    );
    assert_eq!(
        TEXT_SEARCHES.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the second and the third track, not the first"
    );
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.table_status())
            .as_deref(),
        Some("Found 2 of 3 tracks, 1 of them sure")
    );
}

/// BS45: a table whose tracks AcoustID could not be asked about says so
/// once, and still searches every row by name.
#[test]
fn the_table_says_once_that_acoustid_was_unreachable() {
    let (mut window, _) = table_window("table-sound-off");
    window.update(|player, _, _| {
        player.lookup_sound = Some(hears(Heard::Offline));
    });
    find_for_all(&mut window);
    wait_for_table(&mut window);
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.table_status())
            .as_deref(),
        Some("Found 2 of 3 tracks, 1 of them sure. AcoustID was unreachable, found by name only")
    );
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.table_sources())[0],
        Some(("by name", true))
    );
}

/// A recording on five releases of one album: three on CD in the US that
/// differ in their dates, one digital, one on CD with no country, and the
/// first two so alike that their whole text is the same.
const ALBUM_RECORDING: &str = r#"{"id": "rec-sound", "title": "High Wire Escape Artist",
    "length": 252000, "artist-credit": [{"name": "Boysetsfire"}],
    "releases": [
      {"id": "r1", "title": "Tomorrow Come Today", "date": "2003-02-04", "country": "US",
       "status": "Official", "release-group": {"primary-type": "Album", "secondary-types": []},
       "media": [{"format": "CD", "position": 1, "track-count": 12, "track": [{"number": "5"}]}]},
      {"id": "r2", "title": "Tomorrow Come Today", "date": "2003-02-04", "country": "US",
       "status": "Official", "release-group": {"primary-type": "Album", "secondary-types": []},
       "media": [{"format": "CD", "position": 1, "track-count": 12, "track": [{"number": "5"}]}]},
      {"id": "r3", "title": "Tomorrow Come Today", "date": "2003-02-11", "country": "US",
       "status": "Official", "release-group": {"primary-type": "Album", "secondary-types": []},
       "media": [{"format": "CD", "position": 1, "track-count": 12, "track": [{"number": "5"}]}]},
      {"id": "r4", "title": "Tomorrow Come Today", "date": "2003", "country": "XW",
       "status": "Official", "release-group": {"primary-type": "Album", "secondary-types": []},
       "media": [{"format": "Digital Media", "position": 1, "track-count": 12,
                  "track": [{"number": "5"}]}]},
      {"id": "r5", "title": "Tomorrow Come Today", "date": "2003-03-01", "country": "GB",
       "status": "Official", "release-group": {"primary-type": "Album", "secondary-types": []},
       "media": [{"format": "CD", "position": 1, "track-count": 12, "track": [{"number": "5"}]}]}
    ]}"#;

struct AlbumMusicBrainz;

impl crate::lookup::musicbrainz::Client for AlbumMusicBrainz {
    fn get(&self, url: &str) -> Result<String, crate::lookup::musicbrainz::Error> {
        if url.contains("/recording/") {
            return Ok(ALBUM_RECORDING.to_string());
        }
        FakeMusicBrainz(Ok(FOUND)).get(url)
    }
}

/// BS56: releases of one album are told apart by date, medium, country and
/// track; the two that read the same are one row; by-name rows still show.
#[test]
fn releases_of_one_album_read_differently_and_by_name_rows_still_show() {
    let mut window = Window::open_in_root("find-info-releases", Window::silent());
    let path = tagged(
        "find-info-releases.flac",
        "High Wire Escape Artist",
        "Boysetsfire",
    );
    open_tags_for(&mut window, std::slice::from_ref(&path));
    on_tags(&mut window, |tags, window, cx| {
        tags.client = std::sync::Arc::new(AlbumMusicBrainz);
        tags.sound = Some(hears(Heard::Recording("rec-sound")));
        tags.find_info(window, cx);
    });
    let (cx, view) = tag_window(&mut window);
    let labels = view.read_with(&cx, |tags, _| tags.found_labels());
    let sources = view.read_with(&cx, |tags, _| tags.found_sources());
    assert!(
        labels.contains(
            &"Tomorrow Come Today - Boysetsfire (2003-02-04), CD, US, track 5/12".to_string()
        ),
        "{labels:?}"
    );
    let mut unique = labels.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        labels.len(),
        "no two rows read the same: {labels:?}"
    );
    assert_eq!(
        sources
            .iter()
            .filter(|source| **source == "by sound")
            .count(),
        4,
        "five releases, two of them alike: four rows"
    );
    assert!(sources.contains(&"by name"), "{sources:?}");
    assert!(labels.iter().any(|l| l.contains("Digital Media, XW")));
}

/// The File info window's own size, in pixels.
fn tags_window_height(cx: &mut VisualTestContext) -> f32 {
    cx.update(|window, _| f32::from(window.bounds().size.height))
}

/// BS45: at 100% and at 150% the fields column has nothing below its edge to
/// scroll to, so every field's box is in view, and the column is inside the
/// window.
#[test]
fn every_field_of_the_file_info_window_lies_inside_the_window() {
    for scale in [100u16, 150] {
        let mut settings = Window::silent();
        settings.scale = scale;
        let mut window = Window::open_in_root(&format!("tags-bounds-{scale}"), settings);
        let path = tagged(&format!("tags-bounds-{scale}.flac"), "Obijmy", "Okean Elzy");
        open_tags_for(&mut window, std::slice::from_ref(&path));
        on_tags(&mut window, |_, _, cx| cx.notify());
        let (mut cx, view) = tag_window(&mut window);
        let whole = tags_window_height(&mut cx);
        let (column, hidden) = view.read_with(&cx, |tags, _| tags.fields_fit());
        assert!(column > 0., "the column was laid out at {scale}%");
        assert!(
            hidden <= 0.5,
            "{hidden}px of the fields are below the column at {scale}%"
        );
        assert!(
            column < whole,
            "the column is inside the window at {scale}%"
        );
        assert!(
            (whole / (f32::from(scale) / 100.) - 680.).abs() < 1.,
            "the window is 680 tall at 100%"
        );
    }
}

/// BS56: more candidates than fit scroll inside their own area; no row is
/// cut by the window's edge, and the wheel reaches the last one.
#[test]
fn the_candidate_list_scrolls_instead_of_clipping() {
    let mut window = Window::open_in_root("find-info-scroll", Window::silent());
    let path = tagged("find-info-scroll.flac", "Obijmy", "Okean Elzy");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    on_tags(&mut window, |tags, _, cx| {
        let many = (0..40)
            .map(|n| crate::lookup::musicbrainz::Candidate {
                title: "Obijmy".into(),
                artist: "Okean Elzy".into(),
                release: Some(crate::lookup::musicbrainz::Release {
                    title: format!("Album {n}"),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .collect();
        tags.show_found(many);
        cx.notify();
    });
    let (mut cx, view) = tag_window(&mut window);
    let whole = tags_window_height(&mut cx);
    let (bottom, height, hidden, offset) = view.read_with(&cx, |tags, _| tags.found_fit());
    assert!(bottom <= whole, "the area ends inside the window");
    assert!(height > 60., "the area has room for rows");
    assert!(
        hidden > 100.,
        "forty rows do not fit, the rest scrolls: {hidden}"
    );
    assert_eq!(offset, 0., "it starts at the first row");
    let wheel = gpui_kit::ScrollEvent {
        position: gpui_kit::point(px(600.), px(bottom - height / 2.)),
        delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-100_000.))),
        ..Default::default()
    };
    cx.simulate_event(wheel);
    cx.run_until_parked();
    let (_, _, hidden, offset) = view.read_with(&cx, |tags, _| tags.found_fit());
    assert!(
        (offset + hidden).abs() < 1.,
        "the wheel reached the end: offset {offset}, {hidden} to go"
    );
}

/// BS51: a seek shows its place at once and never the old one on the
/// frames after it, however late the engine carries it out.
#[test]
fn a_seek_shows_its_target_at_once_and_never_the_old_place() {
    let mut window = Window::open("seek-hold", Window::silent());
    window.add(three_tones(), true);
    window.wait(400);
    assert!(window.read(|player| player.engine.status() == Status::Playing));
    let duration = window
        .read(|player| player.current_duration())
        .expect("a length");
    let before = window.read(|player| player.position());
    let target = duration * 0.8;
    assert!(before < target - 0.5, "{before} is far from {target}");
    // Sampled as fast as the window can look, while the engine's thread
    // takes the command and does it.
    let shown = window.update(|player, _, cx| {
        player.seek_to(0.8, cx);
        (0..400).map(|_| player.position()).collect::<Vec<f64>>()
    });
    assert!(
        (shown[0] - target).abs() < 0.2,
        "at once: {} for {target}",
        shown[0]
    );
    let lowest = shown.iter().copied().fold(f64::MAX, f64::min);
    assert!(
        lowest > target - 0.05,
        "the old place showed again: {lowest}"
    );
    // Once the engine has gone there it runs on from the target.
    window.wait(150);
    let after = window.read(|player| player.position());
    assert!(after >= target - 0.05 && after < target + 1., "{after}");
}

/// MusicBrainz in the table tests: answers by what the query asks for.
struct TableMusicBrainz;

impl crate::lookup::musicbrainz::Client for TableMusicBrainz {
    fn get(&self, url: &str) -> Result<String, crate::lookup::musicbrainz::Error> {
        let query = url::form_urlencoded_query(url);
        if query.contains("\"Druh\"") && FAIL_DRUH.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::lookup::musicbrainz::Error::Offline(
                "no connection".into(),
            ));
        }
        let body = if query.contains("\"Obijmy\"") {
            r#"{"recordings": [{"title": "Obijmy", "artist-credit": [{"name": "Okean Elzy"}],
              "releases": [{"title": "Gloria", "date": "2005-03-01",
                            "media": [{"position": 1, "track-count": 12, "track": [{"number": "3"}]}]}]}]}"#
        } else if query.contains("\"Druh\"") {
            r#"{"recordings": [
              {"title": "Druh (remix)", "artist-credit": [{"name": "Okean Elzy"}],
               "releases": [{"title": "Remixes", "date": "2011"}]},
              {"title": "Druh", "artist-credit": [{"name": "Somebody Else"}],
               "releases": [{"title": "Covers", "date": "2014"}]}]}"#
        } else {
            r#"{"recordings": []}"#
        };
        Ok(body.to_string())
    }
}

mod url {
    /// The `query` parameter of a search address.
    pub fn form_urlencoded_query(url: &str) -> String {
        reqwest::Url::parse(url)
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == "query")
            .map(|(_, value)| value.into_owned())
            .unwrap_or_default()
    }
}

static REQUESTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What a batch calls before each request: counted, and at the second one
/// Cancel is pressed, as a user would between two requests.
fn counted_pace() {
    let number = REQUESTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let cancelling = number == 1 && CANCEL_AT_SECOND.load(std::sync::atomic::Ordering::SeqCst);
    if let Some(cancel) = super::tag_window::lookup_table::LAST_CANCEL
        .lock()
        .unwrap()
        .as_ref()
        .filter(|_| cancelling)
    {
        cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

static CANCEL_AT_SECOND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Three tracks in a window whose Find info uses the table client: one the
/// search is sure of, one it is not, one it knows nothing of. The first has
/// an album already.
fn table_window(name: &str) -> (Window, Vec<PathBuf>) {
    let mut window = Window::open_in_root(name, Window::silent());
    // An open window holds the other window tests back, so only this test's
    // requests are counted from here on.
    REQUESTS.store(0, std::sync::atomic::Ordering::SeqCst);
    let files = vec![
        tagged(&format!("{name}-a.flac"), "Obijmy", "Okean Elzy"),
        tagged(&format!("{name}-b.flac"), "Druh", "Okean Elzy"),
        tagged(&format!("{name}-c.flac"), "Nowhere", "Okean Elzy"),
    ];
    let album = crate::tags::Edit {
        album: crate::tags::Change::Set("Old Album".into()),
        ..Default::default()
    };
    crate::tags::write(&files[0], &album).unwrap();
    window.update(|player, _, _| {
        player.lookup_client = Some(std::sync::Arc::new(TableMusicBrainz));
        player.lookup_pacing = Some(crate::lookup::musicbrainz::Pacing {
            pace: std::sync::Arc::new(|_| counted_pace()),
            pause: std::sync::Arc::new(|_| {}),
        });
    });
    window.add(files.clone(), false);
    (window, files)
}

fn find_for_all(window: &mut Window) {
    select_rows(window, &[0, 1, 2]);
    window.act(OpenFileInfo);
    // A window that was open is replaced by one for these tracks.
    window.wait(150);
    on_tags(window, |tags, window, cx| tags.find_info(window, cx));
}

fn wait_for_table(window: &mut Window) {
    for _ in 0..300 {
        let (cx, view) = tag_window(window);
        if view.read_with(&cx, |tags, _| tags.in_table() && !tags.table_running()) {
            return;
        }
        window.wait(20);
    }
    panic!("the table did not finish");
}

fn table(window: &mut Window) -> Vec<(String, String, bool)> {
    let (cx, view) = tag_window(window);
    view.read_with(&cx, |tags, _| tags.table_summary())
}

/// BS45: Find info in the window of several tracks searches every
/// track; sure rows come ticked, unsure ones not, and a track MusicBrainz
/// doesn't know can't be ticked.
#[test]
fn find_info_for_many_tracks_fills_a_table_with_sure_rows_ticked() {
    let (mut window, files) = table_window("table-fill");
    find_for_all(&mut window);
    wait_for_table(&mut window);
    let rows = table(&mut window);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].0, "Okean Elzy - Obijmy");
    assert_eq!(rows[0].1, "Okean Elzy - Obijmy, Gloria (2005), 3/12");
    assert!(rows[0].2, "a sure match is ticked");
    assert!(!rows[1].2, "an unsure one is not");
    assert_eq!(rows[2].1, "nothing found");
    on_tags(&mut window, |tags, _, cx| tags.tick_row(2, true, cx));
    assert!(!table(&mut window)[2].2, "nothing found: no tick");
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.table_status())
            .as_deref(),
        Some("Found 2 of 3 tracks, 1 of them sure")
    );
    assert_eq!(
        REQUESTS.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "the rate limit before each"
    );
    // Back returns to the fields and writes nothing.
    on_tags(&mut window, |tags, _, cx| tags.back(cx));
    let (cx, view) = tag_window(&mut window);
    assert!(!view.read_with(&cx, |tags, _| tags.in_table()));
    assert_eq!(crate::tags::read(&files[0]).unwrap().year, None);
}

/// BS45: Cancel keeps what was found and no request goes out after it.
#[test]
fn cancel_keeps_the_rows_found_so_far() {
    let (mut window, _) = table_window("table-cancel");
    CANCEL_AT_SECOND.store(true, std::sync::atomic::Ordering::SeqCst);
    find_for_all(&mut window);
    wait_for_table(&mut window);
    CANCEL_AT_SECOND.store(false, std::sync::atomic::Ordering::SeqCst);
    let rows = table(&mut window);
    assert_eq!(
        rows[0].1, "Okean Elzy - Obijmy, Gloria (2005), 3/12",
        "kept"
    );
    assert_eq!(rows[1].1, "waiting");
    assert_eq!(rows[2].1, "waiting");
    assert_eq!(
        REQUESTS.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "no request after Cancel"
    );
}

/// BS45: another candidate of a row becomes its match and ticks it.
#[test]
fn picking_another_candidate_of_a_row_ticks_it() {
    let (mut window, _) = table_window("table-pick");
    find_for_all(&mut window);
    wait_for_table(&mut window);
    let before = table(&mut window)[1].clone();
    assert!(!before.2);
    on_tags(&mut window, |tags, _, cx| tags.pick_row_candidate(1, 1, cx));
    let after = table(&mut window)[1].clone();
    assert!(after.2, "ticked");
    assert_ne!(after.1, before.1, "the match changed");
}

/// BS45: Save ticked writes the ticked rows only, fills what is empty and
/// keeps a different value unless the switch is on; the rows show it.
#[test]
fn save_ticked_writes_only_ticked_rows_and_the_switch_decides_on_filled_fields() {
    let (mut window, files) = table_window("table-save");
    find_for_all(&mut window);
    wait_for_table(&mut window);
    on_tags(&mut window, |tags, window, cx| tags.save_table(window, cx));
    for _ in 0..100 {
        let (cx, view) = tag_window(&mut window);
        if !view.read_with(&cx, |tags, _| tags.in_table()) {
            break;
        }
        window.wait(20);
    }
    let first = crate::tags::read(&files[0]).unwrap();
    assert_eq!(
        first.album.as_deref(),
        Some("Old Album"),
        "a value already there stays"
    );
    assert_eq!(
        first.year.as_deref(),
        Some("2005"),
        "an empty field is filled"
    );
    assert_eq!(first.track, Some(3));
    assert_eq!(
        crate::tags::read(&files[1]).unwrap().year,
        None,
        "unticked: untouched"
    );
    assert_eq!(crate::tags::read(&files[2]).unwrap().year, None);
    let row = window.read(|player| player.playlist.get(0).unwrap().meta.track);
    assert_eq!(row, Some(3), "the playlist row shows it");
    // Again with the switch on: the album is replaced.
    find_for_all(&mut window);
    wait_for_table(&mut window);
    on_tags(&mut window, |tags, _, cx| tags.replace_existing(true, cx));
    on_tags(&mut window, |tags, window, cx| tags.save_table(window, cx));
    for _ in 0..100 {
        let (cx, view) = tag_window(&mut window);
        if !view.read_with(&cx, |tags, _| tags.in_table()) {
            break;
        }
        window.wait(20);
    }
    assert_eq!(
        crate::tags::read(&files[0]).unwrap().album.as_deref(),
        Some("Gloria")
    );
}

/// The Cover Art Archive in these tests: a cover of its own shade for each
/// release that has one, no cover for "rel-bare", and no connection while
/// `offline`. It notes what it was asked for.
#[derive(Clone, Default)]
struct FakeCovers {
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    offline: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl FakeCovers {
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn set_offline(&self, offline: bool) {
        self.offline
            .store(offline, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The picture the archive has for `release`.
fn archived(release: &str) -> Vec<u8> {
    png_bytes(1200, 1200, release.bytes().last().unwrap())
}

/// The same picture as a file stores it.
fn stored(release: &str) -> Vec<u8> {
    crate::tags::normalize_cover(&archived(release)).unwrap()
}

impl crate::lookup::covers::Client for FakeCovers {
    fn front(&self, release: &str) -> Result<Option<Vec<u8>>, crate::lookup::covers::Error> {
        self.asked.lock().unwrap().push(release.to_string());
        if self.offline.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::lookup::covers::Error::Offline(
                "no connection".into(),
            ));
        }
        Ok((release != "rel-bare").then(|| archived(release)))
    }
}

/// One recording on three releases: two with a cover, one without.
const COVERED: &str = r#"{"recordings": [
  {"title": "Obijmy", "length": 1000, "artist-credit": [{"name": "Okean Elzy"}],
   "releases": [{"id": "rel-a", "title": "Gloria", "date": "2005"},
                {"id": "rel-b", "title": "Live", "date": "2012"},
                {"id": "rel-bare", "title": "Best of", "date": "2020"}]}
]}"#;

/// A File info window for one track, with `cover` in the file or none, whose
/// Find info knows [`COVERED`].
fn covers_window(name: &str, cover: Option<&[u8]>) -> (Window, PathBuf, FakeCovers) {
    let mut window = Window::open_in_root(name, Window::silent());
    let archive = FakeCovers::default();
    let given = archive.clone();
    window.update(|player, _, _| player.lookup_covers = Some(std::sync::Arc::new(given)));
    let path = with_cover(&format!("{name}.flac"), cover);
    open_tags_for(&mut window, std::slice::from_ref(&path));
    (window, path, archive)
}

/// What the window says about the found cover once the archive answered.
fn found_cover(window: &mut Window) -> String {
    for _ in 0..200 {
        let (cx, view) = tag_window(window);
        let said = view.read_with(&cx, |tags, _| tags.found_cover());
        if said != "Loading the cover..." {
            return said;
        }
        window.wait(20);
    }
    panic!("the cover didn't come");
}

fn cover_in(path: &std::path::Path) -> Option<Vec<u8>> {
    crate::tags::read(path)
        .unwrap()
        .cover
        .map(|cover| cover.data)
}

/// BS45: a track without a cover gets the one of the release found, in the
/// file on Save and not before.
#[test]
fn a_found_cover_fills_an_empty_place_and_save_writes_it() {
    let (mut window, path, archive) = covers_window("found-cover", None);
    search_with(&mut window, Ok(COVERED));
    assert_eq!(found_cover(&mut window), "filled");
    assert_eq!(cover_kind(&mut window), "new", "shown before Save");
    assert_eq!(cover_in(&path), None, "not written yet");
    save_tags(&mut window);
    assert_eq!(cover_in(&path), Some(stored("rel-a")));
    assert_eq!(cover_kind(&mut window), "one");
    assert_eq!(
        found_cover(&mut window),
        "nothing",
        "the track has it: nothing to say"
    );
    assert_eq!(archive.asked(), ["rel-a"]);
}

/// BS45: a track that has a cover keeps it until the found one is ticked.
#[test]
fn a_found_cover_is_offered_beside_the_tracks_own() {
    let own = png_bytes(64, 64, 10);
    let (mut window, path, _) = covers_window("found-cover-offer", Some(&own));
    let before = cover_in(&path);
    search_with(&mut window, Ok(COVERED));
    assert_eq!(found_cover(&mut window), "offered");
    assert_eq!(cover_kind(&mut window), "one", "its own stays");
    on_tags(&mut window, |tags, _, cx| tags.tick_found_cover(true, cx));
    assert_eq!(found_cover(&mut window), "taken");
    assert_eq!(cover_kind(&mut window), "new");
    on_tags(&mut window, |tags, _, cx| tags.tick_found_cover(false, cx));
    assert_eq!(found_cover(&mut window), "offered");
    assert_eq!(cover_kind(&mut window), "one", "unticked: its own is back");
    assert_eq!(cover_in(&path), before);
    on_tags(&mut window, |tags, window, cx| tags.use_all(window, cx));
    assert_eq!(
        found_cover(&mut window),
        "taken",
        "all found values: it too"
    );
    save_tags(&mut window);
    assert_eq!(cover_in(&path), Some(stored("rel-a")));
}

/// BS45: another match brings its own release's cover and takes the first
/// one's out; a release asked about once is not asked about again.
#[test]
fn another_match_brings_its_own_cover() {
    let (mut window, _, archive) = covers_window("found-cover-other", None);
    search_with(&mut window, Ok(COVERED));
    assert_eq!(found_cover(&mut window), "filled");
    on_tags(&mut window, |tags, window, cx| tags.pick(2, window, cx));
    assert_eq!(
        found_cover(&mut window),
        "The Cover Art Archive has no cover of this release"
    );
    assert_eq!(cover_kind(&mut window), "none", "the first one's is out");
    on_tags(&mut window, |tags, window, cx| tags.pick(0, window, cx));
    assert_eq!(found_cover(&mut window), "filled", "known already");
    assert_eq!(archive.asked(), ["rel-a", "rel-bare"]);
}

/// BS45: a cover changed by hand is left alone by another match, and a found
/// one removed by hand can be ticked back.
#[test]
fn a_cover_changed_by_hand_is_the_users() {
    let (mut window, _, _) = covers_window("found-cover-hand", None);
    search_with(&mut window, Ok(COVERED));
    assert_eq!(found_cover(&mut window), "filled");
    on_tags(&mut window, |tags, _, cx| tags.remove_cover(cx));
    assert_eq!(cover_kind(&mut window), "none");
    assert_eq!(found_cover(&mut window), "offered");
    window.update(|_, _, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(
            &gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png_bytes(50, 50, 120)),
        ))
    });
    on_tags(&mut window, |tags, _, cx| tags.paste_cover(cx));
    on_tags(&mut window, |tags, window, cx| tags.pick(1, window, cx));
    assert_eq!(found_cover(&mut window), "offered");
    assert_eq!(cover_kind(&mut window), "new", "the pasted one stays");
}

/// A cover that didn't come says why, and can be asked for again.
#[test]
fn a_cover_that_failed_to_load_says_why_and_is_tried_again() {
    let (mut window, _, archive) = covers_window("found-cover-offline", None);
    archive.set_offline(true);
    search_with(&mut window, Ok(COVERED));
    assert_eq!(
        found_cover(&mut window),
        "Couldn't load the cover: no connection"
    );
    assert_eq!(tag_text(&mut window, "Album"), "Gloria", "the rest is here");
    archive.set_offline(false);
    on_tags(&mut window, |tags, _, cx| tags.load_cover_again(cx));
    assert_eq!(found_cover(&mut window), "filled");
}

/// MusicBrainz for the covers of the table: the first two tracks are on one
/// release, the third is on one without a cover.
struct CoveredMusicBrainz;

impl crate::lookup::musicbrainz::Client for CoveredMusicBrainz {
    fn get(&self, url: &str) -> Result<String, crate::lookup::musicbrainz::Error> {
        let query = url::form_urlencoded_query(url);
        let (title, release) = ["Obijmy", "Druh", "Nowhere"]
            .into_iter()
            .zip(["rel-a", "rel-a", "rel-bare"])
            .find(|(title, _)| query.contains(title))
            .unwrap();
        Ok(format!(
            r#"{{"recordings": [{{"title": "{title}", "artist-credit": [{{"name": "Okean Elzy"}}],
              "releases": [{{"id": "{release}", "title": "Gloria", "date": "2005"}},
                           {{"id": "rel-b", "title": "Live", "date": "2012"}}]}}]}}"#
        ))
    }
}

/// [`table_window`] with covers; the first track has one of its own.
fn covers_table(name: &str) -> (Window, Vec<PathBuf>, FakeCovers) {
    let (mut window, files) = table_window(name);
    let own = crate::tags::Edit {
        cover: crate::tags::CoverChange::Replace(
            crate::tags::normalize_cover(&png_bytes(64, 64, 10)).unwrap(),
        ),
        ..Default::default()
    };
    crate::tags::write(&files[0], &own).unwrap();
    let archive = FakeCovers::default();
    let given = archive.clone();
    window.update(|player, _, _| {
        player.lookup_client = Some(std::sync::Arc::new(CoveredMusicBrainz));
        player.lookup_covers = Some(std::sync::Arc::new(given));
    });
    (window, files, archive)
}

fn save_table(window: &mut Window) {
    on_tags(window, |tags, window, cx| tags.save_table(window, cx));
    for _ in 0..100 {
        let (cx, view) = tag_window(window);
        if !view.read_with(&cx, |tags, _| tags.in_table()) {
            return;
        }
        window.wait(20);
    }
    panic!("the table didn't save");
}

fn table_covers(window: &mut Window) -> Vec<&'static str> {
    let (cx, view) = tag_window(window);
    view.read_with(&cx, |tags, _| tags.table_covers())
}

/// BS45: the table loads each release's cover once; Save ticked gives it to
/// the tracks without one, and to the others with the switch on.
#[test]
fn the_table_brings_covers_and_the_switch_decides_on_the_ones_there() {
    let (mut window, files, archive) = covers_table("table-covers");
    let own = cover_in(&files[0]);
    find_for_all(&mut window);
    wait_for_table(&mut window);
    window.draw();
    assert_eq!(table_covers(&mut window), ["ready", "ready", "missing"]);
    assert_eq!(archive.asked(), ["rel-a", "rel-bare"], "one ask a release");
    save_table(&mut window);
    assert_eq!(cover_in(&files[0]), own, "its own stays");
    assert_eq!(cover_in(&files[1]), Some(stored("rel-a")));
    assert_eq!(cover_in(&files[2]), None);
    find_for_all(&mut window);
    wait_for_table(&mut window);
    on_tags(&mut window, |tags, _, cx| tags.replace_existing(true, cx));
    save_table(&mut window);
    assert_eq!(cover_in(&files[0]), Some(stored("rel-a")), "replaced");
}

/// BS55 for covers: the line counts the ones that failed, and the button for
/// the failed rows asks for them again.
#[test]
fn covers_that_failed_in_the_table_are_counted_and_tried_again() {
    let (mut window, _, archive) = covers_table("table-covers-offline");
    archive.set_offline(true);
    find_for_all(&mut window);
    wait_for_table(&mut window);
    let status = |window: &mut Window| {
        let (cx, view) = tag_window(window);
        view.read_with(&cx, |tags, _| tags.table_status()).unwrap()
    };
    assert_eq!(table_covers(&mut window), ["failed", "failed", "failed"]);
    assert!(status(&mut window).ends_with("3 covers couldn't be loaded"));
    archive.set_offline(false);
    on_tags(&mut window, |tags, window, cx| {
        tags.retry_failed_rows(window, cx)
    });
    wait_for_table(&mut window);
    assert_eq!(table_covers(&mut window), ["ready", "ready", "missing"]);
    assert!(status(&mut window).ends_with("of them sure"));
}

/// BS45: another match of a row brings its own release's cover.
#[test]
fn another_match_of_a_row_brings_its_own_cover() {
    let (mut window, files, archive) = covers_table("table-covers-pick");
    find_for_all(&mut window);
    wait_for_table(&mut window);
    on_tags(&mut window, |tags, _, cx| tags.pick_row_candidate(1, 1, cx));
    wait_for_table(&mut window);
    assert_eq!(archive.asked(), ["rel-a", "rel-bare", "rel-b"]);
    save_table(&mut window);
    assert_eq!(cover_in(&files[1]), Some(stored("rel-b")));
}

/// Cancel stops the covers too: a row that waited for one has none.
#[test]
fn cancel_stops_the_covers() {
    let (mut window, _, _) = covers_table("table-covers-cancel");
    find_for_all(&mut window);
    wait_for_table(&mut window);
    let (mut cx, view) = tag_window(&mut window);
    view.update_in(&mut cx, |tags, _, cx| {
        tags.pick_row_candidate(1, 1, cx);
        assert_eq!(tags.table_covers()[1], "loading");
        assert!(tags.table_running(), "Save ticked waits for it");
        assert!(
            tags.table_status()
                .unwrap()
                .ends_with("Loading covers, 1 left")
        );
        tags.cancel_batch(cx);
        assert_eq!(tags.table_covers()[1], "unasked");
        assert!(!tags.table_running());
    });
}

/// The window's own name, as it was last set.
fn window_name(window: &mut Window) -> String {
    window.update(|player, _, cx| player.sync_window_title(cx));
    window.read(|player| player.window_title.clone())
}

/// BS54: the window is named after the track and its state, and set when
/// those change.
#[test]
fn the_window_is_named_after_the_playing_track_and_its_state() {
    let mut window = Window::open("window-name", Window::silent());
    assert_eq!(window_name(&mut window), "Bitstream", "nothing loaded");
    window.add(
        vec![tagged("window-name.flac", "Obijmy", "Kalyna Drift")],
        true,
    );
    window.wait(300);
    assert_eq!(
        window_name(&mut window),
        "1. Kalyna Drift - Obijmy - Bitstream"
    );
    window.act(Pause);
    window.wait(100);
    assert_eq!(
        window_name(&mut window),
        "1. Kalyna Drift - Obijmy - Bitstream [Paused]"
    );
    window.act(Stop);
    for _ in 0..20 {
        window.wait(50);
        if window.read(|player| player.engine.status() == Status::Stopped) {
            break;
        }
    }
    assert_eq!(
        window_name(&mut window),
        "1. Kalyna Drift - Obijmy - Bitstream [Stopped]"
    );
    // A station shows its current song.
    window.update(|player, _, cx| {
        let station = crate::playlist::Entry::new(
            crate::playlist::Location::Url("http://radio.example.com/jazz".into()),
            crate::media::TrackMeta::default(),
        );
        player.playlist.append(vec![station]);
        player.refresh_view(cx);
        let entry = player.playlist.get(1).unwrap();
        player.track = Some(super::Track::of(entry));
        player.stream_title = Some("Night Jazz - Blue in Green".into());
    });
    assert_eq!(
        window_name(&mut window),
        "2. Night Jazz - Blue in Green - Bitstream [Stopped]"
    );
}

/// The right glass of the title: where the pointer goes to be on it.
fn glass_point(dx: f32, dy: f32) -> (f32, f32) {
    (
        layout::RIGHT_GLASS.0 + 1. + dx,
        main_y(layout::RIGHT_GLASS.1 + 1. + dy),
    )
}

fn wait_for_title_cover(window: &mut Window) -> Option<bool> {
    for _ in 0..100 {
        window.draw();
        let state = window.read(|player| {
            let id = player.track.as_ref().map(|track| track.id);
            player
                .title_cover
                .as_ref()
                .filter(|(cached, _)| Some(*cached) == id)
                .map(|(_, image)| image.is_some())
        });
        if state.is_some() {
            return state;
        }
        window.wait(20);
    }
    None
}

/// BS52: a double click on the title glass opens File info for the playing
/// track, whatever is selected.
#[test]
fn a_double_click_on_the_title_glass_opens_file_info_for_the_playing_track() {
    let mut window = Window::open("glass-click", Window::silent());
    let files = [
        tagged("glass-click-a.flac", "Rain over Podil", "Kalyna Drift"),
        tagged("glass-click-b.flac", "Late Trams", "Kalyna Drift"),
    ];
    window.add(files.to_vec(), true);
    window.wait(300);
    // The second is selected; the first plays.
    select_rows(&mut window, &[1]);
    let (x, y) = glass_point(120., 36.);
    window.double_click(x, y);
    assert_eq!(tag_text(&mut window, "Title"), "Rain over Podil");
}

/// BS53: the playing track's cover is a square in the glass, the title
/// starts after it, and a track without a cover has none.
#[test]
fn the_playing_tracks_cover_shows_in_the_title_glass() {
    use super::display::cover_shift;
    assert!(cover_shift(true) > 40. && cover_shift(false) == 0.);
    let mut window = Window::open("glass-cover", Window::silent());
    let with = with_cover("glass-cover-a.flac", Some(&png_bytes(80, 80, 30)));
    let without = with_cover("glass-cover-b.flac", None);
    window.add(vec![with, without], true);
    window.wait(300);
    assert_eq!(
        wait_for_title_cover(&mut window),
        Some(true),
        "a cover is read"
    );
    window.act(Next);
    assert_eq!(
        wait_for_title_cover(&mut window),
        Some(false),
        "none for the next"
    );
    window.act(Previous);
    assert_eq!(
        wait_for_title_cover(&mut window),
        Some(true),
        "and back again"
    );
}

/// BS53: resting the pointer on the cover shows its preview, leaving hides it.
#[test]
fn the_cover_preview_shows_while_the_pointer_rests_on_it() {
    let mut window = Window::open("glass-preview", Window::silent());
    window.add(
        vec![with_cover(
            "glass-preview.flac",
            Some(&png_bytes(80, 80, 60)),
        )],
        true,
    );
    window.wait(300);
    assert_eq!(wait_for_title_cover(&mut window), Some(true));
    assert!(!window.read(|player| player.cover_hover));
    let (x, y) = glass_point(4. + 22., 3. + 22.);
    window.hover(x, y);
    window.draw();
    assert!(
        window.read(|player| player.cover_hover),
        "the preview shows"
    );
    let (away_x, away_y) = glass_point(200., 36.);
    window.hover(away_x, away_y);
    window.draw();
    assert!(!window.read(|player| player.cover_hover), "and goes");
}

/// MusicBrainz that sheds load a number of times, then answers.
struct SheddingMusicBrainz {
    busy: std::sync::atomic::AtomicUsize,
}

impl crate::lookup::musicbrainz::Client for SheddingMusicBrainz {
    fn get(&self, _: &str) -> Result<String, crate::lookup::musicbrainz::Error> {
        use std::sync::atomic::Ordering;
        let left = self.busy.load(Ordering::SeqCst);
        if left > 0 {
            self.busy.store(left - 1, Ordering::SeqCst);
            return Err(crate::lookup::musicbrainz::Error::Busy(Some(
                Duration::from_secs(1),
            )));
        }
        Ok(FOUND.to_string())
    }
}

/// The waits of a search don't wait in a test.
fn no_waiting() -> crate::lookup::musicbrainz::Pacing {
    crate::lookup::musicbrainz::Pacing {
        pace: std::sync::Arc::new(|_| {}),
        pause: std::sync::Arc::new(|_| {}),
    }
}

/// BS55: a search that is shed twice and then answered ends in success,
/// with no error shown.
#[test]
fn a_busy_musicbrainz_is_waited_out() {
    let mut window = Window::open_in_root("find-busy", Window::silent());
    let path = tagged("find-busy.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    on_tags(&mut window, |tags, window, cx| {
        tags.client = std::sync::Arc::new(SheddingMusicBrainz {
            busy: std::sync::atomic::AtomicUsize::new(2),
        });
        tags.pacing = no_waiting();
        tags.find_info(window, cx);
    });
    let (cx, view) = tag_window(&mut window);
    assert_eq!(view.read_with(&cx, |tags, _| tags.found_count()), 2);
    assert_eq!(view.read_with(&cx, |tags, _| tags.line()), None, "no error");
    assert_eq!(tag_text(&mut window, "Album"), "Gloria");
}

/// BS55: when MusicBrainz stays busy the error says so and Search again is
/// offered; it works once MusicBrainz answers.
#[test]
fn a_busy_musicbrainz_gives_search_again() {
    let mut window = Window::open_in_root("find-busy-always", Window::silent());
    let path = tagged("find-busy-always.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    on_tags(&mut window, |tags, window, cx| {
        tags.client = std::sync::Arc::new(SheddingMusicBrainz {
            busy: std::sync::atomic::AtomicUsize::new(100),
        });
        tags.pacing = no_waiting();
        tags.find_info(window, cx);
    });
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.line()).as_deref(),
        Some("Couldn't reach MusicBrainz: it is busy (503 Service Unavailable)")
    );
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.find_button_label()),
        "Search again"
    );
    // MusicBrainz is back: Search again finds it.
    on_tags(&mut window, |tags, window, cx| {
        tags.client = std::sync::Arc::new(SheddingMusicBrainz {
            busy: std::sync::atomic::AtomicUsize::new(0),
        });
        tags.find_info(window, cx);
    });
    assert_eq!(view.read_with(&cx, |tags, _| tags.found_count()), 2);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.find_button_label()),
        "Find info"
    );
}

/// BS56: after a pick the line says what it did, the changed fields are
/// marked until Save, Use all found values ticks every offer, and Save can
/// be pressed.
#[test]
fn a_pick_says_what_it_did_and_marks_the_fields_it_changed() {
    let mut window = Window::open_in_root("find-info-note", Window::silent());
    let path = tagged("find-info-note.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    search_with(&mut window, Ok(FOUND));
    let (cx, view) = tag_window(&mut window);
    let note = view.read_with(&cx, |tags, _| tags.pick_note_text());
    assert_eq!(
        note.as_deref(),
        Some("Filled 6 empty fields. 1 field has another value: tick Found to use it.")
    );
    let mut changed = view.read_with(&cx, |tags, _| tags.changed_labels());
    changed.sort_unstable();
    assert_eq!(
        changed,
        ["Album", "Album artist", "Disc", "Genre", "Track", "Year"]
    );
    assert!(
        view.read_with(&cx, |tags, _| tags.is_dirty()),
        "Save is enabled"
    );
    on_tags(&mut window, |tags, window, cx| tags.use_all(window, cx));
    assert_eq!(tag_text(&mut window, "Artist"), "Okean Elzy");
    assert!(view.read_with(&cx, |tags, _| tags.changed_labels().contains(&"Artist")));
    assert!(view.read_with(&cx, |tags, _| tags.offers_summary().iter().all(|o| o.2)));
    // After Save the marks go.
    save_tags(&mut window);
    assert!(view.read_with(&cx, |tags, _| tags.changed_labels().is_empty()));
}

/// The table's find, failing for one title while a flag is set.
static FAIL_DRUH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// BS55: Search failed rows again asks for the failed rows only.
#[test]
fn search_failed_rows_again_touches_only_the_failed_rows() {
    let (mut window, _) = table_window("table-retry");
    FAIL_DRUH.store(true, std::sync::atomic::Ordering::SeqCst);
    find_for_all(&mut window);
    wait_for_table(&mut window);
    let rows = table(&mut window);
    assert_eq!(rows[1].1, "Couldn't reach MusicBrainz: no connection");
    assert!(rows[0].2, "the others came through");
    let asked = REQUESTS.load(std::sync::atomic::Ordering::SeqCst);
    FAIL_DRUH.store(false, std::sync::atomic::Ordering::SeqCst);
    on_tags(&mut window, |tags, window, cx| {
        tags.retry_failed_rows(window, cx)
    });
    wait_for_table(&mut window);
    assert_eq!(
        REQUESTS.load(std::sync::atomic::Ordering::SeqCst),
        asked + 1,
        "one request: the failed row"
    );
    let rows = table(&mut window);
    assert!(rows[1].1.starts_with("Somebody Else - Druh") || rows[1].1.contains("Druh"));
    assert!(rows[0].2, "the first row kept its tick");
}

/// Spec 3, Errors: a data file that can't be read is kept aside and each one
/// is said once, one line after the other.
#[test]
fn damaged_data_files_are_kept_and_said_at_start() {
    let mut window = Window::open_prepared("damaged", Window::silent(), false, |data| {
        for path in [
            crate::config::playlist_path(data),
            crate::config::equalizer_path(data),
        ] {
            std::fs::write(path, "{ broken").unwrap();
        }
        // As the settings are read before the window is there.
        let settings = crate::config::settings_path(data);
        std::fs::write(&settings, "{ broken").unwrap();
        Settings::load(&settings);
    });
    for expected in [
        "settings.json couldn't be read: it is kept as settings.json.damaged and the settings start at their defaults",
        "playlist.json couldn't be read: it is kept as playlist.json.damaged and the playlist starts empty",
        "equalizer.json couldn't be read: it is kept as equalizer.json.damaged and the equalizer starts at its defaults",
    ] {
        window.update(|player, _, cx| {
            let line = player.notice.clone().map(|(line, _)| line);
            assert_eq!(line.as_deref(), Some(expected));
            // Its time is over.
            player.notice = Some((String::new(), std::time::Instant::now()));
            player.tick(false, cx);
        });
    }
    assert!(window.read(|player| player.notice.is_none()));
}

/// A playlist write that fails is tried again, and Quit writes what never
/// reached the disk.
#[test]
fn a_failed_playlist_write_is_not_forgotten() {
    let mut window = Window::open("save-retry", Window::silent());
    let path = window.read(|player| player.playlist_path.clone());
    let temp = path.with_extension("json.tmp");
    std::fs::create_dir_all(&temp).unwrap();
    window.update(|player, _, cx| {
        player.playlist_changed = Some(std::time::Instant::now() - Duration::from_secs(5));
        player.save_playlist_if_due(cx);
    });
    window.settle();
    assert!(window.read(|player| player.playlist_changed.is_some()));
    assert!(!path.exists());
    std::fs::remove_dir(&temp).unwrap();
    window.update(|player, _, _| {
        // Quit must write it even if the retry has not been booked yet.
        player.playlist_changed = None;
        player.save_playlist_now();
    });
    assert!(path.exists());
}

fn bin_refuses(_: &[PathBuf]) -> anyhow::Result<()> {
    anyhow::bail!("in use")
}

/// Spec 6, Row menu: the file of a stopped-to-be-deleted track is let go, so
/// it can go to the bin.
#[test]
fn delete_from_disk_lets_go_of_the_playing_file() {
    let mut window = Window::open("bin-playing", Window::silent());
    window.add(three_tones(), true);
    window.wait(300);
    window.update(|player, _, cx| {
        player.to_bin = bin_refuses;
        let id = player.track.as_ref().expect("a track plays").id;
        let deletion = player.playlist.deletion_of(&[id]);
        player.delete_from_disk(deletion, None, cx);
    });
    window.wait(600);
    // Nothing is open any more, so the engine has nothing to resume.
    window.update(|player, _, _| player.engine.play());
    window.wait(300);
    assert_eq!(
        window.read(|player| player.engine.status()),
        Status::Stopped
    );
}

/// The track opened ahead of its turn is let go as well.
#[test]
fn delete_from_disk_lets_go_of_the_track_opened_ahead() {
    let mut window = Window::open("bin-ahead", Window::silent());
    window.add(three_tones(), true);
    window.wait(300);
    window.update(|player, _, cx| {
        player.to_bin = bin_refuses;
        player.sync_next();
        assert!(matches!(player.next_sent, Some(Some(_))));
        let id = player.playlist.entries()[1].id();
        let deletion = player.playlist.deletion_of(&[id]);
        player.delete_from_disk(deletion, None, cx);
        assert_eq!(player.next_sent, Some(None));
    });
    window.wait(600);
    // The bin refused: the track is next again.
    window.update(|player, _, _| {
        player.sync_next();
        assert!(matches!(player.next_sent, Some(Some(_))));
    });
}

/// Copies of the three tones in `folder`, for a test that changes the files.
fn own_tones(folder: &Folder) -> Vec<PathBuf> {
    three_tones()
        .into_iter()
        .map(|tone| {
            let copy = folder.0.join(tone.file_name().expect("a file name"));
            std::fs::copy(&tone, &copy).expect("a copy");
            copy
        })
        .collect()
}

#[test]
fn removing_the_selected_tracks_leaves_those_a_search_hides() {
    let mut window = Window::open("search-remove", Window::silent());
    window.add(three_tones(), false);
    window.act(SelectAllTracks);
    window.act(FindTrack);
    window.cx.simulate_input("trams");
    window.settle();
    assert_eq!(window.read(|player| player.playlist.selected_count()), 1);
    window.act(ListAction(ListCommand::RemoveSelected));
    assert_eq!(window.read(|player| player.playlist.len()), 2);
}

#[test]
fn missing_files_and_the_file_manager_wait_for_the_disk_off_the_window() {
    let mut window = Window::open("off-thread", Window::silent());
    let folder = Folder::new("off-thread-tones");
    let files = own_tones(&folder);
    window.add(files.clone(), false);
    std::fs::remove_file(&files[1]).expect("a file of this test");
    REVEALED.with(|seen| seen.borrow_mut().clear());
    window.update(|player, window, cx| {
        player.reveal = record_reveal;
        player.playlist.select_only(&[0]);
        player.list_command(ListCommand::ShowInFiles, window, cx);
        player.list_command(ListCommand::RemoveMissing, window, cx);
        assert!(REVEALED.with(|seen| seen.borrow().is_empty()));
        assert_eq!(player.playlist.len(), 3, "not asked on this thread");
    });
    window.settle();
    assert_eq!(window.read(|player| player.playlist.len()), 2);
    assert_eq!(REVEALED.with(|seen| seen.borrow().len()), 1);
}

/// A bin that takes the first file and then gives up.
fn bin_stops_after_one(files: &[PathBuf]) -> anyhow::Result<()> {
    assert!(files.iter().all(|file| file.is_file()), "{files:?}");
    std::fs::remove_file(&files[0])?;
    anyhow::bail!("in use")
}

#[test]
fn a_bin_that_fails_part_way_takes_out_the_rows_that_went() {
    let mut window = Window::open("bin-part", Window::silent());
    let folder = Folder::new("bin-part-tones");
    window.add(own_tones(&folder), false);
    let album = folder.0.join("album");
    std::fs::create_dir(&album).expect("a folder of this test");
    window.update(|player, _, cx| {
        player.to_bin = bin_stops_after_one;
        player.playlist.append(vec![crate::playlist::Entry::new(
            crate::playlist::Location::File(album.clone()),
            crate::media::TrackMeta::default(),
        )]);
        let ids: Vec<u64> = player.playlist.entries().iter().map(|e| e.id()).collect();
        let deletion = player.playlist.deletion_of(&[ids[0], ids[1], ids[3]]);
        player.delete_from_disk(deletion, None, cx);
    });
    window.wait(100);
    assert!(album.is_dir());
    assert_eq!(window.read(|player| player.playlist.len()), 3);
    let notice = window.read(|player| player.notice.clone().map(|(line, _)| line));
    assert!(
        notice
            .as_deref()
            .is_some_and(|line| line.contains("1 file went there")),
        "{notice:?}"
    );
}

/// A file of several songs played before its tags were read is its first
/// song once they are: its plays and resume go by that key.
#[test]
fn a_song_file_started_unread_takes_the_key_of_its_first_song() {
    let mut window = Window::open("unread-song", Window::silent());
    add_rows_only(&mut window, three_tones());
    window.update(|player, _, cx| {
        player.start(0, crate::playlist::Advance::User);
        let id = player.playlist.entries()[0].id();
        let songs = (0..2)
            .map(|n| (Some(n), crate::media::TrackMeta::default()))
            .collect();
        player.read_buffer.insert(0, (id, songs));
        player.read_throttle = Default::default();
        player.drive_reader(cx);
        let key = player.playlist.entries()[0].key();
        assert!(key.ends_with("::1"), "{key}");
        assert_eq!(player.track.as_ref().expect("a track").key(), key);
        assert_eq!(player.listening.as_ref().expect("counted").key, key);
    });
}

#[test]
fn repeat_one_passes_over_a_track_that_fails_on_its_own() {
    let settings = Settings {
        repeat: Repeat::One,
        ..Window::silent()
    };
    let mut window = Window::open("repeat-one-fails", settings);
    let folder = Folder::new("repeat-one-tones");
    let files = own_tones(&folder);
    window.add(files.clone(), false);
    std::fs::remove_file(&files[0]).expect("a file of this test");
    window.update(|player, _, _| {
        player.playlist.set_current(0);
        player.advance(crate::playlist::Advance::TrackEnd);
    });
    for _ in 0..100 {
        window.wait(20);
        if window.read(|player| player.engine.status() == Status::Playing) {
            break;
        }
    }
    let current = window.read(|player| player.playlist.current().map(|(index, _)| index));
    assert_eq!(current, Some(1));
    window.act(Stop);
}

/// A year no tag format reads is refused at Save, and nothing is written.
#[test]
fn file_info_refuses_a_year_that_is_no_date() {
    let mut window = Window::open_in_root("tags-year-refused", Window::silent());
    let path = tagged("tags-year-refused.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    for wrong in ["circa 1990", "05.06.2008", "2008-13", "08"] {
        type_tag(&mut window, "Year", wrong);
        on_tags(&mut window, |tags, window, cx| tags.save(false, window, cx));
        let (cx, view) = tag_window(&mut window);
        assert_eq!(
            view.read_with(&cx, |tags, _| tags.line()).as_deref(),
            Some("Year must be YYYY, YYYY-MM or YYYY-MM-DD"),
            "{wrong}"
        );
    }
    assert_eq!(crate::tags::read(&path).unwrap().year, None);
}

/// A writer that finds every file held.
fn in_use(_: &std::path::Path, _: &crate::tags::Edit) -> Result<(), crate::tags::Error> {
    Err(crate::tags::Error::InUse)
}

fn title_edit(title: &str) -> crate::tags::Edit {
    crate::tags::Edit {
        title: crate::tags::Change::Set(title.into()),
        ..Default::default()
    }
}

/// A file another program holds is said to be in use; only the player's own
/// track waits for the end of it.
#[test]
fn a_file_in_use_waits_only_when_the_player_holds_it() {
    let mut window = Window::open_in_root("tags-in-use", Window::silent());
    let path = tagged("tags-in-use.flac", "Before", "Kalyna Drift");
    window.add(vec![path.clone()], false);
    window.update(|player, _, _| player.write_tags = in_use);
    select_rows(&mut window, &[0]);
    window.act(OpenFileInfo);
    type_tag(&mut window, "Title", "After");
    on_tags(&mut window, |tags, window, cx| tags.save(false, window, cx));
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.line()).as_deref(),
        Some("tags-in-use.flac is in use by another program: close it there, then save again")
    );
    assert!(view.read_with(&cx, |tags, _| tags.is_dirty()));
    assert!(window.read(|player| player.pending_tags.is_empty()));

    window.add(vec![path], true);
    window.wait(300);
    assert!(window.read(|player| player.engine.status() == Status::Playing));
    on_tags(&mut window, |tags, window, cx| tags.save(false, window, cx));
    assert_eq!(window.read(|player| player.pending_tags.len()), 1);
    window.act(Stop);
}

static TRIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn always_in_use(_: &std::path::Path, _: &crate::tags::Edit) -> Result<(), crate::tags::Error> {
    TRIES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Err(crate::tags::Error::InUse)
}

/// A waiting edit of a file that stays in use is tried after longer and
/// longer pauses, and given up with a notice.
#[test]
fn a_waiting_edit_backs_off_and_is_given_up() {
    let mut window = Window::open("tags-give-up", Window::silent());
    let path = tagged("tags-give-up.flac", "Before", "Kalyna Drift");
    let asked = std::time::Instant::now();
    window.update(|player, _, cx| {
        player.write_tags = always_in_use;
        player.queue_tags(vec![(1, path.clone(), title_edit("After"))]);
        player.retry_pending_tags(cx);
    });
    // Measured from the request, not from the clock after the waits: a slow
    // machine spends part of the pause drawing.
    let mut next_try = None;
    for _ in 0..100 {
        window.wait(20);
        next_try = window.read(|player| player.pending_tags.first().and_then(|one| one.not_before));
        if next_try.is_some() {
            break;
        }
    }
    assert!(next_try.is_some_and(|at| at - asked >= Duration::from_secs(1)));
    for _ in 0..20 {
        window.update(|player, _, cx| {
            player.tags_retry_at = None;
            for waiting in &mut player.pending_tags {
                waiting.not_before = None;
            }
            player.retry_pending_tags(cx);
        });
        for _ in 0..3 {
            window.wait(20);
        }
    }
    assert!(window.read(|player| player.pending_tags.is_empty()));
    assert_eq!(TRIES.load(std::sync::atomic::Ordering::SeqCst), 6);
    let notice = window.read(|player| player.notice.clone().map(|(line, _)| line));
    assert_eq!(
        notice.as_deref(),
        Some("tags-give-up.flac is in use by another program: close it there, then save again")
    );
}

/// Two edits of a file that waits are one, the later one winning: written
/// apart, a retry could put the older values back.
#[test]
fn edits_waiting_for_one_file_are_joined() {
    let mut window = Window::open("tags-joined", Window::silent());
    let path = tagged("tags-joined.flac", "Before", "Kalyna Drift");
    window.update(|player, _, cx| {
        let artist = crate::tags::Edit {
            artist: crate::tags::Change::Set("Okean Elzy".into()),
            ..title_edit("First")
        };
        player.queue_tags(vec![(1, path.clone(), artist)]);
        player.queue_tags(vec![(1, path.clone(), title_edit("Second"))]);
        assert_eq!(player.pending_tags.len(), 1);
        player.retry_pending_tags(cx);
    });
    for _ in 0..10 {
        window.wait(20);
    }
    let fields = crate::tags::read(&path).unwrap();
    assert_eq!(fields.title.as_deref(), Some("Second"));
    assert_eq!(fields.artist.as_deref(), Some("Okean Elzy"));
}

/// File info shows the ReplayGain of an APE tag beside the ID3v2 one, where
/// MP3Gain writes it and the engine reads it.
#[test]
fn replay_gain_is_read_from_every_tag() {
    use lofty::prelude::*;
    use lofty::tag::{ItemKey, Tag, TagType};
    let mut args = fixtures::tone(44_100, 1.);
    args.extend(["-c:a", "libmp3lame"].map(String::from));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let folder = Folder::new("replay-gain-tags");
    let path = folder.0.join("Obijmy.mp3");
    std::fs::copy(fixtures::make("replay-gain-ape.mp3", &args), &path).unwrap();
    let mut ape = Tag::new(TagType::Ape);
    ape.insert_text(ItemKey::ReplayGainTrackGain, "-6.50 dB".into());
    ape.save_to_path(&path, lofty::config::WriteOptions::new())
        .unwrap();
    let entry = crate::playlist::Entry::new(
        crate::playlist::Location::File(path),
        crate::media::TrackMeta::default(),
    );
    let told = super::tag_window::describe(
        super::tag_window::Spec::of(&entry),
        None,
        crate::trash::move_to_bin,
    );
    assert_eq!(told["replaygain-track"], "-6.50 dB");
}

type WeakPicture = std::sync::Weak<gpui_kit::RenderImage>;

fn alive(pictures: &[WeakPicture]) -> usize {
    pictures
        .iter()
        .filter(|picture| picture.upgrade().is_some())
        .count()
}

/// The two pictures the title glass holds: the square and the preview.
fn title_pictures(window: &mut Window) -> Vec<WeakPicture> {
    window.read(|player| {
        let cover = player.title_cover.as_ref().and_then(|(_, c)| c.as_ref());
        cover.map_or_else(Vec::new, |cover| {
            [&cover.square, &cover.preview]
                .map(std::sync::Arc::downgrade)
                .into()
        })
    })
}

/// BS47: a cover shown is freed when the next takes its place, so a long
/// session over many albums holds one cover, not every one it has shown.
#[test]
fn covers_shown_in_turn_are_freed_as_the_next_comes() {
    let mut window = Window::open("cover-memory", Window::silent());
    let mut files: Vec<PathBuf> = (0..6u8)
        .map(|n| {
            let cover = png_bytes(400, 400, n * 40);
            with_cover(&format!("cover-memory-{n}.flac"), Some(&cover))
        })
        .collect();
    files.push(with_cover("cover-memory-bare.flac", None));
    window.add(files, true);
    window.wait(300);
    let mut shown = Vec::new();
    for n in 0..6 {
        if n > 0 {
            window.act(Next);
        }
        assert_eq!(wait_for_title_cover(&mut window), Some(true));
        window.draw();
        shown.extend(title_pictures(&mut window));
    }
    assert_eq!(shown.len(), 12);
    assert_eq!(alive(&shown), 2, "only the cover in the glass is held");
    window.act(Next);
    assert_eq!(wait_for_title_cover(&mut window), Some(false));
    window.draw();
    assert_eq!(alive(&shown), 0, "a track with none holds none");
}

#[test]
fn the_card_keeps_no_cover_it_no_longer_shows() {
    let mut app = TestAppContext::single();
    app.update(|cx| {
        gpui_kit::init(cx);
        super::theme::apply(cx);
    });
    let picture = |shade| {
        super::picture::decode(&png_bytes(80, 80, shade), super::picture::CARD_PIXELS)
            .expect("a picture")
    };
    let first = picture(10);
    let shown = vec![std::sync::Arc::downgrade(&first)];
    let text = card_text(Some(1), 2, &Default::default(), None, "Obijmy.flac");
    let handle = app.add_window(move |_, _| Card {
        text,
        cover: Some(first),
        scale: 1.,
    });
    let cx = VisualTestContext::from_window(*handle, &app);
    cx.run_until_parked();
    let second = picture(200);
    handle
        .update(&mut app, |card, _, cx| {
            card.cover = Some(second);
            cx.notify();
        })
        .expect("the card");
    cx.run_until_parked();
    assert_eq!(alive(&shown), 0);
}

fn close_tags(window: &mut Window) {
    let (handle, _) = window
        .read(|player| player.tag_window.clone())
        .expect("a File info window");
    handle
        .update(&mut window._app, |_, window, _| window.remove_window())
        .expect("it is open");
    window.settle();
    window.wait(50);
}

/// The picture the cover area draws, once it is decoded.
fn drawn_cover(window: &mut Window) -> WeakPicture {
    for _ in 0..100 {
        let (cx, view) = tag_window(window);
        let picture = view.read_with(&cx, |tags, _| tags.drawn_cover());
        if let Some(picture) = picture {
            return std::sync::Arc::downgrade(&picture);
        }
        window.wait(20);
    }
    panic!("the cover was not drawn");
}

#[test]
fn file_info_frees_a_cover_picture_when_it_is_replaced_or_closed() {
    let mut window = Window::open_in_root("cover-release", Window::silent());
    let path = with_cover("cover-release.flac", Some(&png_bytes(64, 64, 10)));
    open_tags_for(&mut window, std::slice::from_ref(&path));
    let own = vec![drawn_cover(&mut window)];
    on_tags(&mut window, |tags, _, cx| tags.remove_cover(cx));
    assert_eq!(alive(&own), 0, "removed");
    let folder = Folder::new("cover-release-picture");
    let picture = folder.0.join("new.png");
    std::fs::write(&picture, png_bytes(900, 900, 90)).unwrap();
    *PICKED.lock().unwrap() = Some(picture);
    on_tags(&mut window, |tags, _, cx| {
        tags.pick_image = pick_the_prepared_file;
        tags.choose_cover(cx);
    });
    let replaced = vec![drawn_cover(&mut window)];
    let side = replaced[0].upgrade().expect("shown").size(0).width.0;
    assert_eq!(side, super::picture::FILE_INFO_PIXELS as i32, "scaled down");
    close_tags(&mut window);
    assert_eq!(alive(&replaced), 0, "the window is gone");
}

#[test]
fn found_cover_pictures_go_with_their_window() {
    let (mut window, _, _) = covers_window("cover-release-found", None);
    search_with(&mut window, Ok(COVERED));
    assert_eq!(found_cover(&mut window), "filled");
    let (cx, view) = tag_window(&mut window);
    let offered = view.read_with(&cx, |tags, _| tags.offered_picture());
    let mut shown = vec![std::sync::Arc::downgrade(&offered.expect("decoded"))];
    drop(view);
    shown.push(drawn_cover(&mut window));
    close_tags(&mut window);
    assert_eq!(alive(&shown), 0);
    // One window at a time: it holds the audio device.
    drop(window);

    let (mut window, _, _) = covers_table("cover-release-table");
    find_for_all(&mut window);
    wait_for_table(&mut window);
    assert!(table_covers(&mut window).contains(&"ready"));
    let (cx, view) = tag_window(&mut window);
    let rows: Vec<WeakPicture> = view.read_with(&cx, |tags, _| {
        let pictures = tags.table_pictures();
        pictures.iter().map(std::sync::Arc::downgrade).collect()
    });
    assert!(!rows.is_empty());
    drop(view);
    close_tags(&mut window);
    assert_eq!(alive(&rows), 0);
}

/// Spec 3, BS53: with the playlist and the equalizer hidden the window is
/// short: the preview shrinks into it.
#[test]
fn the_cover_preview_fits_a_window_with_no_playlist() {
    let mut window = Window::open(
        "preview-fit",
        Settings {
            show_playlist: false,
            show_equalizer: false,
            ..Window::silent()
        },
    );
    let side = window.read(|player| player.cover_preview_side());
    // It starts 83 units down the window.
    assert!(83. + side < layout::SECTIONS_TOP, "{side}");
    assert!(side > 80., "still a preview: {side}");
    window.update(|player, _, _| player.settings.show_playlist = true);
    assert_eq!(window.read(|player| player.cover_preview_side()), 250.);
}

/// Spec 3: the preview hides when the pointer leaves, also when it left
/// while there was no cover to leave.
#[test]
fn a_cover_that_went_away_forgets_the_pointer() {
    let mut window = Window::open("preview-stale", Window::silent());
    window.add(
        vec![
            with_cover("preview-stale-a.flac", Some(&png_bytes(80, 80, 60))),
            with_cover("preview-stale-b.flac", None),
        ],
        true,
    );
    window.wait(300);
    assert_eq!(wait_for_title_cover(&mut window), Some(true));
    let (x, y) = glass_point(4. + 22., 3. + 22.);
    window.hover(x, y);
    window.draw();
    assert!(window.read(|player| player.cover_hover));
    window.act(Next);
    assert_eq!(wait_for_title_cover(&mut window), Some(false));
    window.draw();
    assert!(!window.read(|player| player.cover_hover));
    window.hover(x + 200., y);
    window.act(Previous);
    assert_eq!(wait_for_title_cover(&mut window), Some(true));
    window.draw();
    assert!(!window.read(|player| player.cover_hover), "no preview");
}

fn last_run() -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let run = super::tag_window::lookup_table::LAST_CANCEL.lock().unwrap();
    run.clone().expect("a batch ran")
}

/// Spec 6.1: online only for what the user asked: a closed window asks no
/// more, also when it is replaced by one for other tracks.
#[test]
fn closing_file_info_calls_off_what_it_still_runs() {
    use std::sync::atomic::Ordering::SeqCst;
    let (mut window, _) = table_window("table-closed");
    find_for_all(&mut window);
    wait_for_table(&mut window);
    let run = last_run();
    let closed = {
        let (cx, view) = tag_window(&mut window);
        view.read_with(&cx, |tags, _| tags.closed_flag())
    };
    assert!(!run.load(SeqCst) && !closed.load(SeqCst));
    select_rows(&mut window, &[1]);
    window.act(OpenFileInfo);
    window.wait(150);
    assert!(run.load(SeqCst), "the batch");
    assert!(closed.load(SeqCst), "the lookup and the cover loads");
    let closed = {
        let (cx, view) = tag_window(&mut window);
        view.read_with(&cx, |tags, _| tags.closed_flag())
    };
    close_tags(&mut window);
    assert!(closed.load(SeqCst));
}

#[test]
fn an_older_search_cannot_change_a_newer_table() {
    use crate::lookup::batch::Outcome;
    let (mut window, _) = table_window("table-stale");
    find_for_all(&mut window);
    wait_for_table(&mut window);
    let old = last_run();
    on_tags(&mut window, |tags, _, cx| tags.back(cx));
    on_tags(&mut window, |tags, window, cx| tags.find_info(window, cx));
    wait_for_table(&mut window);
    let before = table(&mut window);
    on_tags(&mut window, move |tags, _, cx| {
        tags.hear(&old, vec![(0, Outcome::Failed("too late".into()))], cx)
    });
    assert_eq!(table(&mut window), before);
}

fn offers(window: &mut Window) -> Vec<(String, String, bool)> {
    let (cx, view) = tag_window(window);
    view.read_with(&cx, |tags, _| tags.offers_summary())
}

#[test]
fn a_save_forgets_the_pick_so_another_candidate_clears_nothing_saved() {
    let mut window = Window::open_in_root("find-info-saved", Window::silent());
    let path = tagged("find-info-saved.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    search_with(&mut window, Ok(FOUND));
    save_tags(&mut window);
    assert_eq!(offers(&mut window), [], "no ticks under the saved fields");
    let (cx, view) = tag_window(&mut window);
    assert_eq!(view.read_with(&cx, |tags, _| tags.pick_note_text()), None);
    on_tags(&mut window, |tags, window, cx| tags.pick(1, window, cx));
    assert_eq!(tag_text(&mut window, "Album"), "Gloria", "offered, not put");
    assert_eq!(tag_text(&mut window, "Genre"), "rock");
    assert_eq!(tag_text(&mut window, "Track"), "3");
    assert!(offers(&mut window).iter().any(|offer| offer.1 == "Live"));
    // A search that finds nothing leaves no offers from the one before.
    search_with(&mut window, Ok(r#"{"recordings": []}"#));
    assert_eq!(offers(&mut window), []);
    assert_eq!(view.read_with(&cx, |tags, _| tags.pick_note_text()), None);
}

#[test]
fn a_field_corrected_by_hand_stays_when_another_candidate_is_picked() {
    let mut window = Window::open_in_root("find-info-corrected", Window::silent());
    let path = tagged("find-info-corrected.flac", "Obijmy", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    search_with(&mut window, Ok(FOUND));
    type_tag(&mut window, "Album", "Gloria (remaster)");
    on_tags(&mut window, |tags, window, cx| {
        tags.tick_offer(0, true, window, cx)
    });
    on_tags(&mut window, |tags, window, cx| tags.pick(1, window, cx));
    assert_eq!(tag_text(&mut window, "Album"), "Gloria (remaster)");
    assert_eq!(tag_text(&mut window, "Year"), "2012", "not touched by hand");
    assert_eq!(
        tag_text(&mut window, "Artist"),
        "Kalyna Drift",
        "a tick is the pick's: it goes back"
    );
}

#[test]
fn a_cover_removed_by_hand_is_not_put_back_by_another_match() {
    let (mut window, _, _) = covers_window("found-cover-removed", None);
    search_with(&mut window, Ok(COVERED));
    assert_eq!(found_cover(&mut window), "filled");
    on_tags(&mut window, |tags, _, cx| tags.remove_cover(cx));
    on_tags(&mut window, |tags, window, cx| tags.pick(1, window, cx));
    assert_eq!(found_cover(&mut window), "offered");
    assert_eq!(cover_kind(&mut window), "none");
}

#[test]
fn tracks_with_one_cover_hold_one_copy_of_it() {
    let mut window = Window::open_in_root("cover-copies", Window::silent());
    let shared = png_bytes(48, 48, 20);
    let files = [
        with_cover("cover-copies-a.flac", Some(&shared)),
        with_cover("cover-copies-b.flac", Some(&shared)),
        with_cover("cover-copies-c.flac", Some(&png_bytes(48, 48, 200))),
    ];
    open_tags_for(&mut window, &files);
    let (cx, view) = tag_window(&mut window);
    assert_eq!(view.read_with(&cx, |tags, _| tags.cover_copies()), 2);
    assert_eq!(cover_kind(&mut window), "several");
}

static CLIPBOARD_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn an_empty_clipboard(_: &gpui_kit::App) -> Option<Vec<u8>> {
    CLIPBOARD_READS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    None
}

#[test]
fn the_clipboard_is_read_only_when_paste_is_pressed() {
    use std::sync::atomic::Ordering::SeqCst;
    let mut window = Window::open_in_root("paste-empty", Window::silent());
    let path = with_cover("paste-empty.flac", None);
    open_tags_for(&mut window, std::slice::from_ref(&path));
    CLIPBOARD_READS.store(0, SeqCst);
    on_tags(&mut window, |tags, _, cx| {
        tags.read_clipboard = an_empty_clipboard;
        cx.notify();
    });
    assert_eq!(CLIPBOARD_READS.load(SeqCst), 0, "drawing reads nothing");
    on_tags(&mut window, |tags, _, cx| tags.paste_cover(cx));
    assert_eq!(CLIPBOARD_READS.load(SeqCst), 1);
    let (cx, view) = tag_window(&mut window);
    assert_eq!(
        view.read_with(&cx, |tags, _| tags.line()).as_deref(),
        Some("No picture on the clipboard. Copy a picture, then press Paste.")
    );
}

static QUITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn count_quit(_: &mut gpui_kit::App) {
    QUITS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

fn quits() -> usize {
    QUITS.load(std::sync::atomic::Ordering::SeqCst)
}

fn tags_open(window: &mut Window) -> bool {
    window
        .read(|player| player.tag_window.clone())
        .is_some_and(|(handle, _)| handle.update(&mut window._app, |_, _, _| ()).is_ok())
}

#[test]
fn quit_with_typed_tags_asks_first_as_close_does() {
    let mut window = Window::open_in_root("quit-ask", Window::silent());
    QUITS.store(0, std::sync::atomic::Ordering::SeqCst);
    window.update(|player, _, _| player.quit_app = count_quit);
    let path = tagged("quit-ask.flac", "Kept Title", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    window.act(Quit);
    assert_eq!(quits(), 1, "nothing typed: it quits at once");

    type_tag(&mut window, "Title", "Typed Title");
    window.act(Quit);
    assert!(tags_asking(&mut window), "it asks");
    answer_tags(&mut window, "answer Cancel");
    assert!(!tags_asking(&mut window));
    assert_eq!(quits(), 1, "cancelled");
    assert!(tags_open(&mut window));

    // Cmd+Q in File info itself, and the close button of a player that has
    // no tray to hide into.
    let (mut cx, view) = tag_window(&mut window);
    drop(view);
    cx.dispatch_action(Quit);
    window.settle();
    answer_tags(&mut window, "answer Cancel");
    window.update(|player, window, cx| {
        player.has_tray = false;
        player.close(window, cx);
    });
    assert!(tags_asking(&mut window));
    answer_tags(&mut window, "answer Don't save");
    window.wait(50);
    assert_eq!(quits(), 2);
    assert!(!tags_open(&mut window));
    assert_eq!(
        crate::tags::read(&path).unwrap().title.as_deref(),
        Some("Kept Title")
    );

    window.act(OpenFileInfo);
    type_tag(&mut window, "Title", "Saved Title");
    window.act(Quit);
    answer_tags(&mut window, "answer Save");
    for _ in 0..100 {
        window.wait(20);
        if quits() == 3 {
            break;
        }
    }
    assert_eq!(quits(), 3, "saved, then quit");
    assert_eq!(
        crate::tags::read(&path).unwrap().title.as_deref(),
        Some("Saved Title")
    );
}

#[test]
fn quit_waits_for_the_files_being_written() {
    let mut window = Window::open_in_root("quit-saving", Window::silent());
    QUITS.store(0, std::sync::atomic::Ordering::SeqCst);
    window.update(|player, _, _| player.quit_app = count_quit);
    let path = tagged("quit-saving.flac", "Before", "Kalyna Drift");
    open_tags_for(&mut window, std::slice::from_ref(&path));
    type_tag(&mut window, "Title", "After");
    on_tags(&mut window, |tags, window, cx| {
        tags.save(false, window, cx);
        tags.request_leave(super::tag_window::Leave::Quit, window, cx);
        assert_eq!(quits(), 0, "not before the file is written");
    });
    assert_eq!(quits(), 1);
    assert_eq!(
        crate::tags::read(&path).unwrap().title.as_deref(),
        Some("After")
    );
}
