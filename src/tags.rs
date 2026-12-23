//! Reading and writing the tags a file carries, for the tag editor (spec
//! 6.1, BS44, BS45): track and disc numbers, BPM, title, artist, album,
//! album artist, year, genre, comment, composer, publisher, lyrics and the
//! front cover. Each field maps to the frame or key its format uses (ID3v2
//! in MP3, Vorbis comments in FLAC, Ogg and Opus, atoms in M4A, APE items)
//! through `lofty`.
//!
//! A file is never written in place: the tags go into a copy in the same
//! folder, which replaces the original only when it is complete, on the disk
//! and read back with every value in it, so a failure leaves the original as
//! it was.

use crate::playlist::scan::TEMP_MARK;
use crate::playlist::{Entry, Location};
use lofty::config::WriteOptions;
use lofty::file::TaggedFile;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::*;
use lofty::tag::{ItemKey, Tag};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// The longest side of a stored cover, in pixels (BS45).
const COVER_SIDE: u32 = 1000;
/// The largest picture, in pixels a side and in bytes of its file, taken as a
/// cover: past it, decoding would take memory the player shouldn't ask for.
const PICTURE_SIDE: u32 = 8000;
const PICTURE_BYTES: u64 = 50 * 1024 * 1024;
/// The longest file name, in bytes, that both systems take.
const NAME_BYTES: usize = 255;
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
    /// The player holds the file (it is the track it plays), so the edit
    /// waits until it lets go.
    Busy,
    /// Another program holds the file, so the finished copy can't replace it.
    InUse,
    /// The file is marked read-only (or locked in Finder).
    ReadOnly,
    /// The file's tags can't hold a value as given: what was asked and what
    /// they would have kept.
    Unfit {
        field: &'static str,
        asked: String,
        kept: Option<String>,
    },
    /// A value the edit keeps would not survive the write.
    Lost(&'static str),
    /// The cover being replaced couldn't be set aside first.
    OldCover(std::io::Error),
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
            Error::InUse => f.write_str(
                "the file is in use by another program: close it there, then save again",
            ),
            Error::ReadOnly => f.write_str(
                "the file is read-only: allow writing in its properties, then save again",
            ),
            Error::Unfit { field, asked, kept } => {
                // A long text would bury the message.
                let short = |value: &str| value.chars().count() <= 40 && !value.contains('\n');
                write!(f, "the tags of this file can't hold {field}")?;
                if short(asked) {
                    write!(f, " \"{asked}\"")?;
                } else {
                    f.write_str(" as typed")?;
                }
                if let Some(kept) = kept.as_deref().filter(|kept| short(kept)) {
                    write!(f, " (they would keep \"{kept}\")")?;
                }
                f.write_str(", so nothing was written")
            }
            Error::Lost(field) => write!(
                f,
                "saving would lose the {field} the file has: change or clear it, then save again"
            ),
            Error::OldCover(e) => write!(
                f,
                "the old cover couldn't be kept, so the file was not written: {e}"
            ),
            Error::Unsupported(why) => write!(f, "can't edit the tags of this file: {why}"),
            Error::Cover(why) => write!(f, "can't use this picture: {why}"),
            Error::Io(e) => write!(f, "can't write the file: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// The notice about the file called `name`.
    pub fn line(&self, name: &str) -> String {
        match self {
            Error::InUse => {
                format!("{name} is in use by another program: close it there, then save again")
            }
            Error::ReadOnly => {
                format!("{name} is read-only: allow writing in its properties, then save again")
            }
            _ => format!("Couldn't save {name}: {self}"),
        }
    }
}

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
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
    Ok(fields_of(&open(path)?))
}

/// The file's tags as the editor sees them.
pub(crate) fn open(path: &Path) -> Result<TaggedFile, Error> {
    let mut file = lofty::read_from_path(path).map_err(unsupported)?;
    crate::media::lift_ape_pictures(&mut file);
    Ok(file)
}

