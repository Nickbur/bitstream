//! The player's own question, asked over what it is about. The system's
//! prompt names itself after its level on Windows ("Warning", "Info"), not
//! after what it asks (spec 16). It holds the keys until it is answered:
//! Esc is Cancel, Tab and the arrows go round its buttons, and Enter presses
//! the one that has the focus, Cancel at first. While it is open, its owner's
//! root takes no focus, so a press elsewhere leaves the keys with it.

use super::controls::outlined;
use super::theme::{ACCENT, LINE, MUTED, PANEL, TEXT, hsla};
use super::widgets::probe;
use gpui_kit::*;

actions!(
    bitstream,
    [
        /// Esc while a question is open: the same as its Cancel.
        CancelQuestion,
        /// Tab and Right: the next button of a question.
        NextAnswer,
        /// Shift+Tab and Left: the button before.
        PreviousAnswer
    ]
);

const CONTEXT: &str = "Question";
/// The panel's width and its buttons' height, in design units.
const PANEL_WIDTH: f32 = 340.;
const BUTTON_HEIGHT: f32 = 22.;

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CancelQuestion, Some(CONTEXT)),
        KeyBinding::new("tab", NextAnswer, Some(CONTEXT)),
        KeyBinding::new("right", NextAnswer, Some(CONTEXT)),
        KeyBinding::new("shift-tab", PreviousAnswer, Some(CONTEXT)),
        KeyBinding::new("left", PreviousAnswer, Some(CONTEXT)),
    ]);
}

/// The button a question was answered with, by its place in the list.
pub(super) struct Answered(usize);

pub(super) struct Question {
    /// The window's scale as a factor; the owner keeps it current.
    pub scale: f32,
    question: SharedString,
    detail: SharedString,
    /// Left to right; the last one is Cancel.
    buttons: Vec<(&'static str, FocusHandle)>,
    focus: FocusHandle,
    /// What had the keys before the question took them.
    before: Option<FocusHandle>,
}

impl EventEmitter<Answered> for Question {}

/// An open question, held by who asked until it is answered.
pub(super) struct Asked {
    pub view: Entity<Question>,
    _answered: Subscription,
}

/// Ask `question` in `window`, with `detail` under it and `buttons`, Cancel
/// last. `then` hears once which one answered, by its place. The caller draws
/// the returned view over what is asked about.
pub(super) fn ask<T: 'static>(
    scale: f32,
    question: String,
    detail: String,
    buttons: &[&'static str],
    window: &mut Window,
    cx: &mut Context<T>,
    then: impl FnOnce(&mut T, usize, &mut Window, &mut Context<T>) + 'static,
) -> Asked {
    let view = cx.new(|cx| Question::new(scale, question, detail, buttons, window, cx));
    let mut then = Some(then);
    let answered = cx.subscribe_in(
        &view,
        window,
        move |this, _, answered: &Answered, window, cx| {
            if let Some(then) = then.take() {
                then(this, answered.0, window, cx);
            }
        },
    );
    Asked {
        view,
        _answered: answered,
    }
}

impl Question {
    fn new(
        scale: f32,
        question: String,
        detail: String,
        buttons: &[&'static str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Question {
        let before = window.focused(cx);
        let focus = cx.focus_handle();
        let buttons: Vec<(&'static str, FocusHandle)> = buttons
            .iter()
            .map(|&label| (label, cx.focus_handle()))
            .collect();
        if let Some((_, cancel)) = buttons.last() {
            window.focus(cancel, cx);
        }
        Question {
            scale,
            question: question.into(),
            detail: detail.into(),
            buttons,
            focus,
            before,
        }
    }

    pub(super) fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.answer(self.buttons.len() - 1, window, cx);
    }

    fn answer(&mut self, button: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(before) = &self.before {
            window.focus(before, cx);
        }
        cx.emit(Answered(button));
    }

    /// Move the focus `step` buttons to the right, round the ends.
    fn step(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.buttons.len();
        let now = self
            .buttons
            .iter()
            .position(|(_, focus)| focus.is_focused(window))
            .unwrap_or(count - 1);
        window.focus(&self.buttons[(now + step) % count].1, cx);
    }
}

impl Render for Question {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = self.scale;
        let u = move |units: f32| px(units * scale);
        let buttons: Vec<_> = self
            .buttons
            .iter()
            .enumerate()
            .map(|(i, (label, focus))| {
                let label = *label;
                outlined(div().id(label))
                    .children(probe(format!("answer {label}")))
                    .h(u(BUTTON_HEIGHT))
                    .px(u(10.))
                    .text_size(u(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(TEXT))
                    .track_focus(focus)
                    .focus_visible(|style| style.border_color(hsla(ACCENT)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| this.answer(i, window, cx)))
            })
            .collect();
        div()
            .id("question")
            .size_full()
            .occlude()
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &CancelQuestion, window, cx| this.cancel(window, cx)))
            .on_action(cx.listener(|this, _: &NextAnswer, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousAnswer, window, cx| {
                this.step(this.buttons.len() - 1, window, cx)
            }))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(u(PANEL_WIDTH))
                    .flex()
                    .flex_col()
                    .gap(u(8.))
                    .p(u(12.))
                    .bg(hsla(PANEL))
                    .border_1()
                    .border_color(hsla(LINE))
                    .child(
                        div()
                            .text_size(u(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(hsla(TEXT))
                            .child(self.question.clone()),
                    )
                    .child(
                        div()
                            .text_size(u(11.))
                            .text_color(hsla(MUTED))
                            .child(self.detail.clone()),
                    )
                    .child(div().flex().justify_end().gap(u(4.)).children(buttons)),
            )
    }
}
