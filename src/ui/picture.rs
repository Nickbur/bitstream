//! Cover pictures as the windows draw them (spec 3 "Cover", BS47): decoded,
//! turned upright and scaled down to the size they are drawn at, off the
//! window's thread. Whoever shows a picture holds it, and GPUI keeps no copy
//! of it, unlike an encoded `Image`, which it caches until told to forget. So
//! dropping the last handle frees the memory, and the texture goes with the
//! next frame.

use gpui_kit::RenderImage;
use std::sync::Arc;

pub type Picture = Arc<RenderImage>;

// The longest side each place draws at, in pixels: its size in design units
// at the largest window scale (200%) on a display of 2 pixels a point.
/// The 250 unit preview of the title glass.
pub const PREVIEW_PIXELS: u32 = 1000;
/// The 44 unit square of the title glass.
pub const GLASS_PIXELS: u32 = 176;
/// The 64 unit cover of the track-change card.
pub const CARD_PIXELS: u32 = 256;
/// The 112 unit cover of File info.
pub const FILE_INFO_PIXELS: u32 = 448;
/// The found covers: 84 units beside the track's own, 24 in the table.
pub const LIST_PIXELS: u32 = 336;

/// The picture in `bytes`, at most `side` pixels a side; none for bytes that
/// are no picture the player can read (spec 2, BS32: no picture then).
pub fn decode(bytes: &[u8], side: u32) -> Option<Picture> {
    upright(bytes).map(|picture| within(&picture, side))
}

/// The title glass's two pictures of one cover, decoded once.
#[derive(Clone)]
pub struct TitleCover {
    pub square: Picture,
    pub preview: Picture,
}

impl TitleCover {
    pub fn decode(bytes: &[u8]) -> Option<TitleCover> {
        upright(bytes).map(|picture| TitleCover {
            square: within(&picture, GLASS_PIXELS),
            preview: within(&picture, PREVIEW_PIXELS),
        })
    }
}

fn upright(bytes: &[u8]) -> Option<image::DynamicImage> {
    crate::tags::decode_upright(bytes)
        .inspect_err(|error| log::debug!("cannot show a cover: {error}"))
        .ok()
}

fn within(picture: &image::DynamicImage, side: u32) -> Picture {
    let mut pixels = if picture.width() > side || picture.height() > side {
        picture.thumbnail(side, side).into_rgba8()
    } else {
        picture.to_rgba8()
    };
    // GPUI draws BGRA.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(pixels)]))
}

#[cfg(test)]
mod tests {
    // Named imports: a glob would bring GPUI's own `test` attribute.
    use super::{GLASS_PIXELS, PREVIEW_PIXELS, TitleCover, decode};

    fn png(width: u32, height: u32) -> Vec<u8> {
        let picture = image::RgbImage::from_pixel(width, height, image::Rgb([200, 40, 10]));
        let mut out = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut out, image::ImageFormat::Png)
            .expect("a png");
        out.into_inner()
    }

    fn sides(picture: &super::Picture) -> (i32, i32) {
        let size = picture.size(0);
        (size.width.0, size.height.0)
    }

    #[test]
    fn a_large_cover_is_scaled_down_to_the_size_it_is_drawn_at() {
        let cover = TitleCover::decode(&png(3000, 1500)).expect("a picture");
        assert_eq!(sides(&cover.preview), (PREVIEW_PIXELS as i32, 500));
        assert_eq!(sides(&cover.square), (GLASS_PIXELS as i32, 88));
    }

    #[test]
    fn a_small_cover_is_never_scaled_up_and_is_drawn_blue_first() {
        let picture = decode(&png(20, 10), 256).expect("a picture");
        assert_eq!(sides(&picture), (20, 10));
        assert_eq!(
            picture.as_bytes(0).expect("a frame")[..4],
            [10, 40, 200, 255],
            "GPUI takes BGRA"
        );
    }

    #[test]
    fn bytes_that_are_no_picture_give_none() {
        assert!(decode(b"not a picture", 256).is_none());
        assert!(TitleCover::decode(&[]).is_none());
    }
}
