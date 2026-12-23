//! Turning what the user picked, dropped or passed on the command line into
//! playlist entries (spec 6, 8): audio files, folders with all their
//! subfolders, CUE sheets and playlist files. The tracks are found at once
//! (names only) and handed over in portions as the walk goes, so the rows
//! show while a big folder is still being walked; each file's tags and
//! length are read afterwards, in the background (`reader`), and fill the
//! rows in (spec 6, BS49). A CUE sheet is read when it is found: it is
//! quick. A file that holds several songs becomes one entry per song once
//! its tags are read.

use super::cue::{self, Sheet};
use super::listfile::{self, Kind};
use super::{Entry, Location};
use crate::media::{self, TrackMeta};
use crate::text;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;

/// The extensions a CUE sheet's album file may have once converted.
pub const CUE_AUDIO: [&str; 7] = ["flac", "ape", "wv", "wav", "tta", "m4a", "mp3"];

/// Folders this deep below the one chosen are not entered.
const MAX_DEPTH: usize = 32;

/// Marks the temporary copy a tag write goes through (`crate::tags`).
pub const TEMP_MARK: &str = ".bitstream-tags";

/// A tag write's copy: while it is written, or left by a crash. It looks like
/// audio by its extension and is no track of the user's.
pub fn is_temp_copy(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.') && name.contains(TEMP_MARK))
}

/// The most tracks handed over in one portion, and the longest a portion is
/// held back while the walk goes on.
const PORTION: usize = 200;
const PORTION_EVERY: std::time::Duration = std::time::Duration::from_millis(60);

/// How far a made-up add has got (the debug scenarios'): `done` of `total`.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// A file of a format the player plays (spec 10), by its extension: what
/// "Add folder" picks up.
pub fn is_audio(path: &Path) -> bool {
    let extension = extension(path);
    crate::audio::extensions().any(|known| known == extension)
}

fn is_cue(path: &Path) -> bool {
    extension(path) == "cue"
}

/// A track found, before its tags are read.
enum Found {
    /// A file, with the title and length a playlist file gave for it.
    File {
        path: PathBuf,
        title: Option<String>,
        duration: Option<f64>,
    },
    /// The tracks of one file of a CUE sheet.
    Cue {
        audio: PathBuf,
        sheet_path: PathBuf,
        sheet: Sheet,
        file: usize,
    },
    Stream {
        url: String,
        title: Option<String>,
    },
}

/// Tracks found, handed over in portions.
struct Walk<'a> {
    found: Vec<Found>,
    /// The folders walked for the path in hand, links resolved: a link back
    /// up the tree would loop.
    visited: HashSet<PathBuf>,
    emit: &'a mut dyn FnMut(Vec<Found>),
    last: std::time::Instant,
}

impl Walk<'_> {
    fn push(&mut self, item: Found) {
        self.found.push(item);
        if self.found.len() >= PORTION || self.last.elapsed() >= PORTION_EVERY {
            self.flush();
        }
    }

    fn extend(&mut self, items: Vec<Found>) {
        for item in items {
            self.push(item);
        }
    }

    fn flush(&mut self) {
        self.last = std::time::Instant::now();
        if !self.found.is_empty() {
            (self.emit)(std::mem::take(&mut self.found));
        }
    }
}

/// Walk what the user chose and hand its tracks over, in order and in
/// portions, as entries whose tags are not read yet (BS49).
pub fn walk(paths: Vec<PathBuf>, emit: &mut dyn FnMut(Vec<Entry>)) {
    let mut deliver = |found: Vec<Found>| {
        let entries: Vec<Entry> = found.into_iter().flat_map(provisional).collect();
        emit(entries);
    };
    let mut walk = Walk {
        found: Vec::new(),
        visited: HashSet::new(),
        emit: &mut deliver,
        last: std::time::Instant::now(),
    };
    for path in paths {
        walk.visited.clear();
        find(&path, true, 0, &mut walk);
    }
    walk.flush();
}

