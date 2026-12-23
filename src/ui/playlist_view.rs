//! The playlist section (spec 6): the list, drawn only where it shows so
//! thousands of tracks scroll smoothly; the search or address row; the file
//! info panel; the text buttons (passport, "Icons") and the bottom line; and
//! the bottom edge that stretches the section.

use super::display::{SCROLL_GAP, SCROLL_SPEED};
use super::layout::{
    PL_BAR, PL_BUTTON_GAP, PL_BUTTON_HEIGHT, PL_BUTTONS, PL_BUTTONS_FROM_BOTTOM, PL_GRIP,
    PL_LIST_BOTTOM, PL_LIST_TOP, PL_LIST_TOP_WITH_BAR, PL_ROW_HEIGHT, PL_WIDTH, PL_X,
};
use super::playlist_ops::{ButtonPress, DraggedRows, RowsLabel, button_press};
use super::theme::{
    ACCENT, BODY, DANGER, DISPLAY, HOVER, LINE, MUTED, SELECTED, TEXT, hsla, tabular_numbers,
};
use super::widgets::probe;
use super::{Adding, Bar, Drag, Player};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;
use std::ops::Range;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// The height a question takes over the playlist.
const QUESTION_ROOM: f32 = 120.;
/// The list's text, and the bottom line's.
pub(super) const ROW_TEXT: f32 = 12.;
const SMALL_TEXT: f32 = 10.;
/// The right side of a row the scrollbar may cover.
const SCROLLBAR_ROOM: f32 = 14.;
/// An add that takes less than this shows no progress, so a quick one
/// doesn't flash a line (unslop 5.8).
const PROGRESS_AFTER: Duration = Duration::from_millis(300);
/// How long the pointer rests on a row before a long name scrolls in it
/// (spec 6, BS32).
const ROW_SCROLL_AFTER: Duration = Duration::from_millis(500);
/// The gap between a row's columns, and its padding left and right (the
/// right side leaves the scrollbar room).
const ROW_GAP: f32 = 6.;
const ROW_PADDING: (f32, f32) = (6., SCROLLBAR_ROOM);

/// The row under the pointer and when the pointer last moved on it: a long
/// name scrolls in it once the pointer stops (spec 6, BS32).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RowPointer {
    pub row: usize,
    pub since: Instant,
}

impl RowPointer {
    /// The pointer moved on `row` at `now`. Another row starts its wait over;
    /// a move on the same row restarts the wait until the name scrolls, and
    /// leaves a scrolling name scrolling.
    pub(crate) fn moved(last: Option<RowPointer>, row: usize, now: Instant) -> RowPointer {
        match last {
            Some(last) if last.row == row && now >= last.since + ROW_SCROLL_AFTER => last,
            _ => RowPointer { row, since: now },
        }
    }

    /// How long the name has scrolled at `now`; none while the wait lasts.
    pub(crate) fn scrolled(&self, now: Instant) -> Option<Duration> {
        now.checked_duration_since(self.since + ROW_SCROLL_AFTER)
    }
}

/// Where a scrolling line is after `seconds` at `speed`, for a line `width`
/// long that comes round after `gap` (the scrolling title's way, spec 3).
fn marquee_offset(seconds: f32, speed: f32, width: f32, gap: f32) -> f32 {
    (seconds * speed).rem_euclid(width + gap)
}

/// The number the row-number column is measured on in a list `len` rows
/// long: as many digits as its last row has, two at least, and the point.
/// The digits are tabular, so any number of that many digits is as wide.
fn widest_number(len: usize) -> String {
    let digits = len.to_string().len().max(2);
    format!("{}.", "0".repeat(digits))
}

/// The room a row leaves its name (spec 6): the row less its padding, the
/// number, the queue mark when there is one, the length and the gaps
/// between them.
fn name_room(
    row: f32,
    number: f32,
    queue: Option<f32>,
    length: f32,
    gap: f32,
    padding: f32,
) -> f32 {
    let others = number + length + queue.map_or(0., |queue| queue + gap);
    (row - padding - others - 2. * gap).max(0.)
}

/// The list's height in a section `height` tall whose list starts at
/// `top`: what the button row leaves, and none when not one row fits.
fn list_height(height: f32, top: f32) -> f32 {
    let room = height - top - PL_LIST_BOTTOM;
    if room >= PL_ROW_HEIGHT { room } else { 0. }
}