/// The fields of the tag the editor shows: the format's own, else the first
/// the file has.
pub(crate) fn fields_of(file: &TaggedFile) -> Fields {
    let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) else {
        return Fields::default();
    };
    Fields {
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
        cover: cover_of(file),
    }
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
    // A tag refuses a key its format has no place for.
    if keys
        .iter()
        .any(|&key| tag.insert_text(key, value.to_string()))
    {
        Ok(())
    } else {
        let tag_type = tag.tag_type();
        Err(unsupported(format!("{tag_type:?} tags have no such field")))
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

/// Put `edit` into `tag`. The tag the editor shows (`main`) must take every
/// value; another tag of the file is kept in step with what it can hold, so
/// a program that reads it first doesn't show the old values.
fn apply(tag: &mut Tag, edit: &Edit, old_cover: Option<&[u8]>, main: bool) -> Result<(), Error> {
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
    let mut outcomes = vec![change_number(tag, &BPM, &edit.bpm)];
    for (keys, change) in [
        (&TITLE[..], &edit.title),
        (&ARTIST[..], &edit.artist),
        (&ALBUM[..], &edit.album),
        (&ALBUM_ARTIST[..], &edit.album_artist),
        (&YEAR[..], &edit.year),
        (&GENRE[..], &edit.genre),
        (&COMMENT[..], &edit.comment),
        (&COMPOSER[..], &edit.composer),
        (&PUBLISHER[..], &edit.publisher),
        (&LYRICS[..], &edit.lyrics),
    ] {
        outcomes.push(change_text(tag, keys, change));
    }
    if main {
        outcomes.into_iter().collect::<Result<(), Error>>()?;
    }
    change_cover(tag, &edit.cover, old_cover, main)
}

/// Replace or remove the front cover and leave the other pictures: the back
/// of the sleeve, the artist, the booklet.
fn change_cover(
    tag: &mut Tag,
    change: &CoverChange,
    old_cover: Option<&[u8]>,
    main: bool,
) -> Result<(), Error> {
    let new = match change {
        CoverChange::Keep => return Ok(()),
        CoverChange::Remove => None,
        CoverChange::Replace(bytes) => {
            let mime = if bytes.starts_with(&[0xFF, 0xD8]) {
                MimeType::Jpeg
            } else if bytes.starts_with(b"\x89PNG") {
                MimeType::Png
            } else {
                return Err(Error::Cover("not a JPEG or a PNG".into()));
            };
            Some(
                Picture::unchecked(bytes.clone())
                    .pic_type(PictureType::CoverFront)
                    .mime_type(mime)
                    .build(),
            )
        }
    };
    let is_cover = |picture: &Picture| {
        picture.pic_type() == PictureType::CoverFront || Some(picture.data()) == old_cover
    };
    let held = tag.pictures().iter().any(is_cover);
    let others: Vec<Picture> = tag
        .pictures()
        .iter()
        .filter(|picture| !is_cover(picture))
        .cloned()
        .collect();
    while tag.picture_count() > 0 {
        tag.remove_picture(0);
    }
    // First: MP4 has no picture types, so the first one is the cover there.
    if let Some(new) = new.filter(|_| main || held) {
        tag.push_picture(new);
    }
    for picture in others {
        tag.push_picture(picture);
    }
    Ok(())
}

/// Fill a tag that is new with what the tag the editor showed says, so the
/// values it doesn't edit stay in sight.
fn seed(tag: &mut Tag, shown: &Tag) -> Result<(), Error> {
    for item in shown.items() {
        tag.push(item.clone());
    }
    for picture in shown.pictures() {
        tag.push_picture(picture.clone());
    }
    // A format may name a field by another key than the new tag does.
    for keys in [
        &TITLE[..],
        &ARTIST,
        &ALBUM,
        &ALBUM_ARTIST,
        &YEAR,
        &GENRE,
        &COMMENT,
        &COMPOSER,
        &PUBLISHER,
        &LYRICS,
        &BPM,
    ] {
        if text(tag, keys).is_none()
            && let Some(value) = text(shown, keys)
        {
            set_text(tag, keys, &value)?;
        }
    }
    if tag.track().is_none()
        && let Some(n) = shown.track()
    {
        tag.set_track(n);
    }
    if tag.disk().is_none()
        && let Some(n) = shown.disk()
    {
        tag.set_disk(n);
    }
    Ok(())
}

/// Whether the file, read back, holds what the edit set and still has what
/// it keeps. A format can drop a value without an error: ID3v2.3 does with a
/// year it can't read as a date.
fn check_written(before: &Fields, edit: &Edit, after: &Fields) -> Result<(), Error> {
    let number = |n: Option<u32>| n.map(|n| n.to_string());
    // A track or disc 0 says nothing, and some formats don't store it.
    let had = |n: Option<u32>| number(n.filter(|&n| n > 0));
    let asked = |change: &Change<u32>| match change {
        Change::Keep => Change::Keep,
        Change::Set(n) => Change::Set(n.to_string()),
        Change::Clear => Change::Clear,
    };
    let fields = [
        (
            "Track",
            had(before.track),
            asked(&edit.track),
            number(after.track),
        ),
        (
            "Disc",
            had(before.disc),
            asked(&edit.disc),
            number(after.disc),
        ),
        ("BPM", had(before.bpm), asked(&edit.bpm), number(after.bpm)),
        (
            "Title",
            before.title.clone(),
            edit.title.clone(),
            after.title.clone(),
        ),
        (
            "Artist",
            before.artist.clone(),
            edit.artist.clone(),
            after.artist.clone(),
        ),
        (
            "Album",
            before.album.clone(),
            edit.album.clone(),
            after.album.clone(),
        ),
        (
            "Album artist",
            before.album_artist.clone(),
            edit.album_artist.clone(),
            after.album_artist.clone(),
        ),
        (
            "Year",
            before.year.clone(),
            edit.year.clone(),
            after.year.clone(),
        ),
        (
            "Genre",
            before.genre.clone(),
            edit.genre.clone(),
            after.genre.clone(),
        ),
        (
            "Comment",
            before.comment.clone(),
            edit.comment.clone(),
            after.comment.clone(),
        ),
        (
            "Composer",
            before.composer.clone(),
            edit.composer.clone(),
            after.composer.clone(),
        ),
        (
            "Publisher",
            before.publisher.clone(),
            edit.publisher.clone(),
            after.publisher.clone(),
        ),
        (
            "Lyrics",
            before.lyrics.clone(),
            edit.lyrics.clone(),
            after.lyrics.clone(),
        ),
    ];
    for (field, had, change, has) in fields {
        match change {
            Change::Set(value) if !value.is_empty() && has.as_ref() != Some(&value) => {
                return Err(Error::Unfit {
                    field,
                    asked: value,
                    kept: has,
                });
            }
            Change::Keep if had.is_some() && has.is_none() => return Err(Error::Lost(field)),
            _ => {}
        }
    }
    let data = |fields: &Fields| fields.cover.as_ref().map(|cover| cover.data.clone());
    let (old, new) = (data(before), data(after));
    let cover_fits = match &edit.cover {
        CoverChange::Keep => old.is_none() || new.is_some(),
        CoverChange::Replace(bytes) => new.as_ref() == Some(bytes),
        CoverChange::Remove => old.is_none() || new != old,
    };
    if cover_fits {
        Ok(())
    } else {
        Err(Error::Cover(
            "the tags of this file can't take this cover change".into(),
        ))
    }
}

/// The temporary copy's name: beside the original, so the replace is a
/// rename inside one folder, and with its extension, which is how the file's
/// format is told. This is what every copy of one file starts and ends with.
fn temp_affixes(target: &Path, extension: Option<&std::ffi::OsStr>) -> (String, String) {
    let stem = target.file_stem().unwrap_or_default().to_string_lossy();
    let end = extension
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    // Room for the dots, the mark, the process id, the counter and the end.
    let room = NAME_BYTES.saturating_sub(1 + TEMP_MARK.len() + 1 + 10 + 1 + 20 + end.len());
    let mut cut = stem.len().min(room);
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    (format!(".{}{TEMP_MARK}", &stem[..cut]), end)
}

/// A name no other write uses.
fn temp_path(target: &Path, extension: Option<&std::ffi::OsStr>) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (start, end) = temp_affixes(target, extension);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!("{start}-{}-{number}{end}", std::process::id()))
}

