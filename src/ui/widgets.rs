//! The controls of the component library as this app shows them: with a hand
//! over what can be pressed. The library itself gives it to links only.

use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::{ElementId, Styled as _};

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