/// What an empty list says (spec 6): how to fill it on first use, or that
/// the search found nothing. While files are being added to an empty list it
/// says nothing: the bottom line counts them.
fn empty_text(view_empty: bool, list_empty: bool, adding: bool) -> Option<&'static str> {
    match (view_empty, list_empty) {
        (false, _) => None,
        (true, true) if adding => None,
        (true, true) => Some(
            "The playlist is empty. Add files or a folder with Add, drop them here, or press L.",
        ),
        (true, false) => Some("No track matches the search. Esc shows the whole list."),
    }
}

/// What the bottom line says about files being added: nothing for the first
/// moments, then "Finding files..." while the walk goes on.
fn adding_line(adding: &Adding, now: Instant) -> Option<String> {
    if now.saturating_duration_since(adding.since) < PROGRESS_AFTER {
        return None;
    }
    let progress = &adding.progress;
    Some(crate::format::reading(
        progress.done.load(Ordering::Relaxed),
        progress.total.load(Ordering::Relaxed),
    ))
}

impl Player {
    /// The playlist positions of the rows in sight: what the reader reads
    /// first (BS49).
    pub(crate) fn visible_rows(&self) -> Vec<usize> {
        let (offset, height) = {
            let state = self.list_scroll.0.borrow();
            (
                f32::from(state.base_handle.offset().y),
                f32::from(state.base_handle.bounds().size.height),
            )
        };
        let row = f32::from(self.u(PL_ROW_HEIGHT));
        let first = (-offset / row).floor().max(0.) as usize;
        let count = if height > 0. {
            (height / row).ceil() as usize + 1
        } else {
            40
        };
        (first..first + count)
            .filter_map(|shown| self.view.get(shown).copied())
            .collect()
    }