/// Delete the copies of this file a crash or a power cut left behind. Only
/// one write runs at a time, so none of them is in use.
fn remove_leftovers(target: &Path, extension: Option<&std::ffi::OsStr>) {
    let (start, end) = temp_affixes(target, extension);
    let Some(Ok(folder)) = target.parent().map(std::fs::read_dir) else {
        return;
    };
    for entry in folder.flatten() {
        let name = entry.file_name();
        let left = name.to_str().is_some_and(|name| {
            name.strip_prefix(&start)
                .is_some_and(|rest| rest.starts_with(['-', '.']) && rest.ends_with(&end))
        });
        if left && let Err(e) = std::fs::remove_file(entry.path()) {
            log::warn!("cannot remove {}: {e}", entry.path().display());
        }
    }
}

/// Write `edit` into the file at `temp` and read it back. MP3 gets ID3v2.3:
/// the widest support (Windows Explorer, car stereos, old players).
fn edit_copy(temp: &Path, edit: &Edit) -> Result<(), Error> {
    let mut file = open(temp)?;
    let before = fields_of(&file);
    let main = file.primary_tag_type();
    if file.primary_tag().is_none() {
        let mut tag = Tag::new(main);
        if let Some(shown) = file.first_tag() {
            seed(&mut tag, shown)?;
        }
        file.insert_tag(tag);
    }
    let old_cover = before.cover.as_ref().map(|cover| cover.data.as_slice());
    let others: Vec<_> = file
        .tags()
        .iter()
        .map(Tag::tag_type)
        .filter(|&tag_type| tag_type != main && file.tag_support(tag_type).is_writable())
        .collect();
    let tag = file
        .primary_tag_mut()
        .ok_or_else(|| unsupported("the format has no tags"))?;
    apply(tag, edit, old_cover, true)?;
    for tag_type in others {
        if let Some(tag) = file.tag_mut(tag_type) {
            apply(tag, edit, old_cover, false)?;
        }
    }
    crate::media::lower_ape_pictures(&mut file);
    let options = WriteOptions::new().use_id3v23(true);
    file.save_to_path(temp, options).map_err(unsupported)?;
    check_written(&before, edit, &read(temp)?)
}