/// The entries for what the user chose, in order, with their tags read: the
/// walk and the reading in one go, for what has no window to show rows in.
#[cfg(any(test, debug_assertions))]
pub fn expand(paths: Vec<PathBuf>) -> Vec<Entry> {
    let mut entries = Vec::new();
    walk(paths, &mut |portion| entries.extend(portion));
    entries
        .into_iter()
        .flat_map(|entry| {
            if !entry.unread {
                return vec![entry];
            }
            let songs = entry.location.file().map(read_songs).unwrap_or_default();
            finish(entry, songs)
        })
        .collect()
}

fn find(path: &Path, chosen: bool, depth: usize, found: &mut Walk) {
    if is_temp_copy(path) && !path.is_dir() {
        return;
    }
    if path.is_dir() {
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if depth < MAX_DEPTH && found.visited.insert(real) {
            find_in_folder(path, depth, found);
        }
    } else if is_cue(path) {
        found.extend(cue_tracks(path));
    } else if Kind::of(path).is_some() {
        if chosen {
            find_in_list(path, found);
        }
    } else if chosen || is_audio(path) {
        found.push(Found::File {
            path: path.to_path_buf(),
            title: None,
            duration: None,
        });
    }
}

/// A folder's tracks: its CUE sheets, then the audio files no sheet covers,
/// then its subfolders, each in natural order.
fn find_in_folder(dir: &Path, depth: usize, found: &mut Walk) {
    let Ok(read) = std::fs::read_dir(dir) else {
        log::info!("cannot read the folder {}", dir.display());
        return;
    };
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        // Through links: a linked folder or a Windows junction is a folder.
        if path.is_dir() {
            folders.push(path);
        } else {
            files.push(path);
        }
    }
    let by_name = |a: &PathBuf, b: &PathBuf| {
        super::natural_cmp(
            &a.file_name().unwrap_or_default().to_string_lossy(),
            &b.file_name().unwrap_or_default().to_string_lossy(),
        )
    };
    files.sort_by(by_name);
    folders.sort_by(by_name);

    let mut covered = HashSet::new();
    for sheet in files.iter().filter(|path| is_cue(path)) {
        for track in cue_tracks(sheet) {
            // A file the sheet has no track for comes with the others below.
            if let Found::Cue { audio, .. } = &track {
                covered.insert(audio.clone());
                found.push(track);
            }
        }
    }
    for file in files
        .iter()
        .filter(|path| is_audio(path) && !is_temp_copy(path) && !covered.contains(*path))
    {
        found.push(Found::File {
            path: file.clone(),
            title: None,
            duration: None,
        });
    }
    for folder in folders {
        find(&folder, false, depth + 1, found);
    }
}

/// One `Found::Cue` per file of the sheet that exists on the disk; a file
/// with no track in the sheet is a plain `Found::File`.
fn cue_tracks(sheet_path: &Path) -> Vec<Found> {
    let Ok(bytes) = std::fs::read(sheet_path) else {
        log::info!("cannot read {}", sheet_path.display());
        return Vec::new();
    };
    let sheet = cue::parse(&text::decode(&bytes));
    let dir = sheet_path.parent().unwrap_or(Path::new(""));
    let stem = sheet_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    (0..sheet.files.len())
        .filter_map(|file| {
            let audio = cue::resolve(dir, &stem, &sheet.files[file].name, Path::exists)?;
            if sheet.files[file].tracks.is_empty() {
                return Some(Found::File {
                    path: audio,
                    title: None,
                    duration: None,
                });
            }
            Some(Found::Cue {
                audio,
                sheet_path: sheet_path.to_path_buf(),
                sheet: sheet.clone(),
                file,
            })
        })
        .collect()
}

fn find_in_list(path: &Path, found: &mut Walk) {
    let items = match listfile::read(path) {
        Ok(items) => items,
        Err(e) => {
            log::info!("{e:#}");
            return;
        }
    };
    for item in items {
        match item.location {
            Location::Url(url) => found.push(Found::Stream {
                url,
                title: item.title,
            }),
            Location::File(file) if is_cue(&file) => found.extend(cue_tracks(&file)),
            // A folder is not a track: deleting its row from disk would take
            // everything in it. A missing file stays a row.
            Location::File(file) if file.is_dir() || is_temp_copy(&file) => {}
            Location::File(file) => found.push(Found::File {
                path: file,
                title: item.title,
                duration: item.duration,
            }),
        }
    }
}

