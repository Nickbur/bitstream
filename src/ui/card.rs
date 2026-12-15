//! The track-change card (spec 2, BS9): a small `panel` window by the tray for
//! a few seconds when the track changes while the player is hidden or
//! minimized. It shows where the track is in the playlist, its length, its
//! number on the album and title, the artist and the album, with the cover
//! at its left when the track has one; its background lets the desktop show
//! faintly through (BS32). It takes no focus; a click on it opens the player.

use super::theme::{MUTED, PANEL, TEXT, hsla, tabular_numbers};
use crate::inbox::{self, Request};
use crate::media::TrackMeta;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use std::sync::Arc;
use std::time::Duration;

/// How long the card stays (spec 2: 3-4 seconds).
pub const SHOWN_FOR: Duration = Duration::from_millis(3500);

/// The card's width and the heights of its parts, in design units.
pub const WIDTH: f32 = 300.;
const PADDING: f32 = 10.;
const SMALL_LINE: f32 = 16.;
const TITLE_LINE: f32 = 20.;
const GAP: f32 = 4.;
/// The cover's side (passport, "Track-change card"): about 64 px at 100%.
const COVER: f32 = 64.;
/// How opaque the background is: the desktop shows faintly through it, the
/// words and the cover stay solid (passport, BS32).
pub const OPACITY: f32 = 0.9;

/// The card's words.
#[derive(Clone, Debug, PartialEq)]
pub struct CardText {
    /// "12 of 1199": the track's place in the playlist; "Not in the
    /// playlist" for a track taken out while it plays.
    pub place: String,
    /// "4:12", when the length is known.
    pub length: Option<String>,
    /// "7. Obijmy": the album track number (G9) and the title, or the file
    /// name when the tags have no title.
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
}

/// The card for the track at `position` (from 1) of `total`, none when it
/// was taken out of the playlist. `number` is its album track number: from
/// the tags, or its number in a CUE sheet.
pub fn card_text(
    position: Option<usize>,
    total: usize,
    meta: &TrackMeta,
    number: Option<u32>,
    fallback: &str,
) -> CardText {
    let name = meta.title.clone().unwrap_or_else(|| fallback.to_string());
    CardText {
        place: match position {
            Some(position) => format!("{position} of {total}"),
            None => "Not in the playlist".to_string(),
        },
        length: meta.duration.map(crate::format::duration),
        title: match number {
            Some(number) => format!("{number}. {name}"),
            None => name,
        },
        artist: meta.artist.clone(),
        album: meta.album.clone(),
    }
}

/// The card's height in design units: the lines it has, no empty ones.
pub fn height(text: &CardText) -> f32 {
    let optional = [&text.artist, &text.album]
        .iter()
        .filter(|line| line.is_some())
        .count() as f32;
    PADDING * 2. + SMALL_LINE + GAP + TITLE_LINE + optional * SMALL_LINE
}

/// The card's size in design units: as tall as its lines, and as the cover
/// with its padding when there is one, which takes room beside the lines.
pub fn size(text: &CardText, cover: bool) -> (f32, f32) {
    let lines = height(text);
    if cover {
        (WIDTH + COVER + PADDING, lines.max(COVER + 2. * PADDING))
    } else {
        (WIDTH, lines)
    }
}

/// A cover's picture format, told by its first bytes; none for one the card
/// can't show (spec 2, BS32: no picture and no gap then).
pub fn picture_format(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => Some(ImageFormat::Jpeg),
        [0x89, b'P', b'N', b'G', ..] => Some(ImageFormat::Png),
        [b'G', b'I', b'F', b'8', ..] => Some(ImageFormat::Gif),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some(ImageFormat::Webp),
        [b'B', b'M', ..] => Some(ImageFormat::Bmp),
        _ => None,
    }
}

/// The cover the card draws from a picture's bytes.
pub fn cover_image(bytes: Vec<u8>) -> Option<Arc<Image>> {
    picture_format(&bytes).map(|format| Arc::new(Image::from_bytes(format, bytes)))
}

/// The card's window content.
pub struct Card {
    pub text: CardText,
    pub cover: Option<Arc<Image>>,
    pub scale: f32,
}

impl Card {
    fn u(&self, units: f32) -> Pixels {
        px(units * self.scale)
    }

    fn line(&self, text: String) -> Div {
        div()
            .h(self.u(SMALL_LINE))
            .w_full()
            .flex()
            .items_center()
            .text_size(self.u(12.))
            .text_color(hsla(MUTED))
            .child(ending(text))
    }
}