    /// The whole playlist section, `settings.playlist_height` tall. The
    /// equalizer, when shown, is drawn over its top and hides the rows under
    /// it: the list, its scroll position and the buttons stay where they
    /// are, and so does the window's height (spec 2, BS35, BS40). A typing
    /// row opens right under the equalizer, over the list; on a playlist too
    /// short for it there, the equalizer steps aside while the row is open
    /// (BS37), and the list starts below the row as it does without one.
    pub(crate) fn playlist_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let height = self.settings.playlist_height;
        let bar = matches!(self.bar, Some(Bar::Search | Bar::Url));
        let covered = super::playlist_covered(&self.settings, bar);
        let list_top = if bar && covered == 0. {
            PL_LIST_TOP_WITH_BAR
        } else {
            PL_LIST_TOP
        };
        let list_height = list_height(height, list_top);
        let mut section = div()
            .id("playlist")
            .relative()
            .w_full()
            .h(self.u(height))
            .flex_none()
            .border_t_1()
            .border_color(hsla(LINE));
        if list_height > 0. {
            section = section.child(self.list_glass(list_top, list_height, cx));
        }
        section = section
            .children(self.playlist_buttons(height, cx))
            .child(self.bottom_line(height));
        if bar {
            let (x, y, w, h) = PL_BAR;
            if covered > 0. {
                // Over the list: the rows under the field stay out of sight.
                section = section.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(self.u(covered))
                        .w_full()
                        .h(self.u(y + h))
                        .bg(hsla(BODY)),
                );
            }
            section = section.child(self.typing_row((x, covered + y, w, h)));
        }
        if covered > 0. {
            section = section.child(
                div()
                    .id("equalizer-over-playlist")
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(self.u(covered))
                    .bg(hsla(BODY))
                    .border_b_1()
                    .border_color(hsla(LINE))
                    .occlude()
                    .child(self.equalizer_section(false, cx)),
            );
        }
        // After the rest, so the edge can be pulled even where the equalizer
        // covers it.
        section = section.child(self.playlist_edge(cx));
        let Some(asked) = &self.question else {
            return section;
        };
        let scale = self.scale();
        asked.view.update(cx, |question, _| question.scale = scale);
        // Over the rows and the buttons; under the equalizer too where there
        // is room below it.
        let top = if height - covered >= QUESTION_ROOM {
            covered
        } else {
            0.
        };
        section.child(
            div()
                .absolute()
                .top(self.u(top))
                .left_0()
                .w_full()
                .h(self.u(height - top))
                .child(asked.view.clone()),
        )
    }

    /// The search or address field, or the preset name field of the
    /// equalizer, at `rect` of its section.
    pub(crate) fn typing_row(&self, rect: super::layout::Rect) -> impl IntoElement + use<> {
        let (input, placeholder_icon) = match self.bar {
            Some(Bar::Search) => (&self.search_input, true),
            Some(Bar::Url) => (&self.url_input, false),
            _ => (&self.name_input, false),
        };
        let mut field = Input::new(input)
            .xsmall()
            .h(self.u(rect.3))
            .text_size(self.u(ROW_TEXT))
            .cleanable(true);
        if placeholder_icon {
            field = field.prefix(
                svg()
                    .path("icons/search.svg")
                    .size(self.u(12.))
                    .text_color(hsla(MUTED)),
            );
        }
        div()
            .absolute()
            .left(self.u(rect.0))
            .top(self.u(rect.1))
            .w(self.u(rect.2))
            .h(self.u(rect.3))
            .child(field)
    }

    /// The list on its glass, with the empty states and the file info panel.
    fn list_glass(
        &mut self,
        top: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = uniform_list(
            "playlist-rows",
            self.view.len(),
            cx.processor(|this, range: Range<usize>, window, cx| this.rows(range, window, cx)),
        )
        .track_scroll(&self.list_scroll)
        .size_full();
        let glass = div()
            .id("playlist-glass")
            .absolute()
            .left(self.u(PL_X))
            .top(self.u(top))
            .w(self.u(PL_WIDTH))
            .h(self.u(height))
            .bg(hsla(DISPLAY))
            .border_1()
            .border_color(hsla(LINE))
            // The pointer left the list: no row's name scrolls.
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.row_pointer.take().is_some() {
                    cx.notify();
                }
            }))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.border_color(hsla(ACCENT)))
            .on_drop(
                cx.listener(|this, paths: &ExternalPaths, _, cx| this.drop_files(None, paths, cx)),
            )
            .on_drop(cx.listener(|this, _: &DraggedRows, _, cx| this.drop_rows(None, cx)))
            .child(rows)
            .vertical_scrollbar(&self.list_scroll);
        match self.empty_text() {
            Some(text) => glass.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        // The text in a child of its own, at the list's
                        // width: a flex container lays its text out at full
                        // width, which clips the line with no ellipsis.
                        div()
                            .w_full()
                            .px(self.u(24.))
                            .text_center()
                            .text_size(self.u(ROW_TEXT))
                            .text_color(hsla(MUTED))
                            .child(text),
                    ),
            ),
            None => glass,
        }
    }

    fn empty_text(&self) -> Option<&'static str> {
        empty_text(
            self.view.is_empty(),
            self.playlist.is_empty(),
            self.adding.is_some(),
        )
    }

    /// The rows in `range` of the view.
    fn rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let now = Instant::now();
        let font_size = self.u(ROW_TEXT);
        let mut text_font = font(cx.theme().font_family.clone());
        text_font.features = tabular_numbers();
        let shape = |text: String, color: u32, window: &mut Window| {
            let run = TextRun {
                len: text.len(),
                font: text_font.clone(),
                color: hsla(color),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text.into(), font_size, &[run], None)
        };
        // The list inside the glass's 1 px border.
        let row_width = f32::from(self.u(PL_WIDTH)) - 2.;
        let padding = f32::from(self.u(ROW_PADDING.0 + ROW_PADDING.1));
        let gap = f32::from(self.u(ROW_GAP));
        let pointer = self.row_pointer;
        let mut animating = false;
        let current = self.playlist.current().map(|(index, _)| index);
        // Measured, not counted per digit: a digit guessed narrower than the
        // font's puts "1000." on a second line, and the number then sits
        // above its row's text.
        let number_width = shape(widest_number(self.playlist.len()), MUTED, window)
            .width
            .ceil();
        let dragged = DraggedRows {
            count: self.playlist.selected_count().max(1),
            scale: self.scale(),
        };
        let rows = range
            .filter_map(|row| {
                let index = *self.view.get(row)?;
                let entry = self.playlist.get(index)?;
                let is_current = current == Some(index);
                let color = if entry.failed {
                    DANGER
                } else if is_current {
                    ACCENT
                } else {
                    TEXT
                };
                let muted = if is_current { ACCENT } else { MUTED };
                let queued = self.playlist.queue_number(entry.id());
                let length = entry
                    .meta
                    .duration
                    .map(crate::format::duration)
                    .unwrap_or_default();
                // A name too long for its room scrolls in the row under the
                // pointer once the pointer stops; with reduce motion it stays
                // cut and a tooltip shows it whole (spec 6, BS32).
                let hovered = pointer.filter(|pointer| pointer.row == row);
                let full_name = entry.name();
                let mut name = div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(full_name.clone())
                    .into_any_element();
                let mut tooltip = None;
                if hovered.is_some() || self.reduce_motion {
                    let number = f32::from(number_width);
                    let queue_width =
                        queued.map(|n| f32::from(shape(format!("[{n}]"), ACCENT, window).width));
                    let length_width = f32::from(shape(length.clone(), muted, window).width);
                    let line = shape(full_name.clone(), color, window);
                    let room =
                        name_room(row_width, number, queue_width, length_width, gap, padding);
                    let long = f32::from(line.width) > room;
                    if long && self.reduce_motion {
                        tooltip = Some(full_name.clone());
                    } else if long && let Some(hovered) = hovered {
                        animating = true;
                        if let Some(scrolled) = hovered.scrolled(now) {
                            let width = f32::from(line.width);
                            let span = width + f32::from(self.u(SCROLL_GAP));
                            let offset = marquee_offset(
                                scrolled.as_secs_f32(),
                                f32::from(self.u(SCROLL_SPEED)),
                                width,
                                f32::from(self.u(SCROLL_GAP)),
                            );
                            name = canvas(
                                |_, _, _| {},
                                move |bounds, _, window, cx| {
                                    let mask = ContentMask { bounds };
                                    window.with_content_mask(Some(mask), |window| {
                                        for start in [-offset, span - offset] {
                                            let origin =
                                                point(bounds.origin.x + px(start), bounds.origin.y);
                                            let _ = line.paint(
                                                origin,
                                                bounds.size.height,
                                                TextAlign::Left,
                                                None,
                                                window,
                                                cx,
                                            );
                                        }
                                    });
                                },
                            )
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .into_any_element();
                        }
                    }
                }
                let row_element = div()
                    .id(("playlist-row", row))
                    .h(self.u(PL_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(self.u(ROW_GAP))
                    .pl(self.u(ROW_PADDING.0))
                    // Room for the scrollbar, which sits over the right edge.
                    .pr(self.u(ROW_PADDING.1))
                    .text_size(self.u(ROW_TEXT))
                    .text_color(hsla(color))
                    .font_features(tabular_numbers())
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_none()
                            .w(number_width)
                            .whitespace_nowrap()
                            .text_right()
                            .text_color(hsla(muted))
                            .children(probe(format!("row number {row}")))
                            .child(format!("{}.", index + 1)),
                    )
                    .child(name)
                    .children(queued.map(|n| {
                        div()
                            .flex_none()
                            .text_color(hsla(ACCENT))
                            .child(format!("[{n}]"))
                    }))
                    .child(
                        div()
                            .flex_none()
                            .text_color(hsla(muted))
                            .children(probe(format!("row length {row}")))
                            .child(length),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.row_pressed(row, &event.modifiers, cx)
                        }),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.row_clicked(row, event, cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.row_menu_at(row, event.position, window, cx)
                        }),
                    )
                    .on_drag(dragged.clone(), |rows, offset, _, cx| {
                        cx.new(|_| RowsLabel::new(rows, offset))
                    })
                    .drag_over::<DraggedRows>(|style, _, _, _| {
                        style.border_t_1().border_color(hsla(ACCENT))
                    })
                    .drag_over::<ExternalPaths>(|style, _, _, _| {
                        style.border_t_1().border_color(hsla(ACCENT))
                    })
                    .on_drop(cx.listener(move |this, _: &DraggedRows, _, cx| {
                        this.drop_rows(Some(row), cx)
                    }))
                    .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                        this.drop_files(Some(row), paths, cx)
                    }));
                let row_element = row_element.on_mouse_move(cx.listener(
                    move |this, _: &MouseMoveEvent, _, cx| {
                        let moved = RowPointer::moved(this.row_pointer, row, Instant::now());
                        if this.row_pointer.is_none_or(|last| last.row != row) {
                            cx.notify();
                        }
                        this.row_pointer = Some(moved);
                    },
                ));
                let row_element = match tooltip {
                    Some(text) => row_element
                        .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx)),
                    None => row_element,
                };
                Some(if entry.selected {
                    row_element.bg(hsla(SELECTED))
                } else {
                    row_element.hover(|style| style.bg(hsla(HOVER)))
                })
            })
            .collect();
        // A long name under the pointer waits, then scrolls: draw on.
        if animating {
            self.row_moves = true;
            self.draw_again(crate::vis::frame_delay(Duration::ZERO), window, cx);
        }
        rows
    }

    /// The text buttons under the list, each opening its menu.
    fn playlist_buttons(&self, height: f32, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let y = height - PL_BUTTONS_FROM_BOTTOM;
        let section_top = super::layout::SECTIONS_TOP;
        let mut x = PL_X;
        let mut buttons = Vec::new();
        for (i, (label, width)) in PL_BUTTONS.iter().enumerate() {
            let rect = (x, y, *width, PL_BUTTON_HEIGHT);
            let menu_at = point(self.u(x), self.u(section_top + y));
            let button = self
                .button(label, rect)
                .text_size(self.u(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(hsla(TEXT))
                .child(*label)
                .on_click(
                    cx.listener(move |this, _, window, cx| match button_press(i) {
                        ButtonPress::Menu(menu) => this.button_menu(menu).show(menu_at, window, cx),
                        ButtonPress::Search => this.open_bar(Bar::Search, window, cx),
                    }),
                );
            buttons.push(button);
            x += width + PL_BUTTON_GAP;
        }
        buttons
    }

    /// The bottom line (spec 6): count and length of all tracks, then of the
    /// selected ones, or how far adding files has got.
    fn bottom_line(&self, height: f32) -> impl IntoElement + use<> {
        let adding = self
            .adding
            .as_ref()
            .and_then(|adding| adding_line(adding, Instant::now()))
            // Then the tags being read in the background (BS49).
            .or_else(|| {
                self.reading
                    .map(|(done, total)| crate::format::reading(done, total))
            });
        let lines = crate::format::bottom_line(
            self.playlist.totals(false),
            self.playlist.totals(true),
            adding,
        );
        let buttons: f32 = PL_BUTTONS.iter().map(|(_, w)| w + PL_BUTTON_GAP).sum();
        let left = PL_X + buttons + 4.;
        div()
            .absolute()
            .left(self.u(left))
            .top(self.u(height - PL_BUTTONS_FROM_BOTTOM))
            .w(self.u(PL_X + PL_WIDTH - left))
            .h(self.u(PL_BUTTON_HEIGHT))
            .flex()
            .flex_col()
            .justify_center()
            .items_end()
            .text_size(self.u(SMALL_TEXT))
            .line_height(self.u(SMALL_TEXT + 1.))
            .text_color(hsla(MUTED))
            .font_features(tabular_numbers())
            .children(lines)
    }

    /// The bottom edge: dragging it stretches the playlist (spec 2).
    fn playlist_edge(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("playlist-edge")
            .absolute()
            .left_0()
            .bottom_0()
            .w_full()
            .h(self.u(PL_GRIP))
            .cursor(CursorStyle::ResizeUpDown)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let drag = Drag::BottomEdge {
                        from: f32::from(event.position.y),
                        height: this.settings.playlist_height,
                    };
                    this.begin_drag(drag, event.position, cx);
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{
        Adding, PROGRESS_AFTER, ROW_SCROLL_AFTER, RowPointer, adding_line, empty_text, list_height,
        marquee_offset, name_room, widest_number,
    };
    use crate::ui::layout::{PL_LIST_TOP, PL_LIST_TOP_WITH_BAR};

    /// BS40: the equalizer covers the list without moving it, so the list
    /// keeps what the rest of the section leaves; a section too short for a
    /// row shows no list.
    #[test]
    fn the_list_keeps_what_the_buttons_leave() {
        assert_eq!(list_height(240., PL_LIST_TOP), 194.);
        assert_eq!(list_height(240., PL_LIST_TOP_WITH_BAR), 166.);
        assert_eq!(list_height(120., PL_LIST_TOP), 74.);
        assert_eq!(list_height(63., PL_LIST_TOP), 0., "17 units");
        assert_eq!(list_height(64., PL_LIST_TOP), 18., "one row");
    }
    use crate::playlist::scan::Progress;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    #[test]
    fn a_quick_add_shows_no_progress_and_a_slow_one_counts() {
        let since = Instant::now();
        let adding = Adding {
            progress: Arc::new(Progress::default()),
            since,
        };
        assert_eq!(
            adding_line(&adding, since + Duration::from_millis(120)),
            None
        );
        let later = since + PROGRESS_AFTER;
        assert_eq!(
            adding_line(&adding, later).as_deref(),
            Some("Finding files...")
        );
        adding.progress.total.store(1195, Ordering::Relaxed);
        adding.progress.done.store(340, Ordering::Relaxed);
        assert_eq!(
            adding_line(&adding, later).as_deref(),
            Some("Reading tags: 340 of 1195")
        );
    }

    #[test]
    fn an_empty_list_says_how_to_fill_it_unless_files_are_coming() {
        assert_eq!(
            empty_text(true, true, false),
            Some(
                "The playlist is empty. Add files or a folder with Add, drop them here, or press L."
            )
        );
        assert_eq!(empty_text(true, true, true), None, "the bottom line counts");
        assert_eq!(
            empty_text(true, false, false),
            Some("No track matches the search. Esc shows the whole list.")
        );
        assert_eq!(empty_text(false, false, true), None);
    }

    #[test]
    fn a_long_name_scrolls_half_a_second_after_the_pointer_stops_on_its_row() {
        let start = Instant::now();
        let on_3 = RowPointer::moved(None, 3, start);
        assert_eq!(on_3.scrolled(start + Duration::from_millis(499)), None);
        assert_eq!(
            on_3.scrolled(start + ROW_SCROLL_AFTER + Duration::from_millis(200)),
            Some(Duration::from_millis(200))
        );
        // Moving on the row before then starts the wait over.
        let later = start + Duration::from_millis(300);
        let still_moving = RowPointer::moved(Some(on_3), 3, later);
        assert_eq!(still_moving.since, later);
        // Once it scrolls, a small move keeps it scrolling.
        let scrolling = start + Duration::from_millis(900);
        assert_eq!(RowPointer::moved(Some(on_3), 3, scrolling), on_3);
        // Another row waits on its own.
        let on_4 = RowPointer::moved(Some(on_3), 4, scrolling);
        assert_eq!((on_4.row, on_4.since), (4, scrolling));
        assert_eq!(ROW_SCROLL_AFTER, Duration::from_millis(500));
    }

    #[test]
    fn a_scrolling_name_comes_round_after_its_gap() {
        assert_eq!(marquee_offset(0., 28., 300., 48.), 0.);
        assert!((marquee_offset(1., 28., 300., 48.) - 28.).abs() < 1e-4);
        // 348 units a round at 28 a second: after 13 s, 364 units, 16 into the next.
        assert!((marquee_offset(13., 28., 300., 48.) - 16.).abs() < 1e-3);
    }

    #[test]
    fn a_name_has_the_row_less_its_other_columns() {
        // 428 wide, padding 6 + 14, number 25, length 26, gaps of 6.
        assert_eq!(name_room(428., 25., None, 26., 6., 20.), 345.);
        // A queue mark takes its width and one more gap.
        assert_eq!(name_room(428., 25., Some(18.), 26., 6., 20.), 321.);
        assert_eq!(name_room(30., 25., None, 26., 6., 20.), 0.);
    }

    #[test]
    fn the_number_column_is_measured_on_the_last_rows_digit_count() {
        // Short lists keep two digits, so 9 and 10 rows line up alike.
        assert_eq!(widest_number(0), "00.");
        assert_eq!(widest_number(9), "00.");
        assert_eq!(widest_number(99), "00.");
        assert_eq!(widest_number(100), "000.");
        assert_eq!(widest_number(999), "000.");
        assert_eq!(widest_number(1000), "0000.");
        assert_eq!(widest_number(1196), "0000.");
    }
}
