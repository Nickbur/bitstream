//! What a file says about itself: tags and stream properties, read with
//! `lofty`, and with FFmpeg for the files lofty can't read (WMA, DSD,
//! Matroska and other video containers). Tracker modules, chip and game
//! music and MIDI files are read by the library that plays them, one song
//! at a time when a file holds several (spec 6, 10). The engine's own
//! stream info replaces the properties once a track plays (spec 3).

use crate::audio::{Probe, SongTags, StreamInfo};
use lofty::config::ParseOptions;
use lofty::file::FileType;
use lofty::prelude::*;
use lofty::tag::{ItemKey, Tag};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The audio format, as the stream info names it. Saved by that name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Mp3,
    Aac,
    Alac,
    Flac,
    Vorbis,
    Wav,
    /// Any other format, by its name in `format::OTHER_FORMATS`.
    Other(&'static str),
}

/// The other formats that lose nothing, so their bit depth shows.
const LOSSLESS_OTHER: [&str; 9] = [
    "AIFF",
    "APE",
    "DTS-HD MA",
    "MLP",
    "PCM",
    "TTA",
    "TrueHD",
    "WavPack",
    "WMA Lossless",
];

impl Format {
    /// Lossless formats show their bit depth ("FLAC 24 bit").
    pub fn is_lossless(self) -> bool {
        match self {
            Format::Alac | Format::Flac | Format::Wav => true,
            Format::Other(name) => LOSSLESS_OTHER.contains(&name),
            _ => false,
        }
    }
}

impl Serialize for Format {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Format {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Format, D::Error> {
        String::deserialize(deserializer).map(|name| Format::from_name(&name))
    }
}

/// What a caller from outside can choose music by and the window doesn't
/// show (spec 8.1).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct About {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    /// As the file has it: "2008" or "2008-06-03".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bpm: Option<u32>,
}

/// Tags and stream properties of one file. Every field may be missing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackMeta {
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
    /// The track's number on its album, from the tags: the track-change
    /// card shows it before the title (spec 2, G9).
    pub track: Option<u32>,
    /// Length in seconds.
    pub duration: Option<f64>,
    pub kbps: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
    pub channels: Option<u8>,
    pub format: Option<Format>,
    /// None when the file was never asked: a playlist saved before the
    /// player kept it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub about: Option<About>,
}

/// The stream info's format for lofty's file type. An MPEG-4 file holds AAC
/// or ALAC: the one with a bit depth is the lossless one.
fn format_of(file_type: FileType, bit_depth: Option<u8>) -> Format {
    match file_type {
        FileType::Mpeg => Format::Mp3,
        FileType::Aac => Format::Aac,
        FileType::Mp4 if bit_depth.is_some() => Format::Alac,
        FileType::Mp4 => Format::Aac,
        FileType::Flac => Format::Flac,
        FileType::Vorbis => Format::Vorbis,
        FileType::Wav => Format::Wav,
        FileType::Aiff => Format::Other("AIFF"),
        FileType::Ape => Format::Other("APE"),
        FileType::Dff | FileType::Dsf => Format::Other("DSD"),
        FileType::Mpc => Format::Other("Musepack"),
        FileType::Opus => Format::Other("Opus"),
        FileType::Speex => Format::Other("Speex"),
        FileType::WavPack => Format::Other("WavPack"),
        _ => Format::Other("Audio"),
    }
}

