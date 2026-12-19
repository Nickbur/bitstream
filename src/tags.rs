//! Reading and writing the tags a file carries, for the tag editor (spec
//! 6.1, BS44, BS45): track and disc numbers, BPM, title, artist, album,
//! album artist, year, genre, comment, composer, publisher, lyrics and the
//! front cover. Each field maps to the frame or key its format uses (ID3v2
//! in MP3, Vorbis comments in FLAC, Ogg and Opus, atoms in M4A, APE items)
//! through `lofty`.
//!
//! A file is never written in place: the tags go into a copy in the same
//! folder, which replaces the original only when complete, so a failure
//! leaves the original as it was.

use crate::playlist::{Entry, Location};
use lofty::config::WriteOptions;
use lofty::file::TaggedFile;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::*;
use lofty::tag::{ItemKey, Tag};
use std::fmt;
use std::path::{Path, PathBuf};

/// The longest side of a stored cover, in pixels (BS45).
const COVER_SIDE: u32 = 1000;
/// Marks the temporary copy a write goes through.
const TEMP_MARK: &str = ".bitstream-tags";
/// The longest side of a cover shown in a list.
const SMALL_SIDE: u32 = 256;
/// JPEG quality of a stored cover.
const COVER_QUALITY: u8 = 85;

// Where each field lives, first mapped key of the file's tag type wins:
// lyrics are USLT, LYRICS and ©lyr; publisher is TPUB, ORGANIZATION or LABEL;
// BPM is TBPM, BPM and tmpo; the year is the recording date.
const TITLE: [ItemKey; 1] = [ItemKey::TrackTitle];
const ARTIST: [ItemKey; 1] = [ItemKey::TrackArtist];
const ALBUM: [ItemKey; 1] = [ItemKey::AlbumTitle];
const ALBUM_ARTIST: [ItemKey; 1] = [ItemKey::AlbumArtist];
const YEAR: [ItemKey; 2] = [ItemKey::RecordingDate, ItemKey::Year];
const GENRE: [ItemKey; 1] = [ItemKey::Genre];
const COMMENT: [ItemKey; 1] = [ItemKey::Comment];
const COMPOSER: [ItemKey; 1] = [ItemKey::Composer];
const PUBLISHER: [ItemKey; 2] = [ItemKey::Publisher, ItemKey::Label];
const LYRICS: [ItemKey; 2] = [ItemKey::UnsyncLyrics, ItemKey::Lyrics];
const BPM: [ItemKey; 2] = [ItemKey::IntegerBpm, ItemKey::Bpm];

#[derive(Debug)]
pub enum Error {
    /// A station has no file to write.
    Station,
    /// A CUE track or a song of a multi-song file: its file holds the whole
    /// album, so one track's tags can't be written to it.
    SharedFile,
    /// The file is open elsewhere (the player is playing it), so the
    /// finished copy can't replace it yet; try again later.
    Busy,
    /// The file can't be read as tagged audio, or its format has no tags.
    Unsupported(String),
    /// The cover picture is not a JPEG or a PNG, or can't be decoded.
    Cover(String),
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Station => f.write_str("a station has no file to edit"),
            Error::SharedFile => {
                f.write_str("the file holds a whole album, so one track's tags can't be written")
            }
            Error::Busy => f.write_str("the file is in use; try again when it is free"),
            Error::Unsupported(why) => write!(f, "can't edit the tags of this file: {why}"),
            Error::Cover(why) => write!(f, "can't use this picture: {why}"),
            Error::Io(e) => write!(f, "can't write the file: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Error {
        Error::Io(error)
    }
}

/// The file of an entry the editor can write; stations and CUE tracks are
/// refused (spec 6.1).
pub fn editable(entry: &Entry) -> Result<&Path, Error> {
    match &entry.location {
        Location::Url(_) => Err(Error::Station),
        Location::File(_) if entry.span.is_some() || entry.song.is_some() => Err(Error::SharedFile),
        Location::File(path) => Ok(path),
    }
}

/// A cover as stored in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cover {
    pub data: Vec<u8>,
    /// "image/jpeg", "image/png"...
    pub mime: String,
}

/// What a file says in the editable fields; none for a field it has not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub track: Option<u32>,
    pub disc: Option<u32>,
    pub bpm: Option<u32>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub year: Option<String>,
    pub genre: Option<String>,
    pub comment: Option<String>,
    pub composer: Option<String>,
    pub publisher: Option<String>,
    pub lyrics: Option<String>,
    pub cover: Option<Cover>,
}