/// An internet radio entry (spec 6): it keeps its address and any title.
pub fn stream(url: String, title: Option<String>) -> Entry {
    let meta = TrackMeta {
        title,
        ..TrackMeta::default()
    };
    Entry::new(Location::Url(url), meta)
}

/// What reading a file's tags gives: one tag set, or one per song for a file
/// that holds several (a game's soundtrack, a module's subsongs).
#[cfg(any(test, debug_assertions))]
pub fn read_songs(path: &Path) -> Vec<(Option<u32>, TrackMeta)> {
    media::read_songs(path)
}

/// An entry before its tags are read: its name is the file's, and what a
/// playlist file said about it is all it knows. A CUE sheet's tracks and a
/// station are complete at once.
fn provisional(found: Found) -> Vec<Entry> {
    match found {
        Found::File {
            path,
            title,
            duration,
        } => {
            let meta = TrackMeta {
                title,
                duration,
                ..TrackMeta::default()
            };
            let mut entry = Entry::new(Location::File(path), meta);
            entry.unread = true;
            vec![entry]
        }
        Found::Cue {
            audio,
            sheet_path,
            sheet,
            file,
        } => {
            let mut entries = cue_entries(&audio, &sheet, file, &media::read(&audio));
            for entry in &mut entries {
                entry.sheet = Some(sheet_path.clone());
            }
            entries
        }
        Found::Stream { url, title } => vec![stream(url, title)],
    }
}

/// The entry with its tags read: `songs` from [`read_songs`]. A title the
/// playlist file gave stays for a file with no tags of its own, and so does
/// its length. A file of several songs becomes one entry per song.
pub fn finish(entry: Entry, songs: Vec<(Option<u32>, TrackMeta)>) -> Vec<Entry> {
    let listed = entry.meta.clone();
    let Location::File(path) = entry.location.clone() else {
        return vec![entry];
    };
    let mut entries: Vec<Entry> = match songs.as_slice() {
        [(None, meta)] => {
            let mut meta = meta.clone();
            if meta.title.is_none() && meta.artist.is_none() {
                meta.title = listed.title.clone();
            }
            meta.duration = meta.duration.or(listed.duration);
            vec![Entry::new(Location::File(path.clone()), meta)]
        }
        _ => songs
            .into_iter()
            .map(|(song, meta)| {
                let mut entry = Entry::new(Location::File(path.clone()), meta);
                entry.song = song;
                entry
            })
            .collect(),
    };
    if entries.is_empty() {
        entries.push(Entry::new(Location::File(path), listed));
    }
    entries
}

