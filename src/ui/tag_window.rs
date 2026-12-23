//! File info and the tag editor (spec 6.1, BS44, BS45): a separate square
//! window under the player's own title strip, built like the Settings
//! window. The tags of the selected tracks are fields to change, the file's
//! own properties stand beside them, selectable. Nothing reaches a file
//! before Save; a file is written through a temporary copy (`tags`).

use super::Player;
use super::app::CloseBar;
use super::confirm;
use super::layout::STRIP_HEIGHT;
use super::picture::{self, Picture};
use super::settings_window::{fitted_scale, work_area};
use super::theme::{ACCENT, DANGER, HOVER, MUTED, SELECTED, STRIP, hsla};
use super::title_bar::strip_button;
use super::widgets::{button, button_when, checkbox, tip};
use crate::format;
use crate::lookup::covers;
use crate::lookup::musicbrainz::{self, Candidate};
use crate::lookup::{self, Found, Hooks, Sound, Stage, TextSearch};
use crate::media::TrackMeta;
use crate::playlist::{Entry, Location};
use crate::tags::{self, Change, CoverChange, Edit, Fields};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use found_cover::Covers;

mod found_cover;
pub(super) mod lookup_table;

/// The window's size at 100%, in design units. Tall enough for every field
/// and the properties beside them; the columns scroll when a lookup adds
/// lines (offers under the fields, a long list of candidates).
pub const SIZE: (f32, f32) = (720., 680.);
/// The width of the editable side; the properties take the rest.
const FIELDS_WIDTH: f32 = 392.;
const LABEL_WIDTH: f32 = 84.;
/// The space above the properties that the cover takes (BS45).
const COVER_ROOM: f32 = 150.;
/// How many candidates the list shows.
const MAX_CANDIDATES: usize = 6;
/// The cover's side.
const COVER_SIDE: f32 = 112.;

/// The window's size for the player's scale of `scale` percent on a screen
/// with `room`.
pub fn window_size(scale: u16, room: Option<Size<Pixels>>) -> Size<Pixels> {
    let scale = fitted_scale(scale, SIZE, room);
    size(px(SIZE.0 * scale), px(SIZE.1 * scale))
}

/// What the placeholder of a field the tracks disagree on says.
const SEVERAL: &str = "Several values";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Track,
    Disc,
    Bpm,
    Title,
    Artist,
    Album,
    AlbumArtist,
    Year,
    Genre,
    Comment,
    Composer,
    Publisher,
    Lyrics,
}

impl Field {
    pub(super) const ALL: [Field; 13] = [
        Field::Track,
        Field::Disc,
        Field::Bpm,
        Field::Title,
        Field::Artist,
        Field::Album,
        Field::AlbumArtist,
        Field::Year,
        Field::Genre,
        Field::Comment,
        Field::Composer,
        Field::Publisher,
        Field::Lyrics,
    ];

    fn label(self) -> &'static str {
        match self {
            Field::Track => "Track",
            Field::Disc => "Disc",
            Field::Bpm => "BPM",
            Field::Title => "Title",
            Field::Artist => "Artist",
            Field::Album => "Album",
            Field::AlbumArtist => "Album artist",
            Field::Year => "Year",
            Field::Genre => "Genre",
            Field::Comment => "Comment",
            Field::Composer => "Composer",
            Field::Publisher => "Publisher",
            Field::Lyrics => "Lyrics",
        }
    }

    /// How a command names it (spec 8.1), as `commands::TAGS` does.
    pub(super) fn id(self) -> &'static str {
        match self {
            Field::Track => "track",
            Field::Disc => "disc",
            Field::Bpm => "bpm",
            Field::Title => "title",
            Field::Artist => "artist",
            Field::Album => "album",
            Field::AlbumArtist => "album-artist",
            Field::Year => "year",
            Field::Genre => "genre",
            Field::Comment => "comment",
            Field::Composer => "composer",
            Field::Publisher => "publisher",
            Field::Lyrics => "lyrics",
        }
    }

    pub(super) fn from_id(id: &str) -> Option<Field> {
        Field::ALL.into_iter().find(|field| field.id() == id)
    }

    /// Take what `from` does to the field into `to`.
    pub(super) fn copy_change(self, from: &Edit, to: &mut Edit) {
        match self {
            Field::Track => to.track = from.track.clone(),
            Field::Disc => to.disc = from.disc.clone(),
            Field::Bpm => to.bpm = from.bpm.clone(),
            Field::Title => to.title = from.title.clone(),
            Field::Artist => to.artist = from.artist.clone(),
            Field::Album => to.album = from.album.clone(),
            Field::AlbumArtist => to.album_artist = from.album_artist.clone(),
            Field::Year => to.year = from.year.clone(),
            Field::Genre => to.genre = from.genre.clone(),
            Field::Comment => to.comment = from.comment.clone(),
            Field::Composer => to.composer = from.composer.clone(),
            Field::Publisher => to.publisher = from.publisher.clone(),
            Field::Lyrics => to.lyrics = from.lyrics.clone(),
        }
    }

    /// Whether `edit` sets or clears it.
    pub(super) fn is_changed_by(self, edit: &Edit) -> bool {
        let text = |change: &Change<String>| *change != Change::Keep;
        let number = |change: &Change<u32>| *change != Change::Keep;
        match self {
            Field::Track => number(&edit.track),
            Field::Disc => number(&edit.disc),
            Field::Bpm => number(&edit.bpm),
            Field::Title => text(&edit.title),
            Field::Artist => text(&edit.artist),
            Field::Album => text(&edit.album),
            Field::AlbumArtist => text(&edit.album_artist),
            Field::Year => text(&edit.year),
            Field::Genre => text(&edit.genre),
            Field::Comment => text(&edit.comment),
            Field::Composer => text(&edit.composer),
            Field::Publisher => text(&edit.publisher),
            Field::Lyrics => text(&edit.lyrics),
        }
    }

    /// The field's lines in the box: the long texts take several.
    fn rows(self) -> usize {
        match self {
            Field::Comment => 2,
            Field::Lyrics => 4,
            _ => 1,
        }
    }

    /// The field's value in what a file says.
    pub(super) fn of(self, fields: &Fields) -> Option<String> {
        let number = |n: Option<u32>| n.map(|n| n.to_string());
        match self {
            Field::Track => number(fields.track),
            Field::Disc => number(fields.disc),
            Field::Bpm => number(fields.bpm),
            Field::Title => fields.title.clone(),
            Field::Artist => fields.artist.clone(),
            Field::Album => fields.album.clone(),
            Field::AlbumArtist => fields.album_artist.clone(),
            Field::Year => fields.year.clone(),
            Field::Genre => fields.genre.clone(),
            Field::Comment => fields.comment.clone(),
            Field::Composer => fields.composer.clone(),
            Field::Publisher => fields.publisher.clone(),
            Field::Lyrics => fields.lyrics.clone(),
        }
    }

    /// Put what was typed into the edit: empty clears the field.
    pub(super) fn put(self, edit: &mut Edit, text: &str) -> Result<(), String> {
        let text_change = |text: &str| {
            let text = text.trim_end();
            if text.trim().is_empty() {
                Change::Clear
            } else {
                Change::Set(text.trim_start().to_string())
            }
        };
        let number = |text: &str| -> Result<Change<u32>, String> {
            let text = text.trim();
            if text.is_empty() {
                return Ok(Change::Clear);
            }
            text.parse::<u32>()
                .map(Change::Set)
                .map_err(|_| format!("{} must be a whole number", self.label()))
        };
        match self {
            Field::Track => edit.track = number(text)?,
            Field::Disc => edit.disc = number(text)?,
            Field::Bpm => edit.bpm = number(text)?,
            Field::Title => edit.title = text_change(text),
            Field::Artist => edit.artist = text_change(text),
            Field::Album => edit.album = text_change(text),
            Field::AlbumArtist => edit.album_artist = text_change(text),
            Field::Year => {
                let value = text.trim();
                if !value.is_empty() && !is_date(value) {
                    return Err("Year must be YYYY, YYYY-MM or YYYY-MM-DD".into());
                }
                edit.year = text_change(value);
            }
            Field::Genre => edit.genre = text_change(text),
            Field::Comment => edit.comment = text_change(text),
            Field::Composer => edit.composer = text_change(text),
            Field::Publisher => edit.publisher = text_change(text),
            Field::Lyrics => edit.lyrics = text_change(text),
        }
        Ok(())
    }
}

/// A year, or a date in the one order every tag format reads.
fn is_date(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    let part = |index: usize, digits: usize, most: u32| {
        parts.get(index).is_none_or(|part| {
            part.len() == digits
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && part.parse().is_ok_and(|n: u32| (1..=most).contains(&n))
        })
    };
    parts.len() <= 3 && part(0, 4, 9999) && part(1, 2, 12) && part(2, 2, 31)
}

/// What the tracks say in one field.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shown {
    /// All of them say this (an empty text for none).
    Same(String),
    Several,
}

/// A field's value across the editable tracks: shared, or several.
fn shown(field: Field, tracks: &[&Fields]) -> Shown {
    let mut values = tracks
        .iter()
        .map(|fields| field.of(fields).unwrap_or_default());
    let Some(first) = values.next() else {
        return Shown::Same(String::new());
    };
    if values.all(|value| value == first) {
        Shown::Same(first)
    } else {
        Shown::Several
    }
}

/// What a track needs to be listed, taken from its entry at the window's
/// opening.
pub(super) struct Spec {
    id: u64,
    location: Location,
    song: Option<u32>,
    meta: TrackMeta,
    refusal: Option<String>,
}