/// What an edit does to one field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Change<T> {
    /// Leave the file's value alone.
    #[default]
    Keep,
    Set(T),
    Clear,
}

/// What an edit does to the cover.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CoverChange {
    #[default]
    Keep,
    /// A JPEG or a PNG; [`normalize_cover`] makes the JPEG to store.
    Replace(Vec<u8>),
    Remove,
}

/// An edit of the editable fields; what is not named is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    pub track: Change<u32>,
    pub disc: Change<u32>,
    pub bpm: Change<u32>,
    pub title: Change<String>,
    pub artist: Change<String>,
    pub album: Change<String>,
    pub album_artist: Change<String>,
    pub year: Change<String>,
    pub genre: Change<String>,
    pub comment: Change<String>,
    pub composer: Change<String>,
    pub publisher: Change<String>,
    pub lyrics: Change<String>,
    pub cover: CoverChange,
}

fn unsupported(error: impl fmt::Display) -> Error {
    Error::Unsupported(error.to_string())
}

fn text(tag: &Tag, keys: &[ItemKey]) -> Option<String> {
    keys.iter()
        .find_map(|&key| tag.get_string(key))
        .map(str::to_string)
        .filter(|value| !value.is_empty())
}

/// The editable fields of the file at `path`.
pub fn read(path: &Path) -> Result<Fields, Error> {
    let file = lofty::read_from_path(path).map_err(unsupported)?;
    let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) else {
        return Ok(Fields::default());
    };
    Ok(Fields {
        track: tag.track(),
        disc: tag.disk(),
        bpm: text(tag, &BPM)
            .and_then(|bpm| bpm.trim().parse::<f64>().ok().map(|n| n.round() as u32)),
        title: text(tag, &TITLE),
        artist: text(tag, &ARTIST),
        album: text(tag, &ALBUM),
        album_artist: text(tag, &ALBUM_ARTIST),
        year: text(tag, &YEAR),
        genre: text(tag, &GENRE),
        comment: text(tag, &COMMENT),
        composer: text(tag, &COMPOSER),
        publisher: text(tag, &PUBLISHER),
        lyrics: text(tag, &LYRICS),
        cover: cover_of(&file),
    })
}

fn cover_of(file: &TaggedFile) -> Option<Cover> {
    crate::media::front_picture(file).map(|picture| Cover {
        data: picture.data().to_vec(),
        mime: picture
            .mime_type()
            .map_or_else(|| "application/octet-stream".to_string(), |m| m.to_string()),
    })
}

/// Write `value` under the first of `keys` the tag's format maps, taking
/// the field's other spellings away so only one is left.
fn set_text(tag: &mut Tag, keys: &[ItemKey], value: &str) -> Result<(), Error> {
    clear_text(tag, keys);
    let tag_type = tag.tag_type();
    let key = keys
        .iter()
        .copied()
        .find(|key| key.map_key(tag_type).is_some())
        .ok_or_else(|| unsupported(format!("{tag_type:?} tags have no such field")))?;
    if tag.insert_text(key, value.to_string()) {
        Ok(())
    } else {
        Err(unsupported(format!(
            "{tag_type:?} tags can't hold this value"
        )))
    }
}

fn clear_text(tag: &mut Tag, keys: &[ItemKey]) {
    for &key in keys {
        tag.remove_key(key);
    }
}

fn change_text(tag: &mut Tag, keys: &[ItemKey], change: &Change<String>) -> Result<(), Error> {
    match change {
        Change::Keep => Ok(()),
        Change::Set(value) if value.is_empty() => {
            clear_text(tag, keys);
            Ok(())
        }
        Change::Set(value) => set_text(tag, keys, value),
        Change::Clear => {
            clear_text(tag, keys);
            Ok(())
        }
    }
}

fn change_number(tag: &mut Tag, keys: &[ItemKey], change: &Change<u32>) -> Result<(), Error> {
    match change {
        Change::Keep => Ok(()),
        Change::Set(n) => set_text(tag, keys, &n.to_string()),
        Change::Clear => {
            clear_text(tag, keys);
            Ok(())
        }
    }
}