/// A line's text, ending in an ellipsis when it is too long. It sits in a
/// child of its own: a flex container lays its text out at full width, which
/// clips the line with no ellipsis.
fn ending(text: String) -> Div {
    div().flex_1().min_w_0().truncate().child(text)
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = cx.theme().font_family.clone();
        let text = self.text.clone();
        let top = div()
            .h(self.u(SMALL_LINE))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .text_size(self.u(12.))
            .text_color(hsla(MUTED))
            .font_features(tabular_numbers())
            .child(text.place)
            .children(text.length);
        let title = div()
            .mt(self.u(GAP))
            .h(self.u(TITLE_LINE))
            .w_full()
            .flex()
            .items_center()
            .text_size(self.u(14.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(hsla(TEXT))
            .child(ending(text.title));
        let lines = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(top)
            .child(title)
            .children(text.artist.map(|artist| self.line(artist)))
            .children(text.album.map(|album| self.line(album)));
        div()
            .id("track-card")
            .size_full()
            .flex()
            .gap(self.u(PADDING))
            .p(self.u(PADDING))
            .bg(hsla(PANEL).opacity(OPACITY))
            .font_family(font)
            .cursor_pointer()
            // A click opens the player; the card goes with the next look.
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                inbox::send(Request::Show);
                window.remove_window();
            })
            .children(self.cover.clone().map(|cover| {
                img(cover)
                    .flex_none()
                    .size(self.u(COVER))
                    .object_fit(ObjectFit::Cover)
            }))
            .child(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::{CardText, card_text, height, picture_format, size};
    use crate::media::TrackMeta;
    use gpui_kit::ImageFormat;

    fn tagged() -> TrackMeta {
        TrackMeta {
            artist: Some("Okean Elzy".into()),
            title: Some("Obijmy".into()),
            album: Some("Supersymetriya".into()),
            track: Some(7),
            duration: Some(252.4),
            ..TrackMeta::default()
        }
    }

    #[test]
    fn the_card_names_place_length_number_title_artist_and_album() {
        let text = card_text(Some(12), 1199, &tagged(), Some(7), "07 Obijmy");
        assert_eq!(
            text,
            CardText {
                place: "12 of 1199".into(),
                length: Some("4:12".into()),
                title: "7. Obijmy".into(),
                artist: Some("Okean Elzy".into()),
                album: Some("Supersymetriya".into()),
            }
        );
        assert_eq!(height(&text), 92.);
    }

    #[test]
    fn a_file_without_tags_shows_its_name_and_no_empty_lines() {
        let text = card_text(Some(1), 1, &TrackMeta::default(), None, "Track 03");
        assert_eq!(text.title, "Track 03");
        assert_eq!(text.place, "1 of 1");
        assert_eq!(
            (text.length.clone(), text.artist.clone(), text.album.clone()),
            (None, None, None)
        );
        assert_eq!(height(&text), 60.);
    }

    #[test]
    fn a_cue_track_shows_its_sheet_number() {
        let meta = TrackMeta {
            title: Some("Druh".into()),
            ..TrackMeta::default()
        };
        assert_eq!(
            card_text(Some(5), 20, &meta, Some(2), "Gloria").title,
            "2. Druh"
        );
        assert_eq!(
            card_text(None, 20, &meta, None, "Gloria").place,
            "Not in the playlist"
        );
    }

    #[test]
    fn a_cover_takes_room_beside_the_lines_and_at_least_its_own_height() {
        let tagged = card_text(Some(1), 13, &tagged(), Some(7), "07 Obijmy");
        assert_eq!(size(&tagged, false), (300., height(&tagged)));
        assert_eq!(height(&tagged), 92.);
        assert_eq!(
            size(&tagged, true),
            (374., 92.),
            "the lines are taller than the cover"
        );
        let bare = card_text(Some(9), 13, &TrackMeta::default(), None, "Track 07");
        assert_eq!(height(&bare), 60.);
        assert_eq!(size(&bare, true), (374., 84.), "the cover sets the height");
    }

    #[test]
    fn a_cover_is_told_by_its_first_bytes() {
        assert_eq!(
            picture_format(&[0xFF, 0xD8, 0xFF, 0xE0, 0]),
            Some(ImageFormat::Jpeg)
        );
        assert_eq!(picture_format(b"\x89PNG\r\n\x1a\n"), Some(ImageFormat::Png));
        assert_eq!(picture_format(b"GIF89a"), Some(ImageFormat::Gif));
        assert_eq!(
            picture_format(b"RIFF\0\0\0\0WEBPVP8 "),
            Some(ImageFormat::Webp)
        );
        assert_eq!(picture_format(b"BM6"), Some(ImageFormat::Bmp));
        assert_eq!(picture_format(b"not a picture"), None);
        assert_eq!(picture_format(&[]), None);
    }
}