impl Spec {
    pub(super) fn of(entry: &Entry) -> Spec {
        Spec {
            id: entry.id(),
            location: entry.location.clone(),
            song: entry.song,
            meta: entry.meta.clone(),
            refusal: tags::editable(entry).err().map(|e| e.to_string()),
        }
    }
}

/// One track of the window: what its file says and what it is.
struct Target {
    id: u64,
    location: Location,
    meta: TrackMeta,
    /// Why the track can't be edited, when it can't.
    refusal: Option<String>,
    /// The file's text fields; its cover is in `cover`.
    fields: Fields,
    /// One copy for every track that has the same picture.
    cover: Option<Arc<tags::Cover>>,
    size: Option<u64>,
    gone: bool,
    gain: (Option<String>, Option<String>),
}

/// The distinct covers read so far.
type CoverPool = HashSet<Arc<tags::Cover>>;

fn shared_copy(pool: &mut CoverPool, cover: tags::Cover) -> Arc<tags::Cover> {
    if let Some(known) = pool.get(&cover) {
        return known.clone();
    }
    let cover = Arc::new(cover);
    pool.insert(cover.clone());
    cover
}

impl Target {
    fn path(&self) -> Option<&std::path::Path> {
        self.location.file()
    }

    fn editable(&self) -> bool {
        self.refusal.is_none()
    }

    /// The name the notice calls the file by.
    fn file_name(&self) -> String {
        self.location.file_name()
    }
}

/// Read what a track's file says, off the window's thread.
fn load(spec: Spec, covers: &mut CoverPool) -> Target {
    let Spec {
        id,
        location,
        song,
        meta,
        mut refusal,
    } = spec;
    let mut fields = Fields {
        track: meta.track,
        title: meta.title.clone(),
        artist: meta.artist.clone(),
        album: meta.album.clone(),
        ..Fields::default()
    };
    let (mut size, mut gone, mut gain) = (None, false, (None, None));
    if let Location::File(path) = &location {
        match std::fs::metadata(path) {
            Ok(metadata) => size = Some(metadata.len()),
            Err(e) => gone = e.kind() == std::io::ErrorKind::NotFound,
        }
        let editable = refusal.is_none() && song.is_none();
        match tags::open(path) {
            Ok(file) => {
                gain = replay_gain(&file);
                if editable {
                    fields = tags::fields_of(&file);
                }
            }
            Err(e) if editable => refusal = Some(e.to_string()),
            Err(_) => {}
        }
    }
    let cover = fields.cover.take().map(|cover| shared_copy(covers, cover));
    Target {
        id,
        location,
        meta,
        refusal,
        fields,
        cover,
        size,
        gone,
        gain,
    }
}

/// What "tags" tells about one track (spec 8.1): every field the file has,
/// whether it has a cover, and the properties File info shows on its right.
/// With `cover_to` the cover goes into that file too; why it didn't, if not.
/// A file already there goes to the Recycle Bin through `to_bin` first.
pub(super) fn describe(
    spec: Spec,
    cover_to: Option<&std::path::Path>,
    to_bin: ToBin,
) -> serde_json::Value {
    let target = load(spec, &mut CoverPool::new());
    let mut told = serde_json::Map::new();
    told.insert("id".into(), format!("t{}", target.id).into());
    for field in Field::ALL {
        if let Some(value) = field.of(&target.fields) {
            told.insert(field.id().into(), value.into());
        }
    }
    told.insert("cover".into(), target.cover.is_some().into());
    for (label, value) in side_rows(std::slice::from_ref(&target)) {
        let key = label.to_lowercase().replace(' ', "-");
        told.insert(key, value.into());
    }
    if let Some(why) = &target.refusal {
        told.insert("can't-be-edited".into(), why.as_str().into());
    }
    if let Some(path) = cover_to {
        let saved = match &target.cover {
            Some(cover) => save_cover(&cover.data, path, to_bin),
            None => Err("The track has no cover.".to_string()),
        };
        match saved {
            Ok(replaced) => {
                told.insert("cover-saved-to".into(), path.to_string_lossy().into());
                if replaced {
                    told.insert("old-file".into(), "in the Recycle Bin".into());
                }
            }
            Err(why) => {
                told.insert("cover-not-saved".into(), why.into());
            }
        }
    }
    serde_json::Value::Object(told)
}

/// What moves files to the Recycle Bin.
type ToBin = fn(&[PathBuf]) -> anyhow::Result<()>;

/// Put a cover into the file a caller named. What is there already is not
/// written over: it goes to the Recycle Bin, or it stays and the cover is not
/// saved (spec 8.1). Whether a file went there.
fn save_cover(cover: &[u8], path: &std::path::Path, to_bin: ToBin) -> Result<bool, String> {
    use std::io::Write as _;
    let shown = path.display();
    // The bin takes a folder with all that is in it.
    if path.is_dir() {
        return Err(format!("{shown} is a folder. Name a file."));
    }
    let there = path.exists();
    if there {
        if !crate::trash::recyclable(path) {
            return Err(format!(
                "{shown} is there already and can't go to the Recycle Bin. Name another file."
            ));
        }
        to_bin(&[path.to_path_buf()])
            .map_err(|e| format!("{shown} couldn't go to the Recycle Bin: {e:#}"))?;
    }
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(cover))
        .map_err(|e| format!("Couldn't write {shown}: {e}"))?;
    Ok(there)
}

/// The ReplayGain values a file carries: track, album. Every tag is asked,
/// the format's own first: MP3Gain writes an APE tag beside the ID3v2 one.
fn replay_gain(file: &lofty::file::TaggedFile) -> (Option<String>, Option<String>) {
    use lofty::prelude::*;
    use lofty::tag::ItemKey;
    let get = |key| {
        file.primary_tag()
            .into_iter()
            .chain(file.tags())
            .find_map(|tag| tag.get_string(key))
            .map(str::to_string)
    };
    (
        get(ItemKey::ReplayGainTrackGain),
        get(ItemKey::ReplayGainAlbumGain),
    )
}

/// The properties on the right: one track's own, or what the tracks share.
fn side_rows(targets: &[Target]) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    let [only] = targets else {
        rows.push(("Tracks", targets.len().to_string()));
        let lengths: Vec<f64> = targets.iter().filter_map(|t| t.meta.duration).collect();
        if !lengths.is_empty() {
            rows.push(("Length", format::duration(lengths.iter().sum())));
        }
        let sizes: Vec<u64> = targets.iter().filter_map(|t| t.size).collect();
        if !sizes.is_empty() {
            rows.push(("Size", format::file_size(sizes.iter().sum())));
        }
        if let Some(first) = targets.first().and_then(|t| t.meta.format)
            && targets.iter().all(|t| t.meta.format == Some(first))
        {
            rows.push(("Format", first.name().to_string()));
        }
        return rows;
    };
    let meta = &only.meta;
    match &only.location {
        Location::File(path) if only.gone => rows.push((
            "File",
            format!("{} (the file is gone)", path.to_string_lossy()),
        )),
        Location::File(path) => rows.push(("File", path.to_string_lossy().into_owned())),
        Location::Url(url) => rows.push(("Address", url.clone())),
    }
    if let Some(name) = meta.format {
        let text = match meta.bit_depth.filter(|_| name.is_lossless()) {
            Some(bits) => format!("{} {bits} bit", name.name()),
            None => name.name().to_string(),
        };
        rows.push(("Format", text));
    }
    if let Some(kbps) = meta.kbps {
        rows.push(("Bitrate", format!("{kbps} kbps")));
    }
    if let Some(hz) = meta.sample_rate {
        rows.push(("Sample rate", format::sample_rate(hz)));
    }
    match meta.channels {
        Some(1) => rows.push(("Channels", "Mono".to_string())),
        Some(2) => rows.push(("Channels", "Stereo".to_string())),
        Some(n) if n > 2 => rows.push(("Channels", format!("{n} channels"))),
        _ => {}
    }
    if let Some(length) = meta.duration {
        rows.push(("Length", format::duration(length)));
    }
    if let Some(size) = only.size {
        rows.push(("Size", format::file_size(size)));
    }
    if let Some(gain) = &only.gain.0 {
        rows.push(("ReplayGain track", gain.clone()));
    }
    if let Some(gain) = &only.gain.1 {
        rows.push(("ReplayGain album", gain.clone()));
    }
    rows
}

/// One field's box.
enum Control {
    Line(Entity<InputState>),
    Text(Entity<TextareaState>),
}

impl Control {
    fn text(&self, cx: &App) -> String {
        match self {
            Control::Line(state) => state.read(cx).value().to_string(),
            Control::Text(state) => state.read(cx).value().to_string(),
        }
    }

    fn set_text(&self, text: &str, window: &mut Window, cx: &mut Context<TagWindow>) {
        match self {
            Control::Line(state) => state.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx)
            }),
            Control::Text(state) => state.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx)
            }),
        }
    }

    fn set(
        &self,
        text: &str,
        placeholder: &str,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<TagWindow>,
    ) {
        match self {
            Control::Line(state) => state.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx);
                state.set_placeholder(placeholder.to_string(), window, cx);
                state.set_disabled(disabled, cx);
            }),
            Control::Text(state) => state.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx);
                state.set_placeholder(placeholder.to_string(), window, cx);
                state.set_disabled(disabled, cx);
            }),
        }
    }
}

struct Slot {
    field: Field,
    control: Control,
    /// What the box held when the tracks were last read.
    baseline: String,
    /// Typed into since: Save writes it.
    touched: bool,
}

/// Asks the user for a picture file: the file dialog, or a stand-in in a
/// test.
pub(super) type PickImage = fn() -> Option<PathBuf>;

