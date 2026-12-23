//! The parts of the player window that redraw on their own (spec 4, BS47).
//! The visualization with the clock, and the scrolling title, move every
//! frame; the rest of the window changes only when its state does. Each part
//! is a view of its own: the first two draw each frame without the playlist,
//! the equalizer or the buttons being laid out again, the last two are
//! cached and drawn again only when the player says its state changed.

use super::Player;
use crate::vis;
use gpui_kit::*;
use std::time::{Duration, Instant};

/// Two asks for a frame this close together are one frame.
const SAME_FRAME: Duration = Duration::from_millis(2);

/// How often the clock and the play state icon look again when nothing
/// moves each frame: the clock changes by the second, a paused one blinks
/// twice a second.
const CLOCK_EVERY: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Piece {
    /// The left glass: play state, clock and visualization.
    Left,
    /// The right glass: the scrolling title and the stream info.
    Right,
    /// The main section but for its glasses.
    Main,
    /// The playlist section, with the equalizer drawn over it.
    Playlist,
}

pub(crate) struct PlayerPiece {
    player: WeakEntity<Player>,
    piece: Piece,
    /// A cached part is drawn again when the player changes.
    watching: Option<Subscription>,
}

impl PlayerPiece {
    pub(crate) fn new(player: WeakEntity<Player>, piece: Piece) -> PlayerPiece {
        PlayerPiece {
            player,
            piece,
            watching: None,
        }
    }

    /// Draw again when the player notifies, for the parts the window caches.
    fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watching.is_some() || !matches!(self.piece, Piece::Main | Piece::Playlist) {
            return;
        }
        if let Some(player) = self.player.upgrade() {
            self.watching = Some(cx.observe(&player, |_, _, cx| cx.notify()));
        }
    }
}

impl Player {
    /// Draw what moves again after `wait`: at once for the display's next
    /// frame. There is one timer for all of it. With one each, two parts that
    /// started apart drew the whole window twice as often on a display faster
    /// than 60 Hz (BS47).
    pub(crate) fn draw_again(
        &mut self,
        wait: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if wait.is_zero() {
            window.request_animation_frame();
            return;
        }
        let due = cx.background_executor().now() + wait;
        if self
            .next_draw
            .is_some_and(|pending| pending <= due + SAME_FRAME)
        {
            return;
        }
        self.next_draw = Some(due);
        #[cfg(test)]
        renders::note_frame_asked();
        cx.spawn(async move |this: WeakEntity<Player>, cx: &mut AsyncApp| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |player, cx| {
                // A sooner frame was asked for meanwhile: its timer draws.
                if player.next_draw != Some(due) {
                    return;
                }
                player.next_draw = None;
                player.left_view.update(cx, |_, cx| cx.notify());
                player.right_view.update(cx, |_, cx| cx.notify());
                if std::mem::take(&mut player.row_moves) {
                    player.playlist_view.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }
}

impl Render for PlayerPiece {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        renders::note(self.piece);
        self.watch(cx);
        let started = Instant::now();
        let piece = self.piece;
        let built = self.player.update(cx, |player, pcx| {
            let hidden = player.out_of_sight;
            match piece {
                Piece::Left => {
                    if hidden {
                        player.last_frame = None;
                    } else {
                        player.advance_vis();
                    }
                    let element = player.left_glass(pcx).into_any_element();
                    let wait = if hidden {
                        None
                    } else if player.vis_moving() {
                        Some(vis::frame_delay(started.elapsed()))
                    } else if player.clock_moves() {
                        Some(CLOCK_EVERY)
                    } else {
                        player.last_frame = None;
                        None
                    };
                    if let Some(wait) = wait {
                        player.draw_again(wait, window, pcx);
                    }
                    element
                }
                Piece::Right => {
                    if hidden {
                        player.last_title_frame = None;
                    } else {
                        player.advance_title();
                    }
                    let element = player.right_glass(window, pcx).into_any_element();
                    let wait = if !hidden && player.title_scrolling {
                        Some(vis::frame_delay(started.elapsed()))
                    } else {
                        player.last_title_frame = None;
                        None
                    };
                    if let Some(wait) = wait {
                        player.draw_again(wait, window, pcx);
                    }
                    element
                }
                Piece::Main => player.main_section(pcx).into_any_element(),
                Piece::Playlist => player.playlist_section(pcx).into_any_element(),
            }
        });
        built.unwrap_or_else(|_| div().into_any_element())
    }
}

/// How many times each part was drawn, for the tests that show the rest of
/// the window stands still while the visualization moves.
#[cfg(test)]
pub(crate) mod renders {
    use super::Piece;
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static COUNTS: RefCell<HashMap<&'static str, usize>> = RefCell::new(HashMap::new());
    }

    fn name(piece: Piece) -> &'static str {
        match piece {
            Piece::Left => "left",
            Piece::Right => "right",
            Piece::Main => "main",
            Piece::Playlist => "playlist",
        }
    }

    pub(super) fn note(piece: Piece) {
        COUNTS.with(|counts| *counts.borrow_mut().entry(name(piece)).or_default() += 1);
    }

    /// A frame was asked for with a timer: the pacing's own count.
    pub(super) fn note_frame_asked() {
        COUNTS.with(|counts| *counts.borrow_mut().entry("asked").or_default() += 1);
    }

    pub(crate) fn frames_asked() -> usize {
        COUNTS.with(|counts| counts.borrow().get("asked").copied().unwrap_or(0))
    }

    pub(crate) fn count(piece: Piece) -> usize {
        COUNTS.with(|counts| counts.borrow().get(name(piece)).copied().unwrap_or(0))
    }
}
