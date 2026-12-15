//! The visualization's right-click menu (spec 4): mode, spectrum style,
//! bands, peaks, the two falloff speeds and the oscilloscope style. A native
//! menu (spec 2), so it reaches past the small window. Each item
//! carries the whole new set of settings.

use crate::vis::{Bands, Mode, ScopeStyle, Style, VisSettings};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::*;

/// Apply these visualization settings.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = bitstream, no_json)]
pub struct SetVis(pub VisSettings);

/// The five falloff speeds, slowest first.
const SPEEDS: [&str; 5] = ["Slowest", "Slower", "Medium", "Faster", "Fastest"];

fn item(menu: NativeMenu, label: &str, checked: bool, settings: VisSettings) -> NativeMenu {
    menu.menu_with_check(label.to_string(), checked, Box::new(SetVis(settings)))
}

/// The menu for the settings `current`.
pub fn menu(current: VisSettings) -> NativeMenu {
    let with = |change: &dyn Fn(&mut VisSettings)| {
        let mut next = current;
        change(&mut next);
        next
    };

    let mut modes = NativeMenu::new();
    for (label, mode) in [
        ("Spectrum", Mode::Spectrum),
        ("Oscilloscope", Mode::Scope),
        ("Off", Mode::Off),
    ] {
        modes = item(modes, label, current.mode == mode, with(&|s| s.mode = mode));
    }

    let mut style = NativeMenu::new();
    for (label, value) in [
        ("Normal", Style::Normal),
        ("Fire", Style::Fire),
        ("Line", Style::Line),
    ] {
        style = item(
            style,
            label,
            current.style == value,
            with(&|s| s.style = value),
        );
    }

    let mut bands = NativeMenu::new();
    for (label, value) in [("Thick", Bands::Thick), ("Thin", Bands::Thin)] {
        bands = item(
            bands,
            label,
            current.bands == value,
            with(&|s| s.bands = value),
        );
    }

    let mut bar_falloff = NativeMenu::new();
    let mut peak_falloff = NativeMenu::new();
    for (step, label) in (0u8..).zip(SPEEDS) {
        bar_falloff = item(
            bar_falloff,
            label,
            current.bar_falloff == step,
            with(&|s| s.bar_falloff = step),
        );
        peak_falloff = item(
            peak_falloff,
            label,
            current.peak_falloff == step,
            with(&|s| s.peak_falloff = step),
        );
    }

    let mut scope = NativeMenu::new();
    for (label, value) in [
        ("Dots", ScopeStyle::Dots),
        ("Lines", ScopeStyle::Lines),
        ("Solid", ScopeStyle::Solid),
    ] {
        scope = item(
            scope,
            label,
            current.scope == value,
            with(&|s| s.scope = value),
        );
    }

    let mut menu = modes.separator();
    menu = menu
        .submenu("Spectrum style", style)
        .submenu("Bands", bands);
    menu = item(menu, "Peaks", current.peaks, with(&|s| s.peaks = !s.peaks));
    menu.submenu("Bar falloff", bar_falloff)
        .submenu("Peak falloff", peak_falloff)
        .separator()
        .submenu("Oscilloscope style", scope)
}

/// Show the menu at `position` in the window.
pub fn show(current: VisSettings, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    menu(current).show(position, window, cx);
}