fn pick_image_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Choose a cover")
        .add_filter("JPEG and PNG pictures", &["jpg", "jpeg", "png"])
        .pick_file()
}

/// What the cover area shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum CoverView<'a> {
    None,
    /// The picture's bytes: the cover every track shares, or the new one.
    One(&'a [u8]),
    /// The tracks have different covers.
    Several,
}

/// The covers the files have, taken together: worked out when they are read
/// or written, not at each draw.
#[derive(Default)]
enum OwnCover {
    #[default]
    None,
    One(Arc<tags::Cover>),
    Several,
}

impl OwnCover {
    fn of<'a>(mut covers: impl Iterator<Item = Option<&'a Arc<tags::Cover>>>) -> OwnCover {
        let Some(first) = covers.next() else {
            return OwnCover::None;
        };
        // One copy per distinct cover, so the same picture is the same Arc.
        if covers.any(|cover| cover.map(Arc::as_ptr) != first.map(Arc::as_ptr)) {
            return OwnCover::Several;
        }
        first.map_or(OwnCover::None, |cover| OwnCover::One(cover.clone()))
    }
}

/// An image on the clipboard, as bytes.
fn clipboard_image(cx: &App) -> Option<Vec<u8>> {
    cx.read_from_clipboard()?
        .entries()
        .iter()
        .find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image.bytes.clone()),
            _ => None,
        })
}