/// Windows refuses to open or replace a file another program holds.
fn is_held(error: &std::io::Error) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    cfg!(windows)
        && matches!(
            error.raw_os_error(),
            Some(SHARING_VIOLATION | LOCK_VIOLATION)
        )
}

/// What a failed rename over the original means: a file that is open (a
/// sharing violation, or access denied while a program holds it) is in use.
fn replace_error(error: std::io::Error) -> Error {
    if is_held(&error) || error.kind() == std::io::ErrorKind::PermissionDenied {
        Error::InUse
    } else {
        Error::Io(error)
    }
}

/// Whether the file is marked as not to be changed.
fn is_read_only(metadata: &std::fs::Metadata) -> bool {
    // Finder's "Locked" is a file flag, not a permission, and a copy takes it
    // along: the copy could be neither written nor deleted.
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        if metadata.st_flags() & (libc::UF_IMMUTABLE | libc::SF_IMMUTABLE) != 0 {
            return true;
        }
    }
    metadata.permissions().readonly()
}

/// Write `edit` to the file at `path` through a temporary copy that replaces
/// it when complete; the copy is deleted on any failure, so the original is
/// never left damaged.
pub fn write(path: &Path, edit: &Edit) -> Result<(), Error> {
    // One write at a time: two on one file would undo each other.
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    // The file a link names, so the link stays a link.
    let target = std::fs::canonicalize(path)?;
    if is_read_only(&std::fs::metadata(&target)?) {
        return Err(Error::ReadOnly);
    }
    let extension = path.extension();
    remove_leftovers(&target, extension);
    let temp = temp_path(&target, extension);
    let result = replace_through(&target, &temp, edit);
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn replace_through(target: &Path, temp: &Path, edit: &Edit) -> Result<(), Error> {
    std::fs::copy(target, temp).map_err(|e| {
        if is_held(&e) {
            Error::InUse
        } else {
            Error::Io(e)
        }
    })?;
    edit_copy(temp, edit)?;
    // On the disk before it takes the name, so a power cut can't leave an
    // empty file in place of the original.
    std::fs::File::options()
        .write(true)
        .open(temp)?
        .sync_all()?;
    std::fs::rename(temp, target).map_err(replace_error)?;
    // The new name is in the folder's own data. A failure here doesn't undo
    // the write, and some file systems can't sync a folder.
    #[cfg(unix)]
    if let Some(Ok(folder)) = target.parent().map(std::fs::File::open) {
        let _ = folder.sync_all();
    }
    Ok(())
}

/// The function that writes one file: [`write`], or another in a test.
pub type Writer = fn(&Path, &Edit) -> Result<(), Error>;

/// Write `edit` to every file with `writer`, each on its own: a file that
/// fails doesn't stop the others. The fields the edit keeps stay as each
/// file has them.
pub fn write_many(paths: &[PathBuf], edit: &Edit, writer: Writer) -> Vec<Result<(), Error>> {
    paths.iter().map(|path| writer(path, edit)).collect()
}

/// A cover from a picture file, ready to store; why not, in a line.
pub fn cover_from(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let unread = |e: std::io::Error| format!("Couldn't read {}: {e}", path.display());
    let mut bytes = Vec::new();
    // Bounded while reading: a path may name something with no length.
    std::fs::File::open(path)
        .map_err(unread)?
        .take(PICTURE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unread)?;
    if bytes.len() as u64 > PICTURE_BYTES {
        let why = format!("it is larger than {} MB", PICTURE_BYTES / (1024 * 1024));
        return Err(Error::Cover(why).to_string());
    }
    normalize_cover(&bytes).map_err(|e| e.to_string())
}

/// A picture ready to store (spec 6.1, BS45): an upright JPEG, scaled down to
/// fit 1000 x 1000 and never up, from a JPEG or a PNG.
pub fn normalize_cover(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    jpeg_within(bytes, COVER_SIDE)
}

/// A cover small enough for a list of many.
pub fn small_cover(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    jpeg_within(bytes, SMALL_SIDE)
}

/// The picture the bytes hold, turned the way its EXIF data says (a phone
/// stores a photo sideways and notes how to turn it).
pub(crate) fn decode_upright(bytes: &[u8]) -> Result<image::DynamicImage, image::ImageError> {
    use image::ImageDecoder as _;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(PICTURE_SIDE);
    limits.max_image_height = Some(PICTURE_SIDE);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut picture = image::DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// JPEG has no transparency: what shows through is white, the paper a sleeve
/// is printed on, not whatever color the clear pixels happen to carry.
fn on_white(picture: image::DynamicImage) -> image::RgbImage {
    if !picture.color().has_alpha() {
        return picture.to_rgb8();
    }
    let layered = picture.to_rgba8();
    image::RgbImage::from_fn(layered.width(), layered.height(), |x, y| {
        let [r, g, b, alpha] = layered.get_pixel(x, y).0;
        let alpha = u16::from(alpha);
        let over = |color: u8| ((u16::from(color) * alpha + 255 * (255 - alpha)) / 255) as u8;
        image::Rgb([over(r), over(g), over(b)])
    })
}

fn jpeg_within(bytes: &[u8], side: u32) -> Result<Vec<u8>, Error> {
    use image::codecs::jpeg::JpegEncoder;
    use image::imageops::FilterType;
    let cover = |why: image::ImageError| match why {
        image::ImageError::Limits(_) => Error::Cover(format!(
            "it is larger than {PICTURE_SIDE} x {PICTURE_SIDE} pixels"
        )),
        why => Error::Cover(why.to_string()),
    };
    let mut picture = decode_upright(bytes).map_err(cover)?;
    if picture.width() > side || picture.height() > side {
        picture = picture.resize(side, side, FilterType::Lanczos3);
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, COVER_QUALITY)
        .encode_image(&on_white(picture))
        .map_err(cover)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::fixtures;
    use crate::media::TrackMeta;
    use lofty::ape::{ApeItem, ApeTag};
    use lofty::tag::{ItemValue, TagType};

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
        let target = std::fs::canonicalize(file).unwrap();
        let (start, _) = temp_affixes(&target, target.extension());
        std::fs::read_dir(target.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&start))
            .map(|entry| entry.path())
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
    fn a_refused_replace_says_the_file_is_in_use() {
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(matches!(replace_error(denied), Error::InUse));
        let other = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert!(matches!(replace_error(other), Error::Io(_)));
        #[cfg(windows)]
        assert!(matches!(
            replace_error(std::io::Error::from_raw_os_error(32)),
            Error::InUse
        ));
        assert_eq!(
            Error::InUse.line("a.mp3"),
            "a.mp3 is in use by another program: close it there, then save again"
        );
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
        assert!(matches!(write(&file.0, &edit), Err(Error::InUse)));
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

    fn only_title(title: &str) -> Edit {
        Edit {
            title: set(title),
            ..Edit::default()
        }
    }

    /// An MP3 with no ID3v2 tag: title, artist and album in the tag `kind`
    /// alone.
    fn mp3_tagged_only_in(name: &str, kind: TagType) -> Copy {
        let file = Copy::of(name, &["-c:a", "libmp3lame", "-id3v2_version", "0"]);
        let mut tag = Tag::new(kind);
        tag.insert_text(ItemKey::TrackTitle, "Obijmy".into());
        tag.insert_text(ItemKey::TrackArtist, "Okean Elzy".into());
        tag.insert_text(ItemKey::AlbumTitle, "Gloria".into());
        tag.save_to_path(&file.0, WriteOptions::new()).unwrap();
        file
    }

    fn assert_nothing_lost(file: &Path, what: &str) {
        let genre = Edit {
            genre: set("Rock"),
            ..Edit::default()
        };
        write(file, &genre).unwrap_or_else(|e| panic!("{what}: {e}"));
        let back = read(file).unwrap();
        assert_eq!(back.title.as_deref(), Some("Obijmy"), "{what}");
        assert_eq!(back.artist.as_deref(), Some("Okean Elzy"), "{what}");
        assert_eq!(back.album.as_deref(), Some("Gloria"), "{what}");
        assert_eq!(back.genre.as_deref(), Some("Rock"), "{what}");
        let row = crate::media::read(file);
        assert_eq!(row.title.as_deref(), Some("Obijmy"), "{what}");
    }

    #[test]
    fn tags_that_live_only_in_a_secondary_tag_survive_a_save() {
        for (name, kind) in [
            ("tags-id3v1.mp3", TagType::Id3v1),
            ("tags-ape.mp3", TagType::Ape),
        ] {
            let file = mp3_tagged_only_in(name, kind);
            assert_eq!(read(&file.0).unwrap().title.as_deref(), Some("Obijmy"));
            assert_nothing_lost(&file.0, name);
            // The old tag stays, and says the same as the new one.
            write(&file.0, &only_title("Vidpusty")).unwrap();
            let both = lofty::read_from_path(&file.0).unwrap();
            for kind in [TagType::Id3v2, kind] {
                let title = both.tag(kind).and_then(|tag| text(tag, &TITLE));
                assert_eq!(title.as_deref(), Some("Vidpusty"), "{name}: {kind:?}");
            }
        }
        let wave = Copy::of(
            "tags-info.wav",
            &[
                "-metadata",
                "title=Obijmy",
                "-metadata",
                "artist=Okean Elzy",
                "-metadata",
                "album=Gloria",
            ],
        );
        let before = lofty::read_from_path(&wave.0).unwrap();
        assert!(before.primary_tag().is_none(), "RIFF INFO alone");
        assert_nothing_lost(&wave.0, "wav");
    }

    #[test]
    fn a_year_the_format_would_drop_fails_the_save() {
        let mp3 = Copy::of("tags-year.mp3", &["-c:a", "libmp3lame"]);
        let year = |value: &str| Edit {
            year: set(value),
            ..Edit::default()
        };
        write(&mp3.0, &year("2007")).unwrap();
        let before = std::fs::read(&mp3.0).unwrap();
        for wrong in ["circa 1990", "05.06.2008", "2008-06"] {
            let refused = write(&mp3.0, &year(wrong)).expect_err(wrong);
            let line = refused.line("a.mp3");
            assert!(
                line.starts_with("Couldn't save a.mp3: the tags of this file can't hold Year"),
                "{line}"
            );
        }
        assert_eq!(std::fs::read(&mp3.0).unwrap(), before);
        assert!(strays(&mp3.0).is_empty());
        write(&mp3.0, &year("2008-06-03")).unwrap();
        assert_eq!(read(&mp3.0).unwrap().year.as_deref(), Some("2008-06-03"));
        let flac = Copy::of("tags-year.flac", &["-c:a", "flac"]);
        write(&flac.0, &year("2008-06")).unwrap();
        assert_eq!(read(&flac.0).unwrap().year.as_deref(), Some("2008-06"));
    }

    /// A date ID3v2.3 has no frame for, in an APE tag that is all the file
    /// has: the new ID3v2 tag would hide it.
    #[test]
    fn a_save_that_would_lose_a_value_it_keeps_is_refused() {
        let mp3 = mp3_tagged_only_in("tags-old-year.mp3", TagType::Ape);
        let mut ape = Tag::new(TagType::Ape);
        ape.insert_text(ItemKey::TrackTitle, "Obijmy".into());
        ape.insert_text(ItemKey::RecordingDate, "circa 1990".into());
        ape.save_to_path(&mp3.0, WriteOptions::new()).unwrap();
        assert_eq!(read(&mp3.0).unwrap().year.as_deref(), Some("circa 1990"));
        let before = std::fs::read(&mp3.0).unwrap();
        let refused = write(&mp3.0, &only_title("Vidpusty"));
        assert!(matches!(refused, Err(Error::Lost("Year"))), "{refused:?}");
        assert_eq!(std::fs::read(&mp3.0).unwrap(), before);
        // Cleared, the rest can be saved.
        let edit = Edit {
            year: Change::Clear,
            ..only_title("Vidpusty")
        };
        write(&mp3.0, &edit).unwrap();
        assert_eq!(read(&mp3.0).unwrap().year, None);
    }

    /// lofty lists no pictures for an APE tag on its own.
    #[test]
    fn a_cover_in_a_wavpack_file_is_read_back_and_removed() {
        let file = Copy::of("tags-cover.wv", &["-c:a", "wavpack"]);
        let cover = normalize_cover(&png(24, 24)).unwrap();
        let with = |cover| Edit {
            cover,
            ..Edit::default()
        };
        write(&file.0, &with(CoverChange::Replace(cover.clone()))).unwrap();
        assert_eq!(read(&file.0).unwrap().cover.unwrap().data, cover);
        assert_eq!(crate::media::cover(&file.0), Some(cover));
        write(&file.0, &with(CoverChange::Remove)).unwrap();
        assert_eq!(read(&file.0).unwrap().cover, None);
    }

    /// Every picture the file holds, in every tag, as (type, bytes).
    fn pictures(file: &Path) -> Vec<(TagType, Vec<u8>)> {
        open(file)
            .unwrap()
            .tags()
            .iter()
            .flat_map(|tag| {
                tag.pictures()
                    .iter()
                    .map(|picture| (tag.tag_type(), picture.data().to_vec()))
            })
            .collect()
    }

    fn picture(kind: PictureType, data: Vec<u8>) -> Picture {
        Picture::unchecked(data)
            .pic_type(kind)
            .mime_type(MimeType::Jpeg)
            .build()
    }

    #[test]
    fn replace_and_remove_touch_the_front_cover_alone() {
        let [front, back, new] =
            [20, 30, 40].map(|side| normalize_cover(&png(side, side)).unwrap());
        for (format, file) in every_format() {
            let mut tagged = lofty::read_from_path(&file.0).unwrap();
            let kind = tagged.primary_tag_type();
            if tagged.primary_tag().is_none() {
                tagged.insert_tag(Tag::new(kind));
            }
            let tag = tagged.primary_tag_mut().unwrap();
            tag.push_picture(picture(PictureType::CoverFront, front.clone()));
            tag.push_picture(picture(PictureType::CoverBack, back.clone()));
            tagged.save_to_path(&file.0, WriteOptions::new()).unwrap();
            let held = |file: &Path| -> Vec<Vec<u8>> {
                pictures(file).into_iter().map(|(_, data)| data).collect()
            };
            assert_eq!(held(&file.0).len(), 2, "{format}");
            let with = |cover| Edit {
                cover,
                ..Edit::default()
            };
            write(&file.0, &with(CoverChange::Replace(new.clone()))).unwrap();
            assert_eq!(read(&file.0).unwrap().cover.unwrap().data, new, "{format}");
            let after = held(&file.0);
            assert!(after.len() == 2 && after.contains(&back), "{format}");
            write(&file.0, &with(CoverChange::Remove)).unwrap();
            assert_eq!(held(&file.0), std::slice::from_ref(&back), "{format}");
        }
    }

    #[test]
    fn a_cover_in_a_second_tag_leaves_with_the_one_in_the_first() {
        let [first, second] = [20, 30].map(|side| normalize_cover(&png(side, side)).unwrap());
        let mp3 = Copy::of("tags-two-covers.mp3", &["-c:a", "libmp3lame"]);
        write(
            &mp3.0,
            &Edit {
                cover: CoverChange::Replace(first),
                ..Edit::default()
            },
        )
        .unwrap();
        let mut ape = ApeTag::default();
        let item = ItemValue::Binary(picture(PictureType::CoverFront, second).as_ape_bytes());
        ape.insert(ApeItem::new("Cover Art (Front)".into(), item).unwrap());
        ape.save_to_path(&mp3.0, WriteOptions::new()).unwrap();
        assert_eq!(pictures(&mp3.0).len(), 2);
        let remove = Edit {
            cover: CoverChange::Remove,
            ..Edit::default()
        };
        write(&mp3.0, &remove).unwrap();
        assert_eq!(read(&mp3.0).unwrap().cover, None);
        assert!(pictures(&mp3.0).is_empty());
    }

    #[test]
    fn a_read_only_file_is_named_as_that() {
        let file = Copy::of("tags-locked.flac", &["-c:a", "flac"]);
        let mut permissions = std::fs::metadata(&file.0).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file.0, permissions).unwrap();
        let refused = write(&file.0, &only_title("Obijmy")).expect_err("read-only");
        assert_eq!(
            refused.line("a.flac"),
            "a.flac is read-only: allow writing in its properties, then save again"
        );
    }

    #[test]
    fn a_copy_left_by_a_crash_is_removed_and_is_no_track() {
        let file = Copy::of("tags-leftover.flac", &["-c:a", "flac"]);
        let target = std::fs::canonicalize(&file.0).unwrap();
        let left = temp_path(&target, target.extension());
        std::fs::copy(&file.0, &left).unwrap();
        let (start, end) = temp_affixes(&target, target.extension());
        let old_form = target.with_file_name(format!("{start}{end}"));
        std::fs::copy(&file.0, &old_form).unwrap();
        assert!(crate::playlist::scan::is_temp_copy(&left));
        assert!(!crate::playlist::scan::is_temp_copy(&file.0));
        write(&file.0, &only_title("Obijmy")).unwrap();
        assert!(!left.exists() && !old_form.exists());
    }

    #[test]
    fn every_write_has_a_name_of_its_own_and_long_names_can_be_edited() {
        let path = Path::new("D:/Music/a.flac");
        assert_ne!(
            temp_path(path, path.extension()),
            temp_path(path, path.extension())
        );
        let short = Copy::of("tags-long.flac", &["-c:a", "flac"]);
        // 250 bytes of name, two to a letter: the mark doesn't fit beside it.
        let long = std::env::temp_dir().join(format!(
            "{}{:05}.flac",
            "\u{457}".repeat(120),
            std::process::id() % 100_000
        ));
        std::fs::copy(&short.0, &long).unwrap();
        let temp = temp_path(&long, long.extension());
        assert!(temp.file_name().unwrap().len() <= NAME_BYTES);
        let written = write(&long, &only_title("Obijmy"));
        let title = read(&long).map(|fields| fields.title);
        std::fs::remove_file(&long).unwrap();
        written.unwrap();
        assert_eq!(title.unwrap().as_deref(), Some("Obijmy"));
    }

    #[test]
    fn writes_of_one_file_at_once_do_not_undo_each_other() {
        let file = Copy::of("tags-at-once.flac", &["-c:a", "flac"]);
        let edits = [
            only_title("Obijmy"),
            Edit {
                artist: set("Okean Elzy"),
                ..Edit::default()
            },
            Edit {
                album: set("Gloria"),
                ..Edit::default()
            },
            Edit {
                genre: set("Rock"),
                ..Edit::default()
            },
        ];
        std::thread::scope(|threads| {
            for edit in &edits {
                threads.spawn(|| write(&file.0, edit).unwrap());
            }
        });
        let back = read(&file.0).unwrap();
        assert_eq!(back.title.as_deref(), Some("Obijmy"));
        assert_eq!(back.artist.as_deref(), Some("Okean Elzy"));
        assert_eq!(back.album.as_deref(), Some("Gloria"));
        assert_eq!(back.genre.as_deref(), Some("Rock"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_stays_a_link_to_the_file_that_got_the_tags() {
        let file = Copy::of("tags-linked.flac", &["-c:a", "flac"]);
        let link =
            std::env::temp_dir().join(format!("bitstream-tags-link-{}.flac", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&file.0, &link).unwrap();
        write(&link, &only_title("Obijmy")).unwrap();
        let still_a_link = std::fs::symlink_metadata(&link).unwrap().is_symlink();
        std::fs::remove_file(&link).unwrap();
        assert!(still_a_link);
        assert_eq!(read(&file.0).unwrap().title.as_deref(), Some("Obijmy"));
    }

    /// A JPEG of `width` x `height` whose EXIF data says to turn it by a
    /// quarter clockwise (orientation 6).
    fn turned_jpeg(width: u32, height: u32) -> Vec<u8> {
        let plain = normalize_cover(&png(width, height)).unwrap();
        #[rustfmt::skip]
        let exif: [u8; 36] = [
            0xFF, 0xE1, 0x00, 0x22, b'E', b'x', b'i', b'f', 0, 0,
            b'I', b'I', 42, 0, 8, 0, 0, 0,
            1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0,
            0, 0, 0, 0,
        ];
        [&plain[..2], &exif, &plain[2..]].concat()
    }

    #[test]
    fn a_cover_is_turned_as_its_exif_data_says() {
        let cover = normalize_cover(&turned_jpeg(60, 20)).unwrap();
        let picture = image::load_from_memory(&cover).unwrap();
        assert_eq!((picture.width(), picture.height()), (20, 60));
    }

    #[test]
    fn clear_pixels_become_white() {
        let clear = image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 0]));
        let mut out = std::io::Cursor::new(Vec::new());
        clear.write_to(&mut out, image::ImageFormat::Png).unwrap();
        let cover = normalize_cover(out.get_ref()).unwrap();
        let picture = image::load_from_memory(&cover).unwrap().to_rgb8();
        assert!(
            picture
                .get_pixel(4, 4)
                .0
                .iter()
                .all(|&channel| channel > 250)
        );
    }

    #[test]
    fn a_huge_picture_is_refused_with_why() {
        let refused = normalize_cover(&png(8001, 4)).expect_err("too wide");
        assert_eq!(
            refused.to_string(),
            "can't use this picture: it is larger than 8000 x 8000 pixels"
        );
        let file =
            std::env::temp_dir().join(format!("bitstream-huge-cover-{}.png", std::process::id()));
        std::fs::File::create(&file)
            .unwrap()
            .set_len(PICTURE_BYTES + 1)
            .unwrap();
        let why = cover_from(&file).expect_err("too large a file");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(why, "can't use this picture: it is larger than 50 MB");
        assert!(cover_from(&file).unwrap_err().starts_with("Couldn't read"));
    }
}