fn apply(tag: &mut Tag, edit: &Edit) -> Result<(), Error> {
    match edit.track {
        Change::Keep => {}
        Change::Set(n) => tag.set_track(n),
        Change::Clear => tag.remove_track(),
    }
    match edit.disc {
        Change::Keep => {}
        Change::Set(n) => tag.set_disk(n),
        Change::Clear => tag.remove_disk(),
    }
    change_number(tag, &BPM, &edit.bpm)?;
    change_text(tag, &TITLE, &edit.title)?;
    change_text(tag, &ARTIST, &edit.artist)?;
    change_text(tag, &ALBUM, &edit.album)?;
    change_text(tag, &ALBUM_ARTIST, &edit.album_artist)?;
    change_text(tag, &YEAR, &edit.year)?;
    change_text(tag, &GENRE, &edit.genre)?;
    change_text(tag, &COMMENT, &edit.comment)?;
    change_text(tag, &COMPOSER, &edit.composer)?;
    change_text(tag, &PUBLISHER, &edit.publisher)?;
    change_text(tag, &LYRICS, &edit.lyrics)?;
    match &edit.cover {
        CoverChange::Keep => {}
        CoverChange::Remove => {
            while tag.picture_count() > 0 {
                tag.remove_picture(0);
            }
        }
        CoverChange::Replace(bytes) => {
            let mime = if bytes.starts_with(&[0xFF, 0xD8]) {
                MimeType::Jpeg
            } else if bytes.starts_with(b"\x89PNG") {
                MimeType::Png
            } else {
                return Err(Error::Cover("not a JPEG or a PNG".into()));
            };
            while tag.picture_count() > 0 {
                tag.remove_picture(0);
            }
            tag.push_picture(
                Picture::unchecked(bytes.clone())
                    .pic_type(PictureType::CoverFront)
                    .mime_type(mime)
                    .build(),
            );
        }
    }
    Ok(())
}

/// The temporary copy's name: beside the original, so the replace is a
/// rename inside one folder, and with its extension, which is how the file's
/// format is told.
fn temp_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = match path.extension() {
        Some(extension) => format!(".{stem}{TEMP_MARK}.{}", extension.to_string_lossy()),
        None => format!(".{stem}{TEMP_MARK}"),
    };
    path.with_file_name(name)
}

/// Write `edit` into the file at `temp`. MP3 gets ID3v2.3: the widest
/// support (Windows Explorer, car stereos, old players).
fn edit_copy(temp: &Path, edit: &Edit) -> Result<(), Error> {
    let mut file = lofty::read_from_path(temp).map_err(unsupported)?;
    if file.primary_tag().is_none() {
        let tag_type = file.primary_tag_type();
        file.insert_tag(Tag::new(tag_type));
    }
    let tag = file
        .primary_tag_mut()
        .ok_or_else(|| unsupported("the format has no tags"))?;
    apply(tag, edit)?;
    let options = WriteOptions::new().use_id3v23(true);
    file.save_to_path(temp, options).map_err(unsupported)
}

/// What a failed rename over the original means: a file that is open (a
/// sharing violation, or access denied while the player holds it) is `Busy`.
fn replace_error(error: std::io::Error) -> Error {
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    let sharing = matches!(
        error.raw_os_error(),
        Some(SHARING_VIOLATION | LOCK_VIOLATION)
    ) && cfg!(windows);
    if sharing || error.kind() == std::io::ErrorKind::PermissionDenied {
        Error::Busy
    } else {
        Error::Io(error)
    }
}