fn is_picture_file(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["jpg", "jpeg", "png"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Where the user is going when File info asks about unsaved changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Leave {
    Close,
    Quit,
}

/// What the lookup's worker tells the window while it works.
enum Progress {
    /// A service is busy and the worker waits to try again.
    Busy,
    Stage(Stage),
    Done(Result<Found, musicbrainz::Error>),
}

/// Where Find info is: nothing asked, asking, the candidates, or why not.
enum Lookup {
    Idle,
    Searching,
    Found {
        candidates: Vec<Candidate>,
        chosen: usize,
    },
    NoResult,
    /// The search failed: the reason is the notice, and Search again is
    /// offered.
    Failed,
}

/// A value found online for a field that already has a different one: shown
/// beside the field with a checkbox, taken only when ticked (BS45).
struct Offer {
    field: Field,
    found: String,
    /// What the box held before the found value went in.
    old: String,
    ticked: bool,
}

/// Whether a field's value and a found one are the same: alike in any case,
/// and a found year the same as the year of a fuller date ("2008" for
/// "2008-06-03").
fn same_value(field: Field, have: &str, found: &str) -> bool {
    let (have, found) = (have.trim(), found.trim());
    have.eq_ignore_ascii_case(found)
        || (field == Field::Year
            && have
                .strip_prefix(found)
                .is_some_and(|rest| rest.starts_with('-')))
}

/// What the pick of a candidate did, in a line (BS56): how many empty fields
/// it filled and how many hold another value, which stay until ticked.
fn pick_summary(filled: usize, offers: usize) -> String {
    let fields = |n: usize| {
        if n == 1 {
            "1 field".to_string()
        } else {
            format!("{n} fields")
        }
    };
    let filled_line = (filled > 0).then(|| {
        format!(
            "Filled {} empty {}.",
            filled,
            if filled == 1 { "field" } else { "fields" }
        )
    });
    let offers_line = (offers > 0).then(|| {
        if offers == 1 {
            format!("{} has another value: tick Found to use it.", fields(1))
        } else {
            format!(
                "{} have other values: tick Found to use them.",
                fields(offers)
            )
        }
    });
    match (filled_line, offers_line) {
        (Some(filled), Some(offers)) => format!("{filled} {offers}"),
        (Some(line), None) | (None, Some(line)) => line,
        (None, None) => "Nothing new: these values are already in the fields.".to_string(),
    }
}

/// What a found value does to a field: fills an empty one, or is offered for
/// one that has a different value; the same value changes nothing.
#[derive(Debug, PartialEq, Eq)]
struct FillPlan {
    fill: Vec<(Field, String)>,
    offer: Vec<(Field, String, String)>,
}

fn plan_fill(current: &[(Field, String)], found: &[(Field, String)]) -> FillPlan {
    let mut plan = FillPlan {
        fill: Vec::new(),
        offer: Vec::new(),
    };
    for (field, value) in found {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let have = current
            .iter()
            .find(|(known, _)| known == field)
            .map_or("", |(_, text)| text.trim());
        if have.is_empty() {
            plan.fill.push((*field, value.to_string()));
        } else if !same_value(*field, have, value) {
            plan.offer
                .push((*field, value.to_string(), have.to_string()));
        }
    }
    plan
}

/// A field a pick touched: what its box held before, and what the pick left
/// in it. A box that no longer holds that was changed by hand since.
struct Picked {
    field: Field,
    before: String,
    put: String,
}

/// What a candidate says, by field.
fn found_fields(candidate: &Candidate) -> Vec<(Field, String)> {
    let mut found = vec![
        (Field::Title, candidate.title.clone()),
        (Field::Artist, candidate.artist.clone()),
    ];
    if let Some(release) = &candidate.release {
        found.push((Field::Album, release.title.clone()));
        found.extend(release.artist.clone().map(|a| (Field::AlbumArtist, a)));
        found.extend(release.year.clone().map(|y| (Field::Year, y)));
        found.extend(release.genre.clone().map(|g| (Field::Genre, g)));
        found.extend(release.track.map(|n| (Field::Track, n.to_string())));
        found.extend(release.disc.map(|n| (Field::Disc, n.to_string())));
    }
    found
}

/// What a window has when the network client can't even be made.
struct Unavailable(String);

impl musicbrainz::Client for Unavailable {
    fn get(&self, _: &str) -> Result<String, musicbrainz::Error> {
        Err(musicbrainz::Error::Offline(self.0.clone()))
    }
}

pub struct TagWindow {
    player: Entity<Player>,
    /// Find info: the state, what was found for fields that differ, the
    /// boxes as they were before a candidate went in, and the network.
    lookup: Lookup,
    offers: Vec<Offer>,
    before_pick: Vec<Picked>,
    /// What the pick did, and the fields it changed (filled, or replaced by a
    /// tick): their text is in `accent` until Save (BS56).
    pick_note: Option<String>,
    changed: Vec<Field>,
    /// MusicBrainz is busy and the search is waiting to try again.
    lookup_busy: bool,
    /// The track's sound is being fingerprinted.
    lookup_listening: bool,
    /// The fields column's and the candidate list's scrolling, whose layout
    /// the tests read.
    fields_scroll: ScrollHandle,
    found_scroll: ScrollHandle,
    /// Recognising by sound; none when it is switched off.
    pub(super) sound: Option<Sound>,
    pub(super) client: Arc<dyn musicbrainz::Client>,
    /// Called before each request of a batch: waits for the rate limit.
    pub(super) pacing: musicbrainz::Pacing,
    /// Find info for many tracks: the table, while it shows.
    batch: Option<lookup_table::Batch>,
    /// The cover change typed in: Save writes it.
    cover_change: CoverChange,
    /// The covers Find info loads.
    covers: Covers,
    own_cover: OwnCover,
    /// The cover area's picture, and which decoding of it was asked last.
    picture: Option<Picture>,
    picture_run: u64,
    /// Set when the window is gone: what still runs for it stops.
    closed: Arc<AtomicBool>,
    pub(super) pick_image: PickImage,
    /// The picture on the clipboard, read only when Paste is pressed.
    pub(super) read_clipboard: fn(&App) -> Option<Vec<u8>>,
    /// A question about unsaved changes is up.
    /// The question about unsaved changes, while it is open.
    question: Option<confirm::Asked>,
    /// The player quits once the files are written.
    quit_when_saved: bool,
    targets: Vec<Target>,
    loaded: bool,
    slots: Vec<Slot>,
    focus_handle: FocusHandle,
    strip_pressed: bool,
    /// The work area of the screen the window opened on.
    room: Option<Size<Pixels>>,
    notice: Option<String>,
    saving: bool,
}

impl TagWindow {
    pub(super) fn new(
        player: Entity<Player>,
        specs: Vec<Spec>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> TagWindow {
        let slots = Field::ALL
            .iter()
            .map(|&field| {
                let control = if field.rows() > 1 {
                    let state = cx.new(|cx| TextareaState::new(window, cx).rows(field.rows()));
                    cx.subscribe_in(&state, window, move |this, _, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.typed(field, cx);
                        }
                    })
                    .detach();
                    Control::Text(state)
                } else {
                    let state = cx.new(|cx| InputState::new(window, cx));
                    cx.subscribe_in(&state, window, move |this, _, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.typed(field, cx);
                        }
                    })
                    .detach();
                    Control::Line(state)
                };
                Slot {
                    field,
                    control,
                    baseline: String::new(),
                    touched: false,
                }
            })
            .collect();
        let (made, pacing, made_sound, made_covers) = {
            let player = player.read(cx);
            (
                player.lookup_client.clone(),
                player.lookup_pacing.clone(),
                player.lookup_sound.clone(),
                player.lookup_covers.clone(),
            )
        };
        // The real recognition and covers only outside tests: a test that
        // wants them puts its own in, so no test listens to a file or asks the
        // network.
        let real = made.is_none() && !cfg!(test);
        let sound = made_sound.or_else(|| real.then(Sound::real));
        let covers = made_covers.or_else(|| real.then(covers::real));
        let client: Arc<dyn musicbrainz::Client> = match made {
            Some(client) => client,
            None => match musicbrainz::Http::new() {
                Ok(http) => Arc::new(http),
                Err(error) => Arc::new(Unavailable(error.to_string())),
            },
        };
        let pacing = pacing.unwrap_or_else(musicbrainz::Pacing::real);
        cx.on_release(|this, _| this.call_off()).detach();
        let this = TagWindow {
            player,
            lookup: Lookup::Idle,
            offers: Vec::new(),
            before_pick: Vec::new(),
            client,
            pacing,
            pick_note: None,
            changed: Vec::new(),
            lookup_busy: false,
            lookup_listening: false,
            fields_scroll: ScrollHandle::new(),
            found_scroll: ScrollHandle::new(),
            sound,
            batch: None,
            cover_change: CoverChange::Keep,
            covers: Covers::new(covers),
            own_cover: OwnCover::None,
            picture: None,
            picture_run: 0,
            closed: Arc::new(AtomicBool::new(false)),
            pick_image: pick_image_file,
            read_clipboard: clipboard_image,
            question: None,
            quit_when_saved: false,
            targets: Vec::new(),
            loaded: false,
            slots,
            focus_handle: cx.focus_handle(),
            strip_pressed: false,
            room: work_area(window, cx),
            notice: None,
            saving: false,
        };
        this.read_tracks(specs, window, cx);
        this
    }

    /// The window is closing: a running search, fingerprinting and cover
    /// loads stop.
    fn call_off(&mut self) {
        self.closed.store(true, Ordering::Release);
        if let Some(batch) = &self.batch {
            batch.stop();
        }
    }

    /// Read the tracks off the window's thread, then fill the fields.
    fn read_tracks(&self, specs: Vec<Spec>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let targets = cx
                .background_executor()
                .spawn(async move {
                    let mut covers = CoverPool::new();
                    specs
                        .into_iter()
                        .map(|spec| load(spec, &mut covers))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.targets = targets;
                this.loaded = true;
                this.fill(window, cx);
            });
        })
        .detach();
    }

    /// The tracks the editor can write.
    fn editable(&self) -> impl Iterator<Item = &Target> {
        self.targets.iter().filter(|target| target.editable())
    }

    /// Put what the tracks say into the boxes: a value they share, or the
    /// "Several values" placeholder; a window with nothing to edit shows
    /// what it knows, disabled.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editable: Vec<&Fields> = self.editable().map(|target| &target.fields).collect();
        let disabled = editable.is_empty() || self.saving;
        let known: Vec<&Fields> = if editable.is_empty() {
            self.targets.iter().map(|target| &target.fields).collect()
        } else {
            editable
        };
        let mut baselines = Vec::new();
        for slot in &self.slots {
            let (text, placeholder) = match shown(slot.field, &known) {
                Shown::Same(text) => (text, ""),
                Shown::Several => (String::new(), SEVERAL),
            };
            slot.control.set(&text, placeholder, disabled, window, cx);
            baselines.push(text);
        }
        for (slot, baseline) in self.slots.iter_mut().zip(baselines) {
            slot.baseline = baseline;
            slot.touched = false;
        }
        self.cover_change = CoverChange::Keep;
        self.forget_pick();
        self.changed.clear();
        self.cover_changed(cx);
    }

    /// What Find info put beside the fields belongs to the boxes as they
    /// were: it goes when they are read again, and when a new search starts.
    fn forget_pick(&mut self) {
        self.offers.clear();
        self.before_pick.clear();
        self.pick_note = None;
        self.covers.forget();
    }

    /// Whether quitting now would lose something: typed changes, or files
    /// still being written.
    pub(super) fn holds_unsaved(&self) -> bool {
        self.saving || self.is_dirty()
    }

    /// Whether anything typed is waiting for Save.
    pub fn is_dirty(&self) -> bool {
        self.editable().next().is_some()
            && (self.cover_change != CoverChange::Keep
                || self.slots.iter().any(|slot| slot.touched))
    }

    /// What the bottom line says: a notice, where Find info is, or what can't
    /// be edited.
    fn bottom_line(&self) -> Option<String> {
        let status = match self.lookup {
            Lookup::Searching if self.lookup_busy => {
                Some("MusicBrainz is busy, trying again...".to_string())
            }
            Lookup::Searching if self.lookup_listening => {
                Some("Listening to the track...".to_string())
            }
            Lookup::Searching => Some("Searching MusicBrainz...".to_string()),
            Lookup::NoResult => Some("MusicBrainz knows no recording like this".to_string()),
            _ => None,
        };
        self.notice
            .clone()
            .or(status)
            .or_else(|| self.skipped_line())
    }

    /// Find info works on one track that can be edited.
    fn can_find(&self) -> bool {
        self.editable().next().is_some() && self.batch.is_none()
    }

    /// What the boxes say now, by field.
    fn texts(&self, cx: &App) -> Vec<(Field, String)> {
        self.slots
            .iter()
            .map(|slot| (slot.field, slot.control.text(cx)))
            .collect()
    }

    /// Put `text` into a field's box as if typed.
    fn put_text(&mut self, field: Field, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(slot) = self.slots.iter().find(|slot| slot.field == field) {
            slot.control.set_text(text, window, cx);
        }
        self.typed(field, cx);
    }

    /// Find info: look the track up on MusicBrainz by its artist and title,
    /// or by its file's name. Only on the click (spec 6.1).
    pub(super) fn find_info(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_find() || matches!(self.lookup, Lookup::Searching) {
            return;
        }
        if self.targets.len() > 1 {
            self.start_batch(window, cx);
            return;
        }
        let texts = self.texts(cx);
        let text = |field: Field| {
            texts
                .iter()
                .find(|(known, _)| *known == field)
                .map(|(_, text)| text.clone())
        };
        let target = &self.targets[0];
        let query = musicbrainz::query_from(
            text(Field::Artist).as_deref(),
            text(Field::Title).as_deref(),
            &target.file_name(),
            target.meta.duration,
        );
        let path = target.path().map(std::path::Path::to_path_buf);
        let Some(path) = path.filter(|_| query.is_some() || self.sound.is_some()) else {
            self.notice = Some("Nothing to look for: the track has no title or file name".into());
            cx.notify();
            return;
        };
        self.forget_pick();
        self.lookup = Lookup::Searching;
        self.lookup_busy = false;
        self.lookup_listening = false;
        self.notice = None;
        let (client, pause) = (self.client.clone(), self.pacing.pause.clone());
        let (sound, closed) = (self.sound.clone(), self.closed.clone());
        let (sender, receiver) = std::sync::mpsc::channel::<Progress>();
        cx.spawn_in(window, async move |this, cx| {
            let worker = cx.background_executor().spawn(async move {
                let (busy_sender, stage_sender) = (sender.clone(), sender.clone());
                let result = lookup::find(
                    &path,
                    query.as_ref(),
                    &*client,
                    sound.as_ref(),
                    TextSearch::Always,
                    &Hooks {
                        cancel: &closed,
                        pause: &lookup::cancellable(&closed, &*pause),
                        // A busy answer: the line says so while it waits.
                        busy: &|| {
                            let _ = busy_sender.send(Progress::Busy);
                        },
                        stage: &|stage| {
                            let _ = stage_sender.send(Progress::Stage(stage));
                        },
                    },
                );
                let _ = sender.send(Progress::Done(result));
            });
            let mut finished = None;
            while finished.is_none() {
                for message in receiver.try_iter() {
                    match message {
                        Progress::Busy => {
                            let _ = this.update(cx, |this, cx| {
                                this.lookup_busy = true;
                                cx.notify();
                            });
                        }
                        Progress::Stage(stage) => {
                            let _ = this.update(cx, |this, cx| {
                                this.lookup_busy = false;
                                this.lookup_listening = stage == Stage::Listening;
                                cx.notify();
                            });
                        }
                        Progress::Done(result) => finished = Some(result),
                    }
                }
                if finished.is_none() {
                    cx.background_executor()
                        .spawn(async { std::thread::sleep(std::time::Duration::from_millis(10)) })
                        .await;
                }
            }
            worker.await;
            if let Some(result) = finished {
                let _ = this.update_in(cx, |this, window, cx| this.found(result, window, cx));
            }
        })
        .detach();
    }

    fn found(
        &mut self,
        result: Result<Found, musicbrainz::Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.lookup_busy = false;
        self.lookup_listening = false;
        match result {
            Ok(Found {
                mut candidates,
                note,
            }) if !candidates.is_empty() => {
                candidates.truncate(MAX_CANDIDATES);
                self.lookup = Lookup::Found {
                    candidates,
                    chosen: 0,
                };
                self.notice = note.map(|note| note.text().to_string());
                self.pick(0, window, cx);
            }
            Ok(Found { note, .. }) => {
                self.lookup = Lookup::NoResult;
                self.notice = note.map(|note| {
                    format!("MusicBrainz knows no recording like this. {}", note.text())
                });
            }
            Err(error) => {
                self.lookup = Lookup::Failed;
                self.notice = Some(error.to_string());
            }
        }
        cx.notify();
    }

    /// Choose candidate `index`: its values fill the empty fields and are
    /// offered for the ones that differ. What an earlier candidate put in is
    /// taken out first.
    pub(super) fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Lookup::Found { candidates, chosen } = &mut self.lookup else {
            return;
        };
        let Some(candidate) = candidates.get(index).cloned() else {
            return;
        };
        *chosen = index;
        // What the earlier candidate put in comes out, but not what was
        // changed by hand since.
        let texts = self.texts(cx);
        for picked in std::mem::take(&mut self.before_pick) {
            if texts.contains(&(picked.field, picked.put)) {
                self.put_text(picked.field, &picked.before, window, cx);
            }
        }
        let current = self.texts(cx);
        let found = found_fields(&candidate);
        let touched: Vec<Field> = found.iter().map(|(field, _)| *field).collect();
        let plan = plan_fill(&current, &found);
        self.before_pick = current
            .iter()
            .filter(|(field, _)| touched.contains(field))
            .map(|(field, text)| Picked {
                field: *field,
                before: text.clone(),
                put: plan
                    .fill
                    .iter()
                    .find(|(filled, _)| filled == field)
                    .map_or_else(|| text.clone(), |(_, value)| value.clone()),
            })
            .collect();
        self.changed.clear();
        self.pick_note = Some(pick_summary(plan.fill.len(), plan.offer.len()));
        for (field, value) in plan.fill {
            self.put_text(field, &value, window, cx);
            self.changed.push(field);
        }
        self.offers = plan
            .offer
            .into_iter()
            .map(|(field, found, old)| Offer {
                field,
                found,
                old,
                ticked: false,
            })
            .collect();
        self.pick_cover(&candidate, cx);
    }

    /// A tick on a found value that differs: the box takes it; unticked, the
    /// old value comes back.
    fn set_offer(
        &mut self,
        index: usize,
        ticked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(offer) = self.offers.get_mut(index) else {
            return;
        };
        offer.ticked = ticked;
        let (field, text) = (
            offer.field,
            if ticked {
                offer.found.clone()
            } else {
                offer.old.clone()
            },
        );
        self.changed.retain(|known| *known != field);
        if ticked {
            self.changed.push(field);
        }
        if let Some(picked) = self.before_pick.iter_mut().find(|p| p.field == field) {
            picked.put.clone_from(&text);
        }
        self.put_text(field, &text, window, cx);
    }

    /// Use all found values: every offer ticked at once (BS56).
    pub(super) fn use_all_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for index in 0..self.offers.len() {
            self.set_offer(index, true, window, cx);
        }
        self.use_found_cover(true, cx);
    }

    /// The cover the area shows: the typed-in change, else what the tracks
    /// have, when they agree.
    fn cover_view(&self) -> CoverView<'_> {
        self.cover_view_after(&self.cover_change)
    }

    /// The cover the area would show after `change`.
    fn cover_view_after<'a>(&'a self, change: &'a CoverChange) -> CoverView<'a> {
        match change {
            CoverChange::Replace(bytes) => CoverView::One(bytes),
            CoverChange::Remove => CoverView::None,
            CoverChange::Keep => match &self.own_cover {
                OwnCover::None => CoverView::None,
                OwnCover::One(cover) => CoverView::One(&cover.data),
                OwnCover::Several => CoverView::Several,
            },
        }
    }

    /// The files' covers or the typed-in change are others now: what the
    /// tracks share is worked out again, and the picture is decoded off the
    /// window's thread.
    fn cover_changed(&mut self, cx: &mut Context<Self>) {
        self.own_cover = OwnCover::of(self.editable().map(|target| target.cover.as_ref()));
        self.picture_run += 1;
        let run = self.picture_run;
        let bytes = match self.cover_view() {
            CoverView::One(bytes) => Some(bytes.to_vec()),
            _ => None,
        };
        cx.notify();
        // The picture before stays until the next is ready, but not when
        // there is to be none.
        let Some(bytes) = bytes else {
            self.picture = None;
            return;
        };
        cx.spawn(
            async move |this: WeakEntity<TagWindow>, cx: &mut AsyncApp| {
                let picture = cx
                    .background_executor()
                    .spawn(async move { picture::decode(&bytes, picture::FILE_INFO_PIXELS) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.picture_run == run {
                        this.picture = picture;
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    /// A new cover from a picture file: read, made a JPEG of at most
    /// 1000 x 1000, and kept for Save.
    fn replace_cover_from(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.editable().next().is_none() {
            return;
        }
        cx.spawn(
            async move |this: WeakEntity<TagWindow>, cx: &mut AsyncApp| {
                let made = cx
                    .background_executor()
                    .spawn(async move { tags::cover_from(&path) })
                    .await;
                let _ = this.update(cx, |this, cx| this.take_cover(made, cx));
            },
        )
        .detach();
    }

    fn take_cover(&mut self, made: Result<Vec<u8>, String>, cx: &mut Context<Self>) {
        match made {
            Ok(jpeg) => {
                self.cover_change = CoverChange::Replace(jpeg);
                self.covers.let_go();
                self.notice = None;
                self.cover_changed(cx);
            }
            Err(why) => self.notice = Some(why),
        }
        cx.notify();
    }

    /// Replace...: ask for a picture file.
    pub(super) fn choose_cover(&mut self, cx: &mut Context<Self>) {
        let pick = self.pick_image;
        cx.spawn(
            async move |this: WeakEntity<TagWindow>, cx: &mut AsyncApp| {
                let chosen = cx.background_executor().spawn(async move { pick() }).await;
                if let Some(path) = chosen {
                    let _ = this.update(cx, |this, cx| this.replace_cover_from(path, cx));
                }
            },
        )
        .detach();
    }

    /// Paste: the picture on the clipboard.
    pub(super) fn paste_cover(&mut self, cx: &mut Context<Self>) {
        let Some(bytes) = (self.read_clipboard)(cx) else {
            self.notice =
                Some("No picture on the clipboard. Copy a picture, then press Paste.".into());
            cx.notify();
            return;
        };
        cx.spawn(
            async move |this: WeakEntity<TagWindow>, cx: &mut AsyncApp| {
                let made = cx
                    .background_executor()
                    .spawn(async move { tags::normalize_cover(&bytes).map_err(|e| e.to_string()) })
                    .await;
                let _ = this.update(cx, |this, cx| this.take_cover(made, cx));
            },
        )
        .detach();
    }

    pub(super) fn remove_cover(&mut self, cx: &mut Context<Self>) {
        if self.editable().next().is_some() {
            self.cover_change = CoverChange::Remove;
            self.covers.let_go();
            self.cover_changed(cx);
        }
    }

    fn typed(&mut self, field: Field, cx: &mut Context<Self>) {
        let Some(slot) = self.slots.iter_mut().find(|slot| slot.field == field) else {
            return;
        };
        let now = slot.control.text(cx);
        slot.touched = now != slot.baseline;
        cx.notify();
    }

    /// The edit the typed fields make; the untouched ones are kept.
    fn edit(&self, cx: &App) -> Result<Edit, String> {
        let mut edit = Edit::default();
        for slot in self.slots.iter().filter(|slot| slot.touched) {
            slot.field.put(&mut edit, &slot.control.text(cx))?;
        }
        edit.cover = self.cover_change.clone();
        Ok(edit)
    }

    /// The window's heading.
    pub(super) fn heading(&self) -> String {
        match self.targets.len() {
            0 | 1 => "File info".to_string(),
            n => format!("File info, {n} tracks"),
        }
    }

    /// What the window says about tracks it can't edit.
    fn skipped_line(&self) -> Option<String> {
        let skipped: Vec<&Target> = self.targets.iter().filter(|t| !t.editable()).collect();
        let first = skipped.first()?;
        let reason = first.refusal.clone().unwrap_or_default();
        if skipped.len() == self.targets.len() {
            return Some(capitalize(&reason));
        }
        Some(format!(
            "{} of {} tracks can't be edited and are skipped: {reason}",
            skipped.len(),
            self.targets.len()
        ))
    }

    /// Save, then close when `then_close`. Only the typed fields are
    /// written, to every file the editor can write.
    pub(super) fn save(&mut self, then_close: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let edit = match self.edit(cx) {
            Ok(edit) => edit,
            Err(why) => {
                self.quit_when_saved = false;
                self.notice = Some(why);
                cx.notify();
                return;
            }
        };
        if !self.is_dirty() {
            if then_close {
                window.remove_window();
            }
            return;
        }
        let jobs: Vec<(u64, PathBuf, String)> = self
            .editable()
            .filter_map(|target| {
                Some((target.id, target.path()?.to_path_buf(), target.file_name()))
            })
            .collect();
        self.saving = true;
        self.notice = None;
        let writer = self.player.read(cx).write_tags;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let kept = edit.clone();
            let results = cx
                .background_executor()
                .spawn(async move {
                    let paths: Vec<PathBuf> = jobs.iter().map(|job| job.1.clone()).collect();
                    jobs.into_iter()
                        .zip(tags::write_many(&paths, &edit, writer))
                        .map(|((id, path, name), result)| (id, path, name, result))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saved(results, kept, then_close, window, cx)
            });
        })
        .detach();
    }

    /// The files are written, or some failed: the player's rows and title
    /// show the new tags; a file that failed is named.
    fn saved(
        &mut self,
        mut results: Vec<(u64, PathBuf, String, Result<(), tags::Error>)>,
        edit: Edit,
        then_close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saving = false;
        // A file in use by the player itself waits for it.
        let player = self.player.read(cx);
        for (_, path, _, result) in &mut results {
            player.wait_if_held(path, result);
        }
        let written: Vec<u64> = results
            .iter()
            .filter(|(_, _, _, result)| result.is_ok())
            .map(|(id, _, _, _)| *id)
            .collect();
        // A file the player holds open is written when it lets go of it.
        let busy: Vec<(u64, PathBuf, Edit)> = results
            .iter()
            .filter(|(_, _, _, result)| matches!(result, Err(tags::Error::Busy)))
            .map(|(id, path, _, _)| (*id, path.clone(), edit.clone()))
            .collect();
        let busy_names: Vec<&str> = results
            .iter()
            .filter(|(_, _, _, result)| matches!(result, Err(tags::Error::Busy)))
            .map(|(_, _, name, _)| name.as_str())
            .collect();
        let failures: Vec<String> = results
            .iter()
            .filter_map(|(_, _, name, result)| match result {
                Ok(()) | Err(tags::Error::Busy) => None,
                Err(error) => Some(error.line(name)),
            })
            .collect();
        let waiting = (!busy.is_empty()).then(|| {
            let more = busy.len() - 1;
            let mut line = format!(
                "{} is playing: its changes are written when it ends",
                busy_names[0]
            );
            if more > 0 {
                line.push_str(&format!(" (and {more} more)"));
            }
            line
        });
        self.player.update(cx, |player, cx| {
            player.tags_written(&written, cx);
            player.queue_tags(busy);
        });
        if failures.is_empty() {
            self.notice = waiting.clone();
            if self.quit_when_saved {
                self.leave(Leave::Quit, window, cx);
                return;
            }
            if then_close {
                window.remove_window();
                return;
            }
            if waiting.is_some() {
                self.commit(&edit, cx);
            } else {
                self.reread(window, cx);
            }
        } else {
            let more = failures.len() - 1;
            let mut line = failures[0].clone();
            if more > 0 {
                line.push_str(&format!(" (and {more} more)"));
            }
            self.notice = Some(line);
            self.quit_when_saved = false;
            cx.notify();
        }
    }

    /// The typed-in changes are in the player's hands (some file waits to be
    /// written): the boxes keep what was typed and count as saved.
    fn commit(&mut self, edit: &Edit, cx: &mut Context<Self>) {
        let texts: Vec<String> = self
            .slots
            .iter()
            .map(|slot| slot.control.text(cx))
            .collect();
        for (slot, text) in self.slots.iter_mut().zip(texts) {
            slot.baseline = text;
            slot.touched = false;
        }
        let replaced = match &edit.cover {
            CoverChange::Replace(bytes) => Some(Arc::new(tags::Cover {
                data: bytes.clone(),
                mime: "image/jpeg".into(),
            })),
            _ => None,
        };
        for target in self.targets.iter_mut().filter(|target| target.editable()) {
            if edit.cover != CoverChange::Keep {
                target.cover.clone_from(&replaced);
            }
        }
        self.cover_change = CoverChange::Keep;
        self.forget_pick();
        self.cover_changed(cx);
    }

    /// Read the tracks again after a save: the boxes show what the files say.
    fn reread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let specs: Vec<Spec> = {
            let player = self.player.read(cx);
            self.targets
                .iter()
                .filter_map(|target| {
                    let index = player.playlist.index_of(target.id)?;
                    player.playlist.get(index).map(Spec::of)
                })
                .collect()
        };
        self.read_tracks(specs, window, cx);
    }

    /// Close, Esc: with typed changes it asks first.
    pub(super) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_leave(Leave::Close, window, cx);
    }

    /// Close or quit, asking first about what isn't in the files yet.
    pub(super) fn request_leave(
        &mut self,
        leave: Leave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Files being written are seen through before the player quits.
        if self.saving && leave == Leave::Quit {
            self.quit_when_saved = true;
            return;
        }
        if !self.is_dirty() {
            self.leave(leave, window, cx);
            return;
        }
        if self.question.is_some() {
            return;
        }
        let count = self.editable().count();
        let question = if count == 1 {
            "Save changes to this track?".to_string()
        } else {
            format!("Save changes to {count} tracks?")
        };
        self.question = Some(confirm::ask(
            self.scale(cx),
            question,
            "What you typed is not in the files yet.".to_string(),
            &["Save", "Don't save", "Cancel"],
            window,
            cx,
            move |this: &mut TagWindow, answer, window, cx| {
                this.question = None;
                match answer {
                    0 => {
                        this.quit_when_saved = leave == Leave::Quit;
                        this.save(true, window, cx);
                    }
                    1 => this.leave(leave, window, cx),
                    _ => {}
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Whether the question about unsaved changes is open.
    #[cfg(test)]
    pub(super) fn is_asking(&self) -> bool {
        self.question.is_some()
    }

    fn leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_window();
        if leave == Leave::Quit {
            let quit = self.player.read(cx).quit_app;
            quit(cx);
        }
    }

    fn scale(&self, cx: &App) -> f32 {
        fitted_scale(self.player.read(cx).settings.scale, SIZE, self.room)
    }

    fn title_strip(&self, scale: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let u = move |units: f32| px(units * scale);
        div()
            .id("tags-strip")
            .w_full()
            .h(u(STRIP_HEIGHT))
            .flex()
            .flex_none()
            .items_center()
            .bg(hsla(STRIP))
            .child(
                div()
                    .id("tags-drag")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .px(u(10.))
                    .window_control_area(WindowControlArea::Drag)
                    .text_size(u(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(MUTED))
                    .child(self.heading())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.strip_pressed = true),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.strip_pressed = false),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, _| {
                        if event.pressed_button == Some(MouseButton::Left) && this.strip_pressed {
                            window.start_window_move();
                        }
                        this.strip_pressed = false;
                    })),
            )
            .child(
                strip_button("tags-close", "icons/close.svg", scale)
                    .tooltip(tip("Close (Esc)"))
                    .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
            )
    }

    /// A caption over a box.
    fn field_box(
        &self,
        field: Field,
        scale: f32,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> Div {
        let u = move |units: f32| px(units * scale);
        let Some(slot) = self.slots.iter().find(|slot| slot.field == field) else {
            return div();
        };
        let changed = self.changed.contains(&field);
        let input = match &slot.control {
            Control::Line(state) => {
                let input = Input::new(state).xsmall().text_size(u(11.));
                if changed {
                    input.text_color(hsla(ACCENT)).into_any_element()
                } else {
                    input.into_any_element()
                }
            }
            Control::Text(state) => {
                let input = Textarea::new(state).xsmall().text_size(u(11.));
                if changed {
                    input.text_color(hsla(ACCENT)).into_any_element()
                } else {
                    input.into_any_element()
                }
            }
        };
        let column = div().flex().flex_col().gap(u(2.)).child(
            div()
                .text_size(u(10.))
                .text_color(hsla(MUTED))
                .child(field.label()),
        );
        let column = match width {
            Some(width) => column.w(u(width)),
            None => column.flex_1().min_w_0(),
        };
        let offer = self
            .offers
            .iter()
            .position(|offer| offer.field == field)
            .map(|index| {
                let offer = &self.offers[index];
                let view = cx.entity().downgrade();
                checkbox(("tags-offer", index))
                    .checked(offer.ticked)
                    .label(format!("Found: {}", offer.found))
                    .on_click(move |ticked: &bool, window, app| {
                        let ticked = *ticked;
                        let _ =
                            view.update(app, |this, cx| this.set_offer(index, ticked, window, cx));
                    })
            });
        column.child(input).children(offer)
    }

    fn fields_column(&self, scale: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let u = move |units: f32| px(units * scale);
        let row = |boxes: Vec<Div>| div().flex().gap(u(8.)).children(boxes);
        div()
            .id("tags-fields")
            .flex_none()
            .w(u(FIELDS_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .gap(u(5.))
            .p(u(10.))
            .overflow_y_scroll()
            .track_scroll(&self.fields_scroll)
            .child(row(vec![
                self.field_box(Field::Track, scale, None, cx),
                self.field_box(Field::Disc, scale, None, cx),
                self.field_box(Field::Bpm, scale, None, cx),
            ]))
            .child(self.field_box(Field::Title, scale, None, cx))
            .child(self.field_box(Field::Artist, scale, None, cx))
            .child(self.field_box(Field::Album, scale, None, cx))
            .child(self.field_box(Field::AlbumArtist, scale, None, cx))
            .child(row(vec![
                self.field_box(Field::Year, scale, Some(110.), cx),
                self.field_box(Field::Genre, scale, None, cx),
            ]))
            .child(self.field_box(Field::Comment, scale, None, cx))
            .child(self.field_box(Field::Composer, scale, None, cx))
            .child(self.field_box(Field::Publisher, scale, None, cx))
            .child(self.field_box(Field::Lyrics, scale, None, cx))
    }

    /// The cover, and the buttons that change it (BS45). Dropping a picture
    /// file on it replaces the cover too.
    fn cover_block(&self, scale: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let u = move |units: f32| px(units * scale);
        let editable = self.editable().next().is_some();
        let view = self.cover_view();
        let picture = match view {
            // The room is taken before the picture is decoded, so what
            // stands beside it doesn't move.
            CoverView::One(_) => Some(
                div()
                    .flex_none()
                    .size(u(COVER_SIDE))
                    .children(
                        self.picture
                            .clone()
                            .map(|picture| img(picture).size_full().object_fit(ObjectFit::Contain)),
                    )
                    .into_any_element(),
            ),
            CoverView::Several => Some(
                div()
                    .text_size(u(11.))
                    .text_color(hsla(MUTED))
                    .child("Several covers")
                    .into_any_element(),
            ),
            CoverView::None => None,
        };
        let beside = self.found_cover_view(scale, cx);
        let can_remove = editable && view != CoverView::None;
        div()
            .id("tags-cover")
            .flex_none()
            .h(u(COVER_ROOM))
            .flex()
            .flex_col()
            .gap(u(6.))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(path) = paths.paths().iter().find(|path| is_picture_file(path)) {
                    this.replace_cover_from(path.clone(), cx);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .h(u(COVER_SIDE))
                    .flex()
                    .items_center()
                    .gap(u(12.))
                    .children(picture)
                    .children(beside),
            )
            .child(
                div()
                    .flex()
                    .gap(u(6.))
                    .child(
                        button_when(editable, "tags-cover-replace")
                            .label("Replace...")
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.choose_cover(cx))),
                    )
                    .child(
                        button_when(editable, "tags-cover-paste")
                            .label("Paste")
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.paste_cover(cx))),
                    )
                    .child(
                        button_when(can_remove, "tags-cover-remove")
                            .label("Remove")
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.remove_cover(cx))),
                    ),
            )
    }

    /// The candidates MusicBrainz knew, the chosen one marked.
    fn found_list(&self, scale: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let u = move |units: f32| px(units * scale);
        let Lookup::Found { candidates, chosen } = &self.lookup else {
            return div().into_any_element();
        };
        let rows: Vec<Stateful<Div>> = candidates
            .iter()
            .enumerate()
            .map(|(index, candidate)| {
                let row = div()
                    .id(("tags-found", index))
                    .flex_none()
                    .px(u(4.))
                    .py(u(2.))
                    .cursor_pointer()
                    .flex()
                    .gap(u(8.))
                    // Wraps: what tells two releases apart is at the end of the text.
                    .child(div().flex_1().min_w_0().child(candidate.label()))
                    .child(
                        div()
                            .flex_none()
                            .text_color(hsla(MUTED))
                            .child(candidate.source.label()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.pick(index, window, cx)));
                if index == *chosen {
                    row.bg(hsla(SELECTED))
                } else {
                    row.hover(|style| style.bg(hsla(HOVER)))
                }
            })
            .collect();
        div()
            .id("tags-found-list")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(u(1.))
            .pt(u(6.))
            .child(
                div()
                    .flex_none()
                    .text_color(hsla(MUTED))
                    .child("Found on MusicBrainz, pick one"),
            )
            // The rows scroll inside their own area, so a row is never cut
            // off by the window's edge.
            .child(
                div()
                    .id("tags-found-rows")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(u(1.))
                    .overflow_y_scroll()
                    .track_scroll(&self.found_scroll)
                    .children(rows),
            )
            .children(self.pick_note.clone().map(|note| {
                div()
                    .flex_none()
                    .pt(u(4.))
                    .text_color(hsla(MUTED))
                    .child(note)
            }))
            .children(
                (!self.offers.is_empty() || self.is_cover_offered()).then(|| {
                    div().flex_none().pt(u(4.)).child(
                        button("tags-use-all")
                            .label("Use all found values")
                            .xsmall()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.use_all_found(window, cx)),
                            ),
                    )
                }),
            )
            .into_any_element()
    }

    /// The cover, the properties of the file, read only and selectable
    /// (BS40), and what Find info found.
    fn side_column(&self, scale: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let u = move |units: f32| px(units * scale);
        let cover = self.cover_block(scale, cx);
        let found = self.found_list(scale, cx);
        let rows = side_rows(&self.targets).into_iter().map(|(label, value)| {
            div()
                .flex()
                .gap(u(8.))
                .child(
                    div()
                        .flex_none()
                        .w(u(LABEL_WIDTH))
                        .text_color(hsla(MUTED))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(gpui_kit::base::SelectableText::new(
                            ElementId::Name(format!("tags-side-{label}").into()),
                            value,
                        )),
                )
        });
        div()
            .id("tags-side")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(u(4.))
            .p(u(10.))
            .text_size(u(11.))
            .overflow_y_scroll()
            .child(cover)
            .children(rows)
            .child(found)
    }

    fn bottom_bar(&self, scale: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let u = move |units: f32| px(units * scale);
        let notice = self.bottom_line();
        let can_save = self.is_dirty() && !self.saving;
        let can_find = self.can_find() && !matches!(self.lookup, Lookup::Searching);
        let in_table = self.batch.is_some();
        let table_status = self.batch.as_ref().map(lookup_table::Batch::status);
        let buttons = if in_table {
            self.table_buttons(cx)
        } else {
            let save = button_when(can_save, "tags-save")
                .label("Save")
                .small()
                .primary()
                .on_click(cx.listener(|this, _, window, cx| this.save(false, window, cx)));
            let save = if can_save {
                save
            } else {
                save.tooltip("Nothing to save yet")
            };
            let find_label = if matches!(self.lookup, Lookup::Failed) {
                "Search again"
            } else {
                "Find info"
            };
            vec![
                button_when(can_find, "tags-find")
                    .label(find_label)
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.find_info(window, cx)))
                    .into_any_element(),
                save.into_any_element(),
                button("tags-close-button")
                    .label("Close")
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx)))
                    .into_any_element(),
            ]
        };
        let notice = if in_table {
            self.notice.clone().or(table_status)
        } else {
            notice
        };
        div()
            .flex_none()
            .w_full()
            .h(u(40.))
            .px(u(10.))
            .flex()
            .items_center()
            .gap(u(8.))
            .child(
                div()
                    .id("tags-notice")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(u(11.))
                    .text_color(hsla(if self.notice.is_some() { DANGER } else { MUTED }))
                    .children(notice),
            )
            .children(buttons)
    }
}

