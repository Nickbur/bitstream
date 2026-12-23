//! The controls of the component library as this app shows them: with a hand
//! over what can be pressed. The library itself gives it to links only.

use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::{
    AnyElement, AnyView, App, ElementId, IntoElement as _, ParentElement as _, SharedString,
    Styled as _, Window, div, px,
};

/// A tooltip longer than this wraps, so it stays inside the smallest window.
const TIP_WIDTH: f32 = 280.;

/// The tooltip that says `text`: what a button showing only an icon does and
/// its key (spec 7), or the whole of a line that is cut.
pub(super) fn tip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |window, cx| {
        let text = text.clone();
        Tooltip::element(move |_, _| {
            div()
                .max_w(px(TIP_WIDTH))
                .child(text.clone())
                .children(probe(text.to_string()))
                .into_any_element()
        })
        .build(window, cx)
    }
}

pub(super) fn button(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer()
}

/// A button that can't be pressed all the time: grey then, with the arrow.
pub(super) fn button_when(able: bool, id: impl Into<ElementId>) -> Button {
    if able {
        button(id)
    } else {
        Button::new(id).disabled(true)
    }
}

pub(super) fn checkbox(id: impl Into<ElementId>) -> Checkbox {
    Checkbox::new(id).cursor_pointer()
}

/// Lies unseen over the name of a page in the side menu of Settings. The
/// library draws that menu, and an icon is all a page can put into its row; the
/// parts of an open page take none and keep the arrow.
pub(super) fn hand_over_row() -> Icon {
    const NOTHING: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"/>"#;
    Icon::empty()
        .data(NOTHING)
        .absolute()
        .inset_0()
        .size_full()
        .cursor_pointer()
}

/// Put into an element, notes where it is drawn, for the window tests: they
/// run in the release build, where GPUI's `debug_selector` notes nothing.
#[cfg(test)]
pub(super) fn probe(name: impl Into<String>) -> Option<AnyElement> {
    let name = name.into();
    let canvas = gpui_kit::canvas(
        move |bounds, _, _| probes::note(name, bounds),
        |_, _, _, _| {},
    );
    Some(
        canvas
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
    )
}

#[cfg(not(test))]
pub(super) fn probe(_: impl Into<String>) -> Option<AnyElement> {
    None
}

#[cfg(test)]
pub(super) mod probes {
    use gpui_kit::{Bounds, Pixels};
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static DRAWN: RefCell<HashMap<String, Bounds<Pixels>>> = RefCell::new(HashMap::new());
    }

    pub(super) fn note(name: String, bounds: Bounds<Pixels>) {
        DRAWN.with(|drawn| drawn.borrow_mut().insert(name, bounds));
    }

    /// Where `name` was drawn last, if it was since the last `forget`.
    pub(crate) fn drawn(name: &str) -> Option<Bounds<Pixels>> {
        DRAWN.with(|drawn| drawn.borrow().get(name).copied())
    }

    pub(crate) fn forget() {
        DRAWN.with(|drawn| drawn.borrow_mut().clear());
    }
}