/// One entry per track of a CUE sheet's file: the sheet's names, the audio
/// file's stream properties, each span's length.
fn cue_entries(audio: &Path, sheet: &Sheet, file: usize, file_meta: &TrackMeta) -> Vec<Entry> {
    let tracks = &sheet.files[file].tracks;
    cue::spans(&sheet.files[file])
        .into_iter()
        .zip(tracks)
        .map(|(span, track)| {
            let meta = TrackMeta {
                artist: track.performer.clone().or_else(|| sheet.performer.clone()),
                title: track.title.clone(),
                album: sheet.title.clone(),
                duration: cue::span_length(&span, file_meta.duration),
                ..file_meta.clone()
            };
            let mut entry = Entry::new(Location::File(audio.to_path_buf()), meta);
            entry.span = Some(span);
            entry
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Format;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir =
                std::env::temp_dir().join(format!("bitstream-scan-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        /// A short WAV file at `relative`, folders made as needed.
        fn wav(&self, relative: &str, seconds: f32) -> PathBuf {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let made = crate::audio::test_wav(8_000, 1, seconds);
            std::fs::rename(&made, &path).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(entries: &[Entry]) -> Vec<String> {
        entries.iter().map(Entry::name).collect()
    }

    #[test]
    fn audio_files_are_known_by_extension() {
        assert!(is_audio(Path::new("D:/a/Track.FLAC")));
        assert!(is_audio(Path::new("D:/a/song.opus")));
        assert!(!is_audio(Path::new("D:/a/cover.jpg")));
        assert!(!is_audio(Path::new("D:/a/album.cue")));
        assert!(is_audio(Path::new("D:/a/tune.IT")));
        assert!(is_audio(Path::new("D:/a/zelda.spc")));
        assert!(is_audio(Path::new("D:/a/bgm.adx")));
        assert!(is_audio(Path::new("D:/a/song.mid")));
        assert!(!is_audio(Path::new("D:/a/commando.sid")), "not played");
        assert!(!is_audio(Path::new("D:/a/data.bin")), "too general a name");
    }

    /// The file names of what a walk of `path` finds.
    fn found_names(path: PathBuf) -> Vec<String> {
        let mut names = Vec::new();
        walk(vec![path], &mut |portion| {
            names.extend(portion.iter().map(|entry| entry.location.file_name()));
        });
        names
    }

    /// The copy a tag write goes through has the song's extension and is
    /// left behind by a crash: no way of adding takes it.
    #[test]
    fn a_tag_writes_copy_is_never_added() {
        let dir = TempDir::new("temp-copy");
        dir.wav("song.wav", 0.1);
        let copy = dir.wav(".song.bitstream-tags-7-0.wav", 0.1);
        assert_eq!(found_names(dir.0.clone()), ["song.wav"]);
        assert!(found_names(copy).is_empty());
        let list = dir.0.join("list.m3u8");
        std::fs::write(&list, ".song.bitstream-tags-7-0.wav\nsong.wav\n").unwrap();
        assert_eq!(found_names(list), ["song.wav"]);
    }

    #[test]
    fn a_sheet_file_with_no_track_plays_as_a_plain_file() {
        let dir = TempDir::new("cue-no-track");
        dir.wav("01.wav", 0.1);
        dir.wav("02.wav", 0.1);
        let sheet = dir.0.join("rip.cue");
        std::fs::write(
            &sheet,
            "FILE \"01.wav\" WAVE\nTRACK 1 AUDIO\nINDEX 01 00:00:00\n\
             FILE \"02.wav\" WAVE\n",
        )
        .unwrap();
        assert_eq!(found_names(dir.0.clone()), ["01.wav", "02.wav"]);
        assert_eq!(found_names(sheet), ["01.wav", "02.wav"]);
    }

    #[test]
    fn a_playlist_line_naming_a_folder_is_not_a_row() {
        let dir = TempDir::new("list-folder");
        dir.wav("album/a.wav", 0.1);
        let list = dir.0.join("list.m3u8");
        std::fs::write(&list, "album\nalbum/a.wav\ngone.wav\n").unwrap();
        assert_eq!(found_names(list), ["a.wav", "gone.wav"]);
    }

    #[cfg(unix)]
    #[test]
    fn linked_folders_are_walked_once_and_a_loop_ends() {
        use std::os::unix::fs::symlink;
        let dir = TempDir::new("links");
        dir.wav("elsewhere/linked.wav", 0.1);
        dir.wav("music/own.wav", 0.1);
        symlink(dir.0.join("elsewhere"), dir.0.join("music/link")).unwrap();
        symlink(dir.0.join("music"), dir.0.join("music/loop")).unwrap();
        assert_eq!(found_names(dir.0.join("music")), ["own.wav", "linked.wav"]);
    }

    #[test]
    fn a_folder_brings_its_subfolders_in_natural_order() {
        let dir = TempDir::new("folder");
        dir.wav("Album/Track 10.wav", 0.1);
        dir.wav("Album/Track 2.wav", 0.1);
        dir.wav("Album/Disc 2/01.wav", 0.1);
        dir.wav("Album/notes.txt", 0.1);
        dir.wav("Loose.wav", 0.2);
        let entries = expand(vec![dir.0.clone()]);
        assert_eq!(names(&entries), ["Loose", "Track 2", "Track 10", "01"]);
        let length = entries[0].meta.duration.unwrap();
        assert!((length - 0.2).abs() < 0.01, "tags and length were read");
    }

    #[test]
    fn a_file_chosen_by_hand_comes_in_whatever_it_is() {
        let dir = TempDir::new("chosen");
        let notes = dir.0.join("notes.txt");
        std::fs::write(&notes, b"not audio").unwrap();
        let entries = expand(vec![notes.clone()]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].location, Location::File(notes));
    }

    #[test]
    fn a_cue_sheet_turns_its_album_file_into_tracks() {
        let dir = TempDir::new("cue");
        let audio = dir.wav("Gloria/CDImage.wav", 3.);
        std::fs::write(
            dir.0.join("Gloria/Gloria.cue"),
            "PERFORMER \"Okean Elzy\"\nTITLE \"Gloria\"\nFILE \"CDImage.flac\" WAVE\n\
             TRACK 01 AUDIO\nTITLE \"Vidpusty\"\nINDEX 01 00:00:00\n\
             TRACK 02 AUDIO\nTITLE \"Druh\"\nINDEX 01 00:01:00\n",
        )
        .unwrap();
        dir.wav("Gloria/bonus.wav", 0.1);
        let entries = expand(vec![dir.0.join("Gloria")]);
        assert_eq!(
            names(&entries),
            ["Okean Elzy - Vidpusty", "Okean Elzy - Druh", "bonus"],
            "the album file itself is not listed again"
        );
        assert_eq!(entries[0].location, Location::File(audio));
        assert_eq!(entries[0].meta.album.as_deref(), Some("Gloria"));
        assert_eq!(entries[0].meta.duration, Some(1.));
        let second = entries[1].span.unwrap();
        assert_eq!((second.start, second.end, second.number), (1., None, 2));
        let rest = entries[1].meta.duration.unwrap();
        assert!((rest - 2.).abs() < 0.01, "{rest}");
        assert_eq!(
            entries[1].meta.format,
            Some(Format::Wav),
            "the file's own stream"
        );
        assert_eq!(entries[1].sheet, Some(dir.0.join("Gloria/Gloria.cue")));
        assert_eq!(entries[2].sheet, None);
    }

    #[test]
    fn a_playlist_file_brings_files_and_streams() {
        let dir = TempDir::new("list");
        dir.wav("a.wav", 0.1);
        let list = dir.0.join("mix.m3u");
        std::fs::write(
            &list,
            "#EXTM3U\n#EXTINF:0,Tagged in the list\na.wav\n\
             #EXTINF:300,Gone - Missing\nmissing.mp3\n\
             #EXTINF:-1,Jazz FM\nhttp://radio.example.com/jazz\n",
        )
        .unwrap();
        let entries = expand(vec![list]);
        assert_eq!(
            names(&entries),
            ["Tagged in the list", "Gone - Missing", "Jazz FM"]
        );
        assert!(
            (entries[0].meta.duration.unwrap() - 0.1).abs() < 0.01,
            "the file's own length wins"
        );
        assert_eq!(
            entries[1].meta.duration,
            Some(300.),
            "the list's length for a file that can't be read"
        );
        assert_eq!(
            entries[2].location,
            Location::Url("http://radio.example.com/jazz".into())
        );
    }

    #[test]
    fn a_playlist_inside_a_folder_is_not_opened() {
        let dir = TempDir::new("nested");
        std::fs::write(dir.0.join("mix.m3u"), "a.wav\n").unwrap();
        dir.wav("a.wav", 0.1);
        let entries = expand(vec![dir.0.clone()]);
        assert_eq!(entries.len(), 1, "the WAV, not the list's line too");
    }

    #[test]
    fn a_file_of_several_songs_becomes_one_entry_each() {
        let dir = TempDir::new("songs");
        let soundtrack = dir.0.join("Steppe Run.nsfe");
        std::fs::write(
            &soundtrack,
            crate::audio::tunes::nsfe(&[("Dawn", 1_000), ("", 2_000), ("Dusk", 0)]),
        )
        .unwrap();
        std::fs::write(
            dir.0.join("vesna.mid"),
            crate::audio::tunes::midi(&[(0., 0.5, 60)], "Vesna"),
        )
        .unwrap();
        let entries = expand(vec![dir.0.clone()]);
        assert_eq!(
            names(&entries),
            [
                "Pixel Kozak - Dawn",
                "Steppe Run, track 2",
                "Pixel Kozak - Dusk",
                "Vesna"
            ]
        );
        let songs: Vec<Option<u32>> = entries.iter().map(|e| e.song).collect();
        assert_eq!(songs, [Some(0), Some(1), Some(2), None]);
        assert_eq!(entries[1].meta.track, Some(2), "the card's number");
        assert_eq!(entries[1].meta.duration, Some(12.));
        assert_eq!(
            entries[1].meta.album.as_deref(),
            Some(crate::audio::tunes::GAME)
        );
        assert_eq!(entries[0].location, Location::File(soundtrack.clone()));
        // A playlist line naming the file brings all its songs back.
        let list = dir.0.join("list.m3u8");
        std::fs::write(&list, "Steppe Run.nsfe\n").unwrap();
        assert_eq!(expand(vec![list]).len(), 3);
    }

    #[test]
    fn a_stream_keeps_its_address_and_title() {
        let entry = stream("https://radio.example.com/a".into(), Some("Radio A".into()));
        assert_eq!(entry.name(), "Radio A");
        let untitled = stream("https://radio.example.com/b".into(), None);
        assert_eq!(untitled.name(), "https://radio.example.com/b");
    }

    /// The portions the walk hands over, and the entries in them.
    fn walked(paths: Vec<PathBuf>) -> Vec<Vec<Entry>> {
        let mut portions = Vec::new();
        walk(paths, &mut |portion| portions.push(portion));
        portions
    }

    #[test]
    fn rows_come_before_their_tags_and_reading_fills_them_in() {
        let dir = TempDir::new("instant");
        dir.wav("Album/a.wav", 0.2);
        dir.wav("Album/b.wav", 0.3);
        let portions = walked(vec![dir.0.join("Album")]);
        let rows: Vec<&Entry> = portions.iter().flatten().collect();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.unread), "tags not read yet");
        assert!(rows.iter().all(|row| row.meta.duration.is_none()));
        assert_eq!(
            names(&rows.iter().map(|r| clone_of(r)).collect::<Vec<_>>()),
            ["a", "b"]
        );
        // Reading one gives it its length and marks it read.
        let first = clone_of(rows[0]);
        let songs = read_songs(first.location.file().unwrap());
        let read = finish(first, songs);
        assert!(!read[0].unread);
        assert!((read[0].meta.duration.unwrap() - 0.2).abs() < 0.01);
    }

    fn clone_of(entry: &Entry) -> Entry {
        let mut copy = Entry::new(entry.location.clone(), entry.meta.clone());
        copy.unread = entry.unread;
        copy
    }

    #[test]
    fn a_big_folder_arrives_in_portions_in_order() {
        let dir = TempDir::new("portions");
        let first = dir.wav("Big/000.wav", 0.05);
        for number in 1..450 {
            std::fs::copy(&first, dir.0.join(format!("Big/{number:03}.wav"))).unwrap();
        }
        let portions = walked(vec![dir.0.join("Big")]);
        assert!(portions.len() >= 3, "{} portions", portions.len());
        assert!(portions.iter().all(|portion| portion.len() <= PORTION));
        let all: Vec<String> = portions
            .iter()
            .flatten()
            .map(|entry| entry.location.fallback_name())
            .collect();
        assert_eq!(all.len(), 450);
        let mut sorted = all.clone();
        sorted.sort();
        assert_eq!(all, sorted, "in order across portions");
    }

    #[test]
    fn a_playlist_file_shows_its_titles_and_lengths_before_any_tag_is_read() {
        let dir = TempDir::new("list-instant");
        dir.wav("a.wav", 0.1);
        let list = dir.0.join("mix.m3u");
        std::fs::write(
            &list,
            "#EXTM3U\n#EXTINF:42,Tagged in the list\na.wav\n\
             #EXTINF:300,Gone - Missing\nmissing.mp3\n",
        )
        .unwrap();
        let rows: Vec<Entry> = walked(vec![list]).into_iter().flatten().collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name(), "Tagged in the list");
        assert_eq!(rows[0].meta.duration, Some(42.));
        assert_eq!(rows[1].meta.duration, Some(300.));
        assert!(rows.iter().all(|row| row.unread));
    }
}