#[cfg(test)]
impl TagWindow {
    /// What the cover area shows: "none", "one", "several", or "new" for a
    /// cover typed in and not saved.
    pub(super) fn cover_kind(&self) -> &'static str {
        match (&self.cover_change, self.cover_view()) {
            (CoverChange::Replace(_), _) => "new",
            (_, CoverView::None) => "none",
            (_, CoverView::One(_)) => "one",
            (_, CoverView::Several) => "several",
        }
    }

    /// The picture the cover area draws.
    pub(super) fn drawn_cover(&self) -> Option<Picture> {
        self.picture.clone()
    }

    /// The small picture of the found cover offered or taken.
    pub(super) fn offered_picture(&self) -> Option<Picture> {
        self.covers.picture()
    }

    /// How many copies of cover bytes the window holds for its tracks.
    pub(super) fn cover_copies(&self) -> usize {
        self.targets
            .iter()
            .filter_map(|target| target.cover.as_ref().map(Arc::as_ptr))
            .collect::<HashSet<_>>()
            .len()
    }

    /// Set when the window is gone.
    pub(super) fn closed_flag(&self) -> Arc<AtomicBool> {
        self.closed.clone()
    }

    /// The fields the pick changed, in `accent` until Save.
    pub(super) fn changed_labels(&self) -> Vec<&'static str> {
        self.changed.iter().map(|field| field.label()).collect()
    }

    pub(super) fn pick_note_text(&self) -> Option<String> {
        self.pick_note.clone()
    }

    pub(super) fn find_button_label(&self) -> &'static str {
        if matches!(self.lookup, Lookup::Failed) {
            "Search again"
        } else {
            "Find info"
        }
    }

    pub(super) fn use_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.use_all_found(window, cx);
    }

    /// The offers beside the fields: field, found value, ticked.
    pub(super) fn offers_summary(&self) -> Vec<(String, String, bool)> {
        self.offers
            .iter()
            .map(|offer| {
                (
                    offer.field.label().to_string(),
                    offer.found.clone(),
                    offer.ticked,
                )
            })
            .collect()
    }

    /// The fields column as laid out: its height and how far its content
    /// reaches below it (0 when every field is in view).
    pub(super) fn fields_fit(&self) -> (f32, f32) {
        (
            f32::from(self.fields_scroll.bounds().size.height),
            f32::from(self.fields_scroll.max_offset().y),
        )
    }

    /// The candidate list as laid out: its bottom edge in the window, its
    /// height, how far its rows reach below it, and where it is scrolled.
    pub(super) fn found_fit(&self) -> (f32, f32, f32, f32) {
        let bounds = self.found_scroll.bounds();
        (
            f32::from(bounds.bottom()),
            f32::from(bounds.size.height),
            f32::from(self.found_scroll.max_offset().y),
            f32::from(self.found_scroll.offset().y),
        )
    }

    /// Show `candidates` as the found list, as a lookup would.
    pub(super) fn show_found(&mut self, candidates: Vec<Candidate>) {
        self.lookup = Lookup::Found {
            candidates,
            chosen: 0,
        };
    }

    /// The text of each listed candidate.
    pub(super) fn found_labels(&self) -> Vec<String> {
        match &self.lookup {
            Lookup::Found { candidates, .. } => candidates.iter().map(Candidate::label).collect(),
            _ => Vec::new(),
        }
    }

    /// How each listed candidate was found: "by sound" or "by name".
    pub(super) fn found_sources(&self) -> Vec<&'static str> {
        match &self.lookup {
            Lookup::Found { candidates, .. } => candidates
                .iter()
                .map(|candidate| candidate.source.label())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Which listed candidates are sure.
    pub(super) fn found_sure(&self) -> Vec<bool> {
        match &self.lookup {
            Lookup::Found { candidates, .. } => candidates.iter().map(|c| c.sure).collect(),
            _ => Vec::new(),
        }
    }

    /// Show the line a lookup has while the track's sound is fingerprinted.
    pub(super) fn show_listening(&mut self) {
        self.lookup = Lookup::Searching;
        self.lookup_listening = true;
    }

    pub(super) fn found_count(&self) -> usize {
        match &self.lookup {
            Lookup::Found { candidates, .. } => candidates.len(),
            _ => 0,
        }
    }

    pub(super) fn tick_offer(
        &mut self,
        index: usize,
        ticked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_offer(index, ticked, window, cx);
    }

    pub(super) fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// Type `text` into the box captioned `label`, as the user would.
    pub(super) fn type_into(
        &mut self,
        label: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slot = self
            .slots
            .iter()
            .find(|slot| slot.field.label() == label)
            .expect("a box with this caption");
        let field = slot.field;
        match &slot.control {
            Control::Line(state) => state.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx)
            }),
            Control::Text(state) => state.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx)
            }),
        }
        // Setting a value from code raises no change event, typing does.
        self.typed(field, cx);
    }

    pub(super) fn text_of(&self, label: &str, cx: &App) -> String {
        let slot = self
            .slots
            .iter()
            .find(|slot| slot.field.label() == label)
            .expect("a box with this caption");
        slot.control.text(cx)
    }

    /// The line at the bottom: a notice, or what can't be edited.
    pub(super) fn line(&self) -> Option<String> {
        self.bottom_line()
    }
}