/// Write `edit` to the file at `path` through a temporary copy that replaces
/// it when complete; the copy is deleted on any failure, so the original is
/// never left damaged.
pub fn write(path: &Path, edit: &Edit) -> Result<(), Error> {
    let temp = temp_path(path);
    std::fs::copy(path, &temp)?;
    let result =
        edit_copy(&temp, edit).and_then(|()| std::fs::rename(&temp, path).map_err(replace_error));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// The function that writes one file: [`write`], or another in a test.
pub type Writer = fn(&Path, &Edit) -> Result<(), Error>;

/// Write `edit` to every file with `writer`, each on its own: a file that
/// fails doesn't stop the others. The fields the edit keeps stay as each
/// file has them.
pub fn write_many(paths: &[PathBuf], edit: &Edit, writer: Writer) -> Vec<Result<(), Error>> {
    paths.iter().map(|path| writer(path, edit)).collect()
}

/// A picture ready to store (spec 6.1, BS45): a JPEG, scaled down to fit
/// 1000 x 1000 and never up, from a JPEG or a PNG.
pub fn normalize_cover(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    jpeg_within(bytes, COVER_SIDE)
}

/// A cover small enough for a list of many.
pub fn small_cover(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    jpeg_within(bytes, SMALL_SIDE)
}

fn jpeg_within(bytes: &[u8], side: u32) -> Result<Vec<u8>, Error> {
    use image::codecs::jpeg::JpegEncoder;
    use image::imageops::FilterType;
    let cover = |why: image::ImageError| Error::Cover(why.to_string());
    let mut picture = image::load_from_memory(bytes).map_err(cover)?;
    if picture.width() > side || picture.height() > side {
        picture = picture.resize(side, side, FilterType::Lanczos3);
    }
    // JPEG has no transparency.
    let picture = picture.to_rgb8();
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, COVER_QUALITY)
        .encode_image(&picture)
        .map_err(cover)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::fixtures;
    use crate::media::TrackMeta;

    /// A copy of a freshly encoded file, for a test to change.
    struct Copy(PathBuf);

    impl Copy {
        fn of(name: &str, codec: &[&str]) -> Copy {
            let mut args = fixtures::tone(44_100, 1.);
            args.extend(codec.iter().map(|part| part.to_string()));
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let made = fixtures::make(name, &args);
            let own = std::env::temp_dir().join(format!(
                "bitstream-tags-{}-{}-{name}",
                std::process::id(),
                next_number()
            ));
            std::fs::copy(made, &own).unwrap();
            Copy(own)
        }
    }

    impl Drop for Copy {
        fn drop(&mut self) {
            let mut readable = std::fs::metadata(&self.0).map(|m| m.permissions());
            if let Ok(permissions) = &mut readable {
                #[allow(
                    clippy::permissions_set_readonly_false,
                    reason = "Windows only has the read-only flag; a test file is deleted"
                )]
                permissions.set_readonly(false);
                let _ = std::fs::set_permissions(&self.0, permissions.clone());
            }
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn next_number() -> u32 {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    /// One file of every format the editor writes.
    fn every_format() -> Vec<(&'static str, Copy)> {
        vec![
            (
                "mp3",
                Copy::of("tags.mp3", &["-c:a", "libmp3lame", "-b:a", "128k"]),
            ),
            ("flac", Copy::of("tags.flac", &["-c:a", "flac"])),
            ("m4a", Copy::of("tags.m4a", &["-c:a", "aac"])),
            ("ogg", Copy::of("tags.ogg", &["-c:a", "libvorbis"])),
            ("opus", Copy::of("tags.opus", &["-c:a", "libopus"])),
        ]
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let picture = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn set(value: &str) -> Change<String> {
        Change::Set(value.to_string())
    }

    fn everything(cover: Vec<u8>) -> Edit {
        Edit {
            track: Change::Set(7),
            disc: Change::Set(2),
            bpm: Change::Set(128),
            title: set("Obijmy"),
            artist: set("Okean Elzy"),
            album: set("Gloria"),
            album_artist: set("Okean Elzy Band"),
            year: set("2005"),
            genre: set("Rock"),
            comment: set("Live in Kyiv"),
            composer: set("Svyatoslav Vakarchuk"),
            publisher: set("Moon Records"),
            lyrics: set("First line\nSecond line"),
            cover: CoverChange::Replace(cover),
        }
    }

    #[test]
    fn every_field_set_reads_back_in_every_format() {
        let cover = normalize_cover(&png(64, 64)).unwrap();
        for (format, file) in every_format() {
            write(&file.0, &everything(cover.clone())).unwrap_or_else(|e| panic!("{format}: {e}"));
            let back = read(&file.0).unwrap();
            let expected = Fields {
                track: Some(7),
                disc: Some(2),
                bpm: Some(128),
                title: Some("Obijmy".into()),
                artist: Some("Okean Elzy".into()),
                album: Some("Gloria".into()),
                album_artist: Some("Okean Elzy Band".into()),
                year: Some("2005".into()),
                genre: Some("Rock".into()),
                comment: Some("Live in Kyiv".into()),
                composer: Some("Svyatoslav Vakarchuk".into()),
                publisher: Some("Moon Records".into()),
                lyrics: Some("First line\nSecond line".into()),
                cover: Some(Cover {
                    data: cover.clone(),
                    mime: "image/jpeg".into(),
                }),
            };
            assert_eq!(back, expected, "{format}");
            if format == "mp3" {
                let head = std::fs::read(&file.0).unwrap();
                assert_eq!(&head[..4], b"ID3\x03", "ID3v2.3 for the widest support");
            }
            // The player's own reader sees the same tags.
            let meta = crate::media::read(&file.0);
            assert_eq!(meta.title.as_deref(), Some("Obijmy"), "{format}");
            assert_eq!(meta.track, Some(7), "{format}");
        }
    }

    #[test]
    fn keep_set_and_clear_each_do_their_own_thing() {
        let cover = normalize_cover(&png(32, 32)).unwrap();
        for (format, file) in every_format() {
            write(&file.0, &everything(cover.clone())).unwrap();
            let edit = Edit {
                title: Change::Clear,
                artist: set("Kalyna Drift"),
                track: Change::Clear,
                disc: Change::Set(3),
                bpm: Change::Clear,
                lyrics: Change::Clear,
                comment: set(""),
                ..Edit::default()
            };
            write(&file.0, &edit).unwrap();
            let back = read(&file.0).unwrap();
            assert_eq!(back.title, None, "{format}: cleared");
            assert_eq!(
                back.artist.as_deref(),
                Some("Kalyna Drift"),
                "{format}: set"
            );
            assert_eq!(back.track, None, "{format}: cleared number");
            assert_eq!(back.disc, Some(3), "{format}: set number");
            assert_eq!(back.bpm, None, "{format}: cleared BPM");
            assert_eq!(back.lyrics, None, "{format}: cleared lyrics");
            assert_eq!(back.comment, None, "{format}: an empty value clears");
            assert_eq!(back.album.as_deref(), Some("Gloria"), "{format}: kept");
            assert_eq!(back.year.as_deref(), Some("2005"), "{format}: kept");
            assert_eq!(
                back.publisher.as_deref(),
                Some("Moon Records"),
                "{format}: kept"
            );
            assert_eq!(
                back.cover.map(|c| c.data),
                Some(cover.clone()),
                "{format}: kept"
            );
        }
    }

    #[test]
    fn the_cover_is_replaced_and_removed() {
        let first = normalize_cover(&png(40, 40)).unwrap();
        let second = normalize_cover(&png(50, 30)).unwrap();
        for (format, file) in every_format() {
            let with = |cover| Edit {
                cover,
                ..Edit::default()
            };
            write(&file.0, &with(CoverChange::Replace(first.clone()))).unwrap();
            assert_eq!(
                read(&file.0).unwrap().cover.unwrap().data,
                first,
                "{format}"
            );
            write(&file.0, &with(CoverChange::Replace(second.clone()))).unwrap();
            assert_eq!(
                read(&file.0).unwrap().cover.unwrap().data,
                second,
                "{format}: replaced"
            );
            write(&file.0, &with(CoverChange::Keep)).unwrap();
            assert!(read(&file.0).unwrap().cover.is_some(), "{format}: kept");
            write(&file.0, &with(CoverChange::Remove)).unwrap();
            assert_eq!(read(&file.0).unwrap().cover, None, "{format}: removed");
        }
        let (_, any) = every_format().remove(0);
        let wrong = Edit {
            cover: CoverChange::Replace(b"not a picture".to_vec()),
            ..Edit::default()
        };
        assert!(matches!(write(&any.0, &wrong), Err(Error::Cover(_))));
    }

    #[test]
    fn one_edit_goes_to_several_files_and_keeps_what_it_does_not_name() {
        let first = Copy::of("many-a.flac", &["-c:a", "flac"]);
        let second = Copy::of("many-b.mp3", &["-c:a", "libmp3lame", "-b:a", "128k"]);
        for (file, album) in [(&first, "Gloria"), (&second, "Pidzemelly")] {
            let setup = Edit {
                album: set(album),
                title: set(album),
                ..Edit::default()
            };
            write(&file.0, &setup).unwrap();
        }
        let edit = Edit {
            genre: set("Rock"),
            year: set("2001"),
            ..Edit::default()
        };
        let paths = [first.0.clone(), second.0.clone()];
        assert!(write_many(&paths, &edit, write).iter().all(Result::is_ok));
        for (file, album) in [(&first, "Gloria"), (&second, "Pidzemelly")] {
            let back = read(&file.0).unwrap();
            assert_eq!(back.genre.as_deref(), Some("Rock"));
            assert_eq!(back.year.as_deref(), Some("2001"));
            assert_eq!(back.album.as_deref(), Some(album), "kept");
            assert_eq!(back.title.as_deref(), Some(album), "kept");
        }
        // One that fails doesn't stop the rest.
        let missing = std::env::temp_dir().join("bitstream-tags-no-such-file.flac");
        let results = write_many(&[missing, first.0.clone()], &edit, write);
        assert!(results[0].is_err() && results[1].is_ok());
    }

    /// A failed write leaves no temporary copy of `file` behind.
    fn strays(file: &Path) -> Vec<PathBuf> {
        Some(temp_path(file))
            .filter(|temp| temp.exists())
            .into_iter()
            .collect()
    }

    #[test]
    fn a_file_that_is_not_audio_is_left_as_it_was() {
        let bad = Copy::of("tags.mp3", &["-c:a", "libmp3lame"]);
        std::fs::write(&bad.0, b"this is not an mp3 at all").unwrap();
        let before = std::fs::read(&bad.0).unwrap();
        let edit = Edit {
            title: set("Nothing"),
            ..Edit::default()
        };
        assert!(write(&bad.0, &edit).is_err());
        assert_eq!(std::fs::read(&bad.0).unwrap(), before);
        assert!(strays(&bad.0).is_empty());
    }

    #[test]
    fn a_failed_write_leaves_the_original_byte_for_byte() {
        let file = Copy::of("tags.flac", &["-c:a", "flac"]);
        let before = std::fs::read(&file.0).unwrap();
        let mut permissions = std::fs::metadata(&file.0).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file.0, permissions).unwrap();
        let edit = Edit {
            title: set("Cannot be written"),
            ..Edit::default()
        };
        // A read-only file: the copy is read-only too, and no tag goes in.
        if cfg!(windows) {
            assert!(write(&file.0, &edit).is_err());
        }
        assert_eq!(std::fs::read(&file.0).unwrap(), before);
        assert!(strays(&file.0).is_empty());
    }

    #[test]
    fn a_failed_replace_is_busy_and_cleans_up() {
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(matches!(replace_error(denied), Error::Busy));
        let other = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert!(matches!(replace_error(other), Error::Io(_)));
        #[cfg(windows)]
        assert!(matches!(
            replace_error(std::io::Error::from_raw_os_error(32)),
            Error::Busy
        ));
    }

    /// The player holds the file it plays open for reading: the finished copy
    /// can't take its place until the track is let go.
    #[cfg(windows)]
    #[test]
    fn a_file_held_open_is_busy_and_stays_as_it_was() {
        use std::os::windows::fs::OpenOptionsExt;
        let file = Copy::of("tags.flac", &["-c:a", "flac"]);
        let before = std::fs::read(&file.0).unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&file.0)
            .unwrap();
        let edit = Edit {
            title: set("While playing"),
            ..Edit::default()
        };
        assert!(matches!(write(&file.0, &edit), Err(Error::Busy)));
        assert!(strays(&file.0).is_empty());
        drop(held);
        assert_eq!(std::fs::read(&file.0).unwrap(), before);
        write(&file.0, &edit).unwrap();
        assert_eq!(
            read(&file.0).unwrap().title.as_deref(),
            Some("While playing")
        );
    }

    #[test]
    fn a_large_picture_becomes_a_jpeg_that_fits_1000_by_1000() {
        let jpeg = normalize_cover(&png(2400, 1200)).unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8]), "a JPEG");
        let picture = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((picture.width(), picture.height()), (1000, 500));
        let tall = image::load_from_memory(&normalize_cover(&png(500, 1500)).unwrap()).unwrap();
        assert_eq!((tall.width(), tall.height()), (333, 1000));
    }

    #[test]
    fn a_small_picture_keeps_its_size_and_a_jpeg_goes_in_as_a_jpeg() {
        let jpeg = normalize_cover(&png(300, 200)).unwrap();
        let picture = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((picture.width(), picture.height()), (300, 200));
        let again = image::load_from_memory(&normalize_cover(&jpeg).unwrap()).unwrap();
        assert_eq!((again.width(), again.height()), (300, 200));
        assert!(matches!(normalize_cover(b"nope"), Err(Error::Cover(_))));
    }

    #[test]
    fn stations_and_cue_tracks_are_refused() {
        let file = Entry::new(
            Location::File(PathBuf::from("D:/Music/a.flac")),
            TrackMeta::default(),
        );
        assert_eq!(editable(&file).unwrap(), Path::new("D:/Music/a.flac"));
        let station = Entry::new(
            Location::Url("http://radio.example.com/jazz".into()),
            TrackMeta::default(),
        );
        assert!(matches!(editable(&station), Err(Error::Station)));
        let mut cue = Entry::new(
            Location::File(PathBuf::from("D:/Music/CDImage.flac")),
            TrackMeta::default(),
        );
        cue.span = Some(crate::playlist::Span {
            start: 0.,
            end: None,
            number: 2,
        });
        assert!(matches!(editable(&cue), Err(Error::SharedFile)));
    }
}