/// A tag value with surrounding blanks removed; an empty one counts as none.
fn clean(value: Option<std::borrow::Cow<'_, str>>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// `meta` with the stream info the decoder found: format, bit depth,
/// bitrate, rate and channels as it sees them; a length only where none was
/// known (a CUE track's is its part of the file).
pub fn with_stream(meta: &TrackMeta, info: &StreamInfo) -> TrackMeta {
    let mut meta = meta.clone();
    if let Some(name) = info.format {
        meta.format = Some(Format::from_name(name));
        meta.bit_depth = info.bit_depth;
    }
    meta.kbps = info.kbps.or(meta.kbps);
    meta.sample_rate = info.sample_rate.or(meta.sample_rate);
    meta.channels = info.channels.or(meta.channels);
    meta.duration = meta.duration.or(info.duration);
    meta
}

/// A tag FFmpeg found, by its name in FFmpeg's metadata.
fn probe_tag(probe: &Probe, key: &str) -> Option<String> {
    probe
        .tags
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
}

/// "3", "3/12": the number before the slash, and the total after it.
fn numbered(text: &str) -> (Option<u32>, Option<u32>) {
    let mut parts = text.split('/').map(|part| part.trim().parse().ok());
    (
        parts.next().flatten().filter(|&n| n > 0),
        parts.next().flatten().filter(|&n| n > 0),
    )
}

/// What FFmpeg found in a file lofty can't read.
fn from_probe(probe: &Probe) -> TrackMeta {
    let meta = TrackMeta {
        artist: probe_tag(probe, "artist").or_else(|| probe_tag(probe, "album_artist")),
        title: probe_tag(probe, "title"),
        album: probe_tag(probe, "album"),
        track: probe_tag(probe, "track").and_then(|track| numbered(&track).0),
        about: Some(About {
            genre: probe_tag(probe, "genre"),
            year: probe_tag(probe, "date").or_else(|| probe_tag(probe, "year")),
            bpm: None,
        }),
        ..TrackMeta::default()
    };
    with_stream(&meta, &probe.info)
}

/// The pictures the track-change card looks for next to a track, in order
/// (spec 2, BS32): `cover`, then `folder`, JPEG before PNG within each.
pub fn cover_files(track: &Path) -> Vec<PathBuf> {
    let Some(folder) = track.parent() else {
        return Vec::new();
    };
    ["cover.jpg", "folder.jpg", "cover.png", "folder.png"]
        .iter()
        .map(|name| folder.join(name))
        .collect()
}

/// The track's cover for the card (spec 2, BS32): the front cover embedded
/// in the file (else the first picture it has), or the first of
/// [`cover_files`] there is. None for a file with neither.
pub fn cover(track: &Path) -> Option<Vec<u8>> {
    embedded_cover(track).or_else(|| {
        cover_files(track)
            .into_iter()
            .find_map(|file| std::fs::read(file).ok())
    })
}

fn embedded_cover(track: &Path) -> Option<Vec<u8>> {
    let mut file = lofty::read_from_path(track).ok()?;
    lift_ape_pictures(&mut file);
    front_picture(&file).map(|picture| picture.data().to_vec())
}

/// lofty keeps the pictures of an APE tag as items it doesn't name, out of
/// sight of the tag's pictures: move them there, so a cover in .ape, .wv,
/// .mpc or an MP3's APE tag is read and replaced like any other.
pub fn lift_ape_pictures(file: &mut lofty::file::TaggedFile) {
    use lofty::ape::APE_PICTURE_TYPES;
    use lofty::picture::Picture;
    use lofty::tag::{ItemValue, TagType};
    let Some(tag) = file.tag_mut(TagType::Ape) else {
        return;
    };
    let mut pictures = Vec::new();
    let mut lifted = through_ape(tag, |ape| {
        for key in APE_PICTURE_TYPES {
            let held = ape.get(key).and_then(|item| match item.value() {
                ItemValue::Binary(bytes) => Picture::from_ape_bytes(key, bytes).ok(),
                _ => None,
            });
            if let Some(picture) = held {
                ape.remove(key);
                pictures.push(picture);
            }
        }
    });
    if pictures.is_empty() {
        return;
    }
    for picture in pictures {
        lifted.push_picture(picture);
    }
    *tag = lifted;
}

/// Before a write: lofty's writer passes over the pictures of an APE tag, so
/// they go back to being the items [`lift_ape_pictures`] made them from.
pub fn lower_ape_pictures(file: &mut lofty::file::TaggedFile) {
    use lofty::tag::TagType;
    if let Some(tag) = file.tag_mut(TagType::Ape)
        && tag.picture_count() > 0
    {
        *tag = through_ape(tag, |_| {});
    }
}

/// `tag` taken through its APE form, where pictures are items, and back. Its
/// text items are set aside: the conversion would join those that share a
/// name.
fn through_ape(tag: &Tag, change: impl FnOnce(&mut lofty::ape::ApeTag)) -> Tag {
    let mut rest = tag.clone();
    rest.retain(|_| false);
    let mut ape = lofty::ape::ApeTag::from(rest);
    change(&mut ape);
    let mut back = Tag::from(ape);
    for item in tag.items() {
        back.push(item.clone());
    }
    back
}

/// The picture a file shows as its cover: the front cover, else the first
/// picture it has. The tag editor reads the same one (spec 6.1).
pub fn front_picture(file: &lofty::file::TaggedFile) -> Option<&lofty::picture::Picture> {
    use lofty::picture::PictureType;
    let mut pictures = file.tags().iter().flat_map(|tag| tag.pictures());
    let first = pictures.next()?;
    std::iter::once(first)
        .chain(pictures)
        .find(|picture| picture.pic_type() == PictureType::CoverFront)
        .or(Some(first))
}

/// What a song's decoder found in it. A song of a file that holds several
/// takes its place in the file as its number (the card shows it, spec 2).
fn from_song(song: &SongTags) -> TrackMeta {
    let meta = TrackMeta {
        artist: song.artist.clone(),
        title: song.title.clone(),
        album: song.album.clone(),
        track: song.song.map(|n| n + 1),
        ..TrackMeta::default()
    };
    with_stream(&meta, &song.info)
}

/// A file's songs with their tags and properties: one for most files, one
/// per song for a file that holds several (a game's soundtrack, a module's
/// subsongs), each with its place in the file. A file of no type the player
/// knows that FFmpeg can't read either gets a try with vgmstream, by its
/// contents.
pub fn read_songs(path: &Path) -> Vec<(Option<u32>, TrackMeta)> {
    let listed = |songs: Vec<SongTags>| -> Vec<(Option<u32>, TrackMeta)> {
        songs
            .iter()
            .map(|song| (song.song, from_song(song)))
            .collect()
    };
    if let Some(songs) = crate::audio::describe(path).filter(|songs| !songs.is_empty()) {
        return listed(songs);
    }
    let meta = read_tags(path);
    if meta == TrackMeta::default()
        && crate::audio::Kind::of(path) == crate::audio::Kind::Ffmpeg
        && let Some(songs) =
            crate::audio::describe_by_contents(path).filter(|songs| !songs.is_empty())
    {
        return listed(songs);
    }
    vec![(None, meta)]
}

/// Read a file's tags and properties: its first song's for a file that
/// holds several.
pub fn read(path: &Path) -> TrackMeta {
    read_songs(path)
        .into_iter()
        .next()
        .map(|(_, meta)| meta)
        .unwrap_or_default()
}

/// Read a file's tags and properties: with lofty, or with FFmpeg for a file
/// lofty can't open. One neither reads gives empty metadata, logged, never
/// an error: the playlist still lists it.
fn read_tags(path: &Path) -> TrackMeta {
    let file = match lofty::read_from_path(path) {
        Ok(file) => file,
        Err(e) => {
            if let Some(probe) = crate::audio::probe(path) {
                return from_probe(&probe);
            }
            log::info!("no tags read from {}: {e}", path.display());
            return TrackMeta::default();
        }
    };
    let properties = file.properties();
    let duration = properties.duration().as_secs_f64();
    let bit_depth = properties.bit_depth();
    let tag = file.primary_tag().or_else(|| file.first_tag());
    TrackMeta {
        artist: tag.and_then(|t| clean(t.artist())),
        title: tag.and_then(|t| clean(t.title())),
        album: tag.and_then(|t| clean(t.album())),
        track: tag.and_then(|t| t.track()).filter(|&n| n > 0),
        duration: (duration > 0.).then_some(duration),
        kbps: properties.audio_bitrate().filter(|&k| k > 0),
        sample_rate: properties.sample_rate().filter(|&r| r > 0),
        bit_depth,
        channels: properties.channels().filter(|&c| c > 0),
        format: Some(format_of(file.file_type(), bit_depth)),
        about: Some(tag.map(about_of).unwrap_or_default()),
    }
}

fn about_of(tag: &Tag) -> About {
    let text = |keys: &[ItemKey]| {
        keys.iter()
            .find_map(|&key| clean(tag.get_string(key).map(std::borrow::Cow::Borrowed)))
    };
    About {
        genre: text(&[ItemKey::Genre]),
        year: text(&[ItemKey::RecordingDate, ItemKey::Year]),
        // "128" or "127.94".
        bpm: text(&[ItemKey::IntegerBpm, ItemKey::Bpm])
            .and_then(|bpm| bpm.parse::<f64>().ok())
            .map(|bpm| bpm.round() as u32)
            .filter(|&bpm| bpm > 0),
    }
}

/// Only what [`About`] holds, for a track whose other tags the playlist has:
/// faster than [`read`], since neither the sound nor the cover is looked at.
/// None when the file is gone, so it is asked again another time.
pub fn about(path: &Path) -> Option<About> {
    if !path.exists() {
        return None;
    }
    let options = ParseOptions::new()
        .read_properties(false)
        .read_cover_art(false);
    let file = lofty::probe::Probe::open(path)
        .and_then(|probe| Ok(probe.options(options).guess_file_type()?))
        .and_then(lofty::probe::Probe::read);
    Some(match file {
        Ok(file) => file
            .primary_tag()
            .or_else(|| file.first_tag())
            .map(about_of)
            .unwrap_or_default(),
        Err(_) => read(path).about.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_types_map_to_the_names_people_know() {
        assert_eq!(format_of(FileType::Mpeg, None), Format::Mp3);
        assert_eq!(format_of(FileType::Mp4, None), Format::Aac);
        assert_eq!(format_of(FileType::Mp4, Some(16)), Format::Alac);
        assert_eq!(format_of(FileType::Opus, None), Format::Other("Opus"));
        assert!(Format::Flac.is_lossless() && Format::Wav.is_lossless());
        assert!(!Format::Mp3.is_lossless() && !Format::Vorbis.is_lossless());
    }

    /// Every name the engine gives a codec is a format the playlist can
    /// save and read back, and the lossless ones show their bit depth.
    #[test]
    fn the_engines_codec_names_are_formats() {
        for name in crate::audio::codec_names()
            .into_iter()
            .chain(crate::audio::format_names())
        {
            let format = Format::from_name(name);
            assert_eq!(format.name(), name, "{name} is known");
        }
        for lossless in [
            "WavPack",
            "TTA",
            "WMA Lossless",
            "TrueHD",
            "DTS-HD MA",
            "AIFF",
        ] {
            assert!(Format::from_name(lossless).is_lossless(), "{lossless}");
        }
        for lossy in ["WMA", "E-AC3", "DTS", "Opus", "DSD"] {
            assert!(!Format::from_name(lossy).is_lossless(), "{lossy}");
        }
    }

    #[test]
    fn the_decoders_stream_info_replaces_what_the_tags_said() {
        let tagged = TrackMeta {
            title: Some("Obijmy".into()),
            duration: Some(245.),
            kbps: Some(320),
            bit_depth: Some(16),
            format: Some(Format::Mp3),
            ..TrackMeta::default()
        };
        let info = StreamInfo {
            format: Some("FLAC"),
            bit_depth: Some(24),
            kbps: None,
            sample_rate: Some(96_000),
            channels: Some(2),
            duration: Some(246.1),
            station: None,
        };
        let merged = with_stream(&tagged, &info);
        assert_eq!(merged.format, Some(Format::Flac));
        assert_eq!(merged.bit_depth, Some(24));
        assert_eq!(merged.kbps, Some(320), "kept when the decoder has none");
        assert_eq!(merged.sample_rate, Some(96_000));
        assert_eq!(merged.duration, Some(245.), "the known length stays");
        assert_eq!(merged.title.as_deref(), Some("Obijmy"));
    }

    /// WMA is one of the formats lofty doesn't read: FFmpeg gives its tags,
    /// length and stream for the playlist row and the file info panel.
    #[test]
    fn ffmpeg_reads_what_lofty_cannot() {
        let path = crate::audio::fixtures::make(
            "media.wma",
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100:duration=1",
                "-c:a",
                "wmav2",
                "-metadata",
                "title=Obijmy",
                "-metadata",
                "artist=Okean Elzy",
                "-metadata",
                "track=3/12",
                "-metadata",
                "date=2005-03-01",
            ],
        );
        let meta = read(&path);
        assert_eq!(meta.title.as_deref(), Some("Obijmy"));
        assert_eq!(meta.artist.as_deref(), Some("Okean Elzy"));
        assert_eq!(meta.track, Some(3));
        assert_eq!(meta.format, Some(Format::Other("WMA")));
        assert!(
            meta.duration.is_some_and(|d| (d - 1.).abs() < 0.1),
            "{meta:?}"
        );
        assert_eq!(numbered("7"), (Some(7), None));
        assert_eq!(numbered("0/0"), (None, None));
    }

    #[test]
    fn blank_tags_count_as_missing() {
        assert_eq!(clean(Some("  Obijmy ".into())), Some("Obijmy".into()));
        assert_eq!(clean(Some("   ".into())), None);
        assert_eq!(clean(None), None);
    }

    #[test]
    fn a_wav_file_reports_its_stream() {
        let path = crate::audio::test_wav(48_000, 2, 0.5);
        let meta = read(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(meta.format, Some(Format::Wav));
        assert_eq!(meta.sample_rate, Some(48_000));
        assert_eq!(meta.channels, Some(2));
        assert_eq!(meta.bit_depth, Some(16));
        let duration = meta.duration.unwrap();
        assert!((duration - 0.5).abs() < 0.01, "{duration}");
        assert_eq!(meta.title, None, "no tags");
    }

    #[test]
    fn the_card_looks_for_cover_then_folder_pictures_next_to_the_track() {
        let files = cover_files(Path::new("D:/Music/Gloria/02 Druh.flac"));
        let names: Vec<_> = files
            .iter()
            .map(|file| file.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["cover.jpg", "folder.jpg", "cover.png", "folder.png"]
        );
        assert!(
            files
                .iter()
                .all(|file| file.parent() == Some(Path::new("D:/Music/Gloria")))
        );
    }

    #[test]
    fn an_embedded_front_cover_goes_before_the_folder_s_pictures() {
        use lofty::config::WriteOptions;
        use lofty::picture::{Picture, PictureType};
        use lofty::tag::{Tag, TagType};
        let folder = std::env::temp_dir().join(format!("bitstream-cover-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let wav = crate::audio::test_wav(8_000, 1, 0.1);
        let track = folder.join("track.wav");
        std::fs::rename(&wav, &track).unwrap();
        // Nothing yet: no cover.
        assert_eq!(cover(&track), None);
        // A folder picture: the PNG is found when there is no JPEG.
        std::fs::write(folder.join("folder.png"), b"folder png").unwrap();
        std::fs::write(folder.join("cover.png"), b"cover png").unwrap();
        assert_eq!(cover(&track).as_deref(), Some(&b"cover png"[..]));
        // An embedded front cover wins over the folder, and over a back one.
        let mut tag = Tag::new(TagType::Id3v2);
        tag.push_picture(
            Picture::unchecked(b"back".to_vec())
                .pic_type(PictureType::CoverBack)
                .build(),
        );
        tag.push_picture(
            Picture::unchecked(b"front".to_vec())
                .pic_type(PictureType::CoverFront)
                .build(),
        );
        tag.save_to_path(&track, WriteOptions::default()).unwrap();
        let found = cover(&track);
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(found.as_deref(), Some(&b"front"[..]));
    }

    #[test]
    fn an_unreadable_file_has_no_metadata() {
        let path = std::env::temp_dir().join(format!("bitstream-junk-{}.mp3", std::process::id()));
        std::fs::write(&path, b"not audio at all").unwrap();
        let meta = read(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(meta, TrackMeta::default());
    }
}