/// A sentence with its first letter in capitals.
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl Render for TagWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = self.scale(cx);
        window.set_rem_size(px(16. * scale));
        let font = cx.theme().font_family.clone();
        let body = if self.batch.is_some() {
            self.results_view(scale, cx).into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(self.fields_column(scale, cx))
                .child(self.side_column(scale, cx))
                .into_any_element()
        };
        div()
            .id("tags-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_family(font)
            // A press elsewhere leaves the keys with an open question.
            .when(self.question.is_none(), |root| {
                root.track_focus(&self.focus_handle)
            })
            .key_context("TagWindow")
            .on_action(cx.listener(|this, _: &CloseBar, window, cx| this.request_close(window, cx)))
            .child(self.title_strip(scale, cx))
            .child(body)
            .child(self.bottom_bar(scale, cx))
            // The question holds everything under the title strip.
            .children(self.question.as_ref().map(|asked| {
                asked.view.update(cx, |question, _| question.scale = scale);
                div()
                    .absolute()
                    .top(px(STRIP_HEIGHT * scale))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .child(asked.view.clone())
            }))
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{
        Change, Edit, Field, Fields, FillPlan, Location, Shown, Target, TrackMeta, capitalize,
        found_fields, pick_summary, plan_fill, same_value, shown, side_rows,
    };
    use crate::media::Format;
    use std::path::PathBuf;

    fn titled(title: &str) -> Fields {
        Fields {
            title: Some(title.into()),
            artist: Some("Okean Elzy".into()),
            ..Fields::default()
        }
    }

    #[test]
    fn a_field_the_tracks_share_shows_its_value_and_one_they_differ_on_says_so() {
        let (first, second) = (titled("Obijmy"), titled("Druh"));
        let tracks = [&first, &second];
        assert_eq!(
            shown(Field::Artist, &tracks),
            Shown::Same("Okean Elzy".into())
        );
        assert_eq!(shown(Field::Title, &tracks), Shown::Several);
        assert_eq!(shown(Field::Genre, &tracks), Shown::Same(String::new()));
        assert_eq!(shown(Field::Title, &[]), Shown::Same(String::new()));
        let one_has_it = Fields::default();
        assert_eq!(shown(Field::Title, &[&first, &one_has_it]), Shown::Several);
    }

    #[test]
    fn typed_text_becomes_set_or_clear_and_numbers_must_be_numbers() {
        let mut edit = Edit::default();
        Field::Title.put(&mut edit, "  Obijmy  ").unwrap();
        Field::Genre.put(&mut edit, "   ").unwrap();
        Field::Track.put(&mut edit, " 7 ").unwrap();
        Field::Disc.put(&mut edit, "").unwrap();
        assert_eq!(edit.title, Change::Set("Obijmy".into()));
        assert_eq!(edit.genre, Change::Clear);
        assert_eq!(edit.track, Change::Set(7));
        assert_eq!(edit.disc, Change::Clear);
        assert_eq!(edit.album, Change::Keep, "untouched stays Keep");
        let error = Field::Bpm.put(&mut edit, "fast").unwrap_err();
        assert_eq!(error, "BPM must be a whole number");
        let mut lyrics = Edit::default();
        Field::Lyrics.put(&mut lyrics, "One\nTwo\n").unwrap();
        assert_eq!(lyrics.lyrics, Change::Set("One\nTwo".into()));
    }

    fn target(name: &str, meta: TrackMeta, size: u64) -> Target {
        Target {
            id: 1,
            location: Location::File(PathBuf::from(format!("D:/Music/{name}"))),
            meta,
            refusal: None,
            fields: Fields::default(),
            cover: None,
            size: Some(size),
            gone: false,
            gain: (Some("-6.2 dB".into()), None),
        }
    }

    #[test]
    fn one_track_lists_its_properties_and_several_list_what_they_add_up_to() {
        let meta = TrackMeta {
            format: Some(Format::Flac),
            bit_depth: Some(24),
            kbps: Some(912),
            sample_rate: Some(96_000),
            channels: Some(2),
            duration: Some(211.),
            ..TrackMeta::default()
        };
        let one = [target("a.flac", meta.clone(), 5_000_000)];
        let labels: Vec<_> = side_rows(&one).iter().map(|(label, _)| *label).collect();
        assert_eq!(
            labels,
            [
                "File",
                "Format",
                "Bitrate",
                "Sample rate",
                "Channels",
                "Length",
                "Size",
                "ReplayGain track"
            ]
        );
        assert_eq!(side_rows(&one)[1].1, "FLAC 24 bit");
        let two = [
            target("a.flac", meta.clone(), 1_000),
            target("b.flac", meta, 2_000),
        ];
        let rows = side_rows(&two);
        assert_eq!(rows[0], ("Tracks", "2".to_string()));
        assert!(
            rows.iter()
                .any(|(label, value)| *label == "Format" && value == "FLAC")
        );
        assert!(rows.iter().any(|(label, _)| *label == "Length"));
    }

    #[test]
    fn a_window_with_nothing_to_edit_gives_the_reason_a_capital() {
        assert_eq!(capitalize("a station has no file"), "A station has no file");
        assert_eq!(capitalize(""), "");
    }

    fn texts(pairs: &[(Field, &str)]) -> Vec<(Field, String)> {
        pairs.iter().map(|(f, t)| (*f, t.to_string())).collect()
    }

    #[test]
    fn found_values_fill_empty_fields_and_are_offered_for_different_ones() {
        let current = texts(&[
            (Field::Title, "Obijmy"),
            (Field::Artist, "Kalyna Drift"),
            (Field::Album, ""),
            (Field::Genre, "  "),
        ]);
        let found = texts(&[
            (Field::Title, "obijmy"),
            (Field::Artist, "Okean Elzy"),
            (Field::Album, "Gloria"),
            (Field::Genre, "rock"),
            (Field::Year, "2005"),
            (Field::Comment, "  "),
        ]);
        assert_eq!(
            plan_fill(&current, &found),
            FillPlan {
                fill: texts(&[
                    (Field::Album, "Gloria"),
                    (Field::Genre, "rock"),
                    (Field::Year, "2005")
                ]),
                offer: vec![(
                    Field::Artist,
                    "Okean Elzy".to_string(),
                    "Kalyna Drift".to_string()
                )],
            },
            "the same title in another case changes nothing; empty found values are skipped"
        );
    }

    #[test]
    fn a_candidate_names_its_fields() {
        use crate::lookup::musicbrainz::{Candidate, Release};
        let candidate = Candidate {
            title: "Obijmy".into(),
            artist: "Okean Elzy".into(),
            length: None,
            release: Some(Release {
                title: "Gloria".into(),
                year: Some("2005".into()),
                artist: Some("Okean Elzy".into()),
                track: Some(3),
                tracks: Some(12),
                disc: Some(1),
                genre: Some("rock".into()),
                ..Default::default()
            }),
            score: 0.9,
            ..Default::default()
        };
        let found = found_fields(&candidate);
        let of = |field: Field| {
            found
                .iter()
                .find(|(f, _)| *f == field)
                .map(|(_, t)| t.as_str())
        };
        assert_eq!(of(Field::Album), Some("Gloria"));
        assert_eq!(of(Field::Track), Some("3"));
        assert_eq!(of(Field::Disc), Some("1"));
        assert_eq!(of(Field::AlbumArtist), Some("Okean Elzy"));
        let bare = Candidate {
            release: None,
            ..candidate
        };
        assert_eq!(found_fields(&bare).len(), 2, "no release: title and artist");
    }

    #[test]
    fn the_line_after_a_pick_says_what_it_did_in_singular_and_plural() {
        assert_eq!(
            pick_summary(2, 3),
            "Filled 2 empty fields. 3 fields have other values: tick Found to use them."
        );
        assert_eq!(
            pick_summary(1, 1),
            "Filled 1 empty field. 1 field has another value: tick Found to use it."
        );
        assert_eq!(pick_summary(3, 0), "Filled 3 empty fields.");
        assert_eq!(pick_summary(1, 0), "Filled 1 empty field.");
        assert_eq!(
            pick_summary(0, 2),
            "2 fields have other values: tick Found to use them."
        );
        assert_eq!(
            pick_summary(0, 0),
            "Nothing new: these values are already in the fields."
        );
    }

    #[test]
    fn a_found_year_is_the_same_as_the_year_of_a_fuller_date() {
        assert!(same_value(Field::Year, "2008-06-03", "2008"));
        assert!(same_value(Field::Year, "2008", "2008"));
        assert!(!same_value(Field::Year, "2009-06-03", "2008"));
        assert!(
            !same_value(Field::Year, "20080", "2008"),
            "not a date of that year"
        );
        assert!(
            !same_value(Field::Title, "2008-06-03", "2008"),
            "only the year"
        );
        let current = texts(&[(Field::Year, "2008-06-03"), (Field::Genre, "rock")]);
        let found = texts(&[(Field::Year, "2008"), (Field::Genre, "Rock")]);
        assert_eq!(
            plan_fill(&current, &found),
            FillPlan {
                fill: Vec::new(),
                offer: Vec::new()
            },
            "nothing to offer"
        );
    }
}
