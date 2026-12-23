//! Playlist files (spec 6): M3U, M3U8 and PLS, read and written.
//!
//! Both M3U kinds are written in UTF-8 with `#EXTINF` lines; old M3U files in
//! a Windows code page are still read (`text::decode`). A file under the
//! playlist's own folder is written as a relative path, so a music folder
//! with its playlist can move; relative paths read back against that folder.

use super::{Entry, Location};
use crate::text;
use anyhow::{Context, Result};
use std::fmt::Write as _;
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    M3u,
    M3u8,
    Pls,
}

impl Kind {
    /// The kind a file's extension names.
    pub fn of(path: &Path) -> Option<Kind> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "m3u" => Some(Kind::M3u),
            "m3u8" => Some(Kind::M3u8),
            "pls" => Some(Kind::Pls),
            _ => None,
        }
    }
}

/// One line of a playlist: where the track is, and the title and length the
/// file gives for it (used when the track's own tags can't be read).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub location: Location,
    pub title: Option<String>,
    pub duration: Option<f64>,
}

/// A path or address from a playlist line, a relative path resolved against
/// the playlist's folder.
fn location(line: &str, base: &Path) -> Location {
    match Location::parse(line) {
        Location::File(path) if path.is_relative() => {
            // A list written on Windows separates with backslashes. Elsewhere
            // a name may hold one, so a file that is there keeps it.
            let foreign = !cfg!(windows) && line.contains('\\') && !base.join(&path).exists();
            let path = if foreign {
                PathBuf::from(path.to_string_lossy().replace('\\', "/"))
            } else {
                path
            };
            Location::File(normalized(&base.join(path)))
        }
        other => other,
    }
}

/// The path with "." and ".." worked out by name, so one file reads the same
/// however a list got to it.
fn normalized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// How a location is written: relative under `base`, whole elsewhere, with
/// the system's own separators ("D:/Music\a.mp3" becomes "D:\Music\a.mp3"
/// on Windows).
fn written(location: &Location, base: &Path) -> String {
    match location {
        Location::File(path) => {
            let path = path.strip_prefix(base).unwrap_or(path);
            let line = path
                .components()
                .collect::<PathBuf>()
                .to_string_lossy()
                .into_owned();
            // M3U would read a line starting with "#" as a comment.
            if line.starts_with('#') {
                format!(".{MAIN_SEPARATOR}{line}")
            } else {
                line
            }
        }
        Location::Url(url) => url.clone(),
    }
}

/// A length in seconds as a playlist gives it; -1 and other negatives mean
/// "unknown" (a stream).
fn seconds(text: &str) -> Option<f64> {
    // A hand-written "inf" or "1e20" is no length either, and reaches code
    // that can't hold one.
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|s| (0.0..=MAX_SECONDS).contains(s))
}

/// Longer than any track.
const MAX_SECONDS: f64 = 100. * 3600.;

pub fn parse(kind: Kind, text: &str, base: &Path) -> Vec<Item> {
    match kind {
        Kind::M3u | Kind::M3u8 => parse_m3u(text, base),
        Kind::Pls => parse_pls(text, base),
    }
}

fn parse_m3u(text: &str, base: &Path) -> Vec<Item> {
    let mut items = Vec::new();
    let mut info: Option<(Option<f64>, Option<String>)> = None;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            // #EXTINF:245,Artist - Title (attributes may sit before the comma)
            let (length, title) = rest.split_once(',').unwrap_or((rest, ""));
            let length = length.split_whitespace().next().unwrap_or("");
            let title = Some(title.trim().to_string()).filter(|t| !t.is_empty());
            info = Some((seconds(length), title));
        } else if !line.starts_with('#') {
            let (duration, title) = info.take().unwrap_or((None, None));
            items.push(Item {
                location: location(line, base),
                title,
                duration,
            });
        }
    }
    items
}

/// The `FileN`, `TitleN` and `LengthN` keys of one number of a PLS file.
#[derive(Default)]
struct PlsKeys {
    file: Option<String>,
    title: Option<String>,
    length: Option<f64>,
}

fn parse_pls(text: &str, base: &Path) -> Vec<Item> {
    // By number, in the order of the numbers.
    let mut found: std::collections::BTreeMap<u32, PlsKeys> = Default::default();
    for line in text.lines().map(str::trim) {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().to_string();
        let split = key.find(|c: char| c.is_ascii_digit()).unwrap_or(key.len());
        let (name, number) = key.split_at(split);
        let Ok(number) = number.parse::<u32>() else {
            continue;
        };
        let keys = found.entry(number).or_default();
        match name {
            "file" => keys.file = Some(value),
            "title" => keys.title = Some(value).filter(|t| !t.is_empty()),
            "length" => keys.length = seconds(&value),
            _ => {}
        }
    }
    found
        .into_values()
        .filter_map(|keys| {
            Some(Item {
                location: location(&keys.file?, base),
                title: keys.title,
                duration: keys.length,
            })
        })
        .collect()
}

/// A title on one line: a line break in a tag would start a line that reads
/// as a path.
fn one_line(title: &str) -> String {
    title.replace(['\r', '\n'], " ")
}

/// The playlist file's text for `items`; `base` is the folder it is saved in.
pub fn write(kind: Kind, items: &[Item], base: &Path) -> String {
    let mut out = String::new();
    match kind {
        Kind::M3u | Kind::M3u8 => {
            out.push_str("#EXTM3U\n");
            for item in items {
                let length = item.duration.map_or(-1, |d| d.round() as i64);
                let title = one_line(item.title.as_deref().unwrap_or(""));
                let _ = writeln!(out, "#EXTINF:{length},{title}");
                let _ = writeln!(out, "{}", written(&item.location, base));
            }
        }
        Kind::Pls => {
            out.push_str("[playlist]\n");
            for (n, item) in (1..).zip(items) {
                let _ = writeln!(out, "File{n}={}", written(&item.location, base));
                if let Some(title) = &item.title {
                    let _ = writeln!(out, "Title{n}={}", one_line(title));
                }
                let length = item.duration.map_or(-1, |d| d.round() as i64);
                let _ = writeln!(out, "Length{n}={length}");
            }
            let _ = writeln!(out, "NumberOfEntries={}", items.len());
            out.push_str("Version=2\n");
        }
    }
    out
}

/// The lines a saved playlist gets for `entries`: each track with its name
/// and length, a CUE sheet's tracks as the sheet itself, and the songs of a
/// file that holds several as the file itself, once for each run of them (a
/// playlist line can't name part of a file; opened again, the file brings
/// all its songs).
pub fn items(entries: &[Entry]) -> Vec<Item> {
    let mut items = Vec::with_capacity(entries.len());
    let mut last_sheet: Option<&Path> = None;
    let mut last_songs: Option<&Location> = None;
    for entry in entries {
        if let Some(sheet) = &entry.sheet {
            if last_sheet != Some(sheet.as_path()) {
                items.push(Item {
                    location: Location::File(sheet.clone()),
                    title: None,
                    duration: None,
                });
            }
            last_sheet = Some(sheet);
            last_songs = None;
            continue;
        }
        last_sheet = None;
        if entry.song.is_some() {
            if last_songs != Some(&entry.location) {
                items.push(Item {
                    location: entry.location.clone(),
                    title: None,
                    duration: None,
                });
            }
            last_songs = Some(&entry.location);
            continue;
        }
        last_songs = None;
        items.push(Item {
            location: entry.location.clone(),
            title: Some(entry.name()),
            duration: entry.meta.duration,
        });
    }
    items
}

/// Read a playlist file from the disk.
pub fn read(path: &Path) -> Result<Vec<Item>> {
    let kind = Kind::of(path).context("not a playlist file")?;
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let base = path.parent().unwrap_or(Path::new(""));
    Ok(parse(kind, &text::decode(&bytes), base))
}

/// Save a playlist file; its kind comes from the extension.
pub fn save(path: &Path, items: &[Item]) -> Result<()> {
    let kind = Kind::of(path).context("not a playlist file")?;
    let base = path.parent().unwrap_or(Path::new(""));
    crate::config::write_atomic(path, &write(kind, items, base))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn file(path: &str) -> Location {
        Location::File(PathBuf::from(path))
    }

    fn sample_items() -> Vec<Item> {
        vec![
            Item {
                location: file("D:/Music/Okean Elzy/03 Obijmy.mp3"),
                title: Some("Okean Elzy - Obijmy".into()),
                duration: Some(245.6),
            },
            // Outside the base: a relative path would come back under it,
            // so it is absolute on every system (a drive on Windows, the
            // root's folder elsewhere).
            Item {
                location: file(if std::path::Path::new("E:/").is_absolute() {
                    "E:/Other/live.flac"
                } else {
                    "/Other/live.flac"
                }),
                title: None,
                duration: None,
            },
            Item {
                location: Location::Url("http://radio.example.com:8000/jazz".into()),
                title: Some("Jazz FM".into()),
                duration: None,
            },
        ]
    }

    #[test]
    fn kinds_come_from_the_extension() {
        assert_eq!(Kind::of(Path::new("a.M3U")), Some(Kind::M3u));
        assert_eq!(Kind::of(Path::new("a.m3u8")), Some(Kind::M3u8));
        assert_eq!(Kind::of(Path::new("a.pls")), Some(Kind::Pls));
        assert_eq!(Kind::of(Path::new("a.cue")), None);
    }

    #[test]
    fn m3u_is_written_with_extinf_and_relative_paths() {
        let text = write(Kind::M3u8, &sample_items(), Path::new("D:/Music"));
        let sep = std::path::MAIN_SEPARATOR;
        // sample_items keeps its second file absolute on every system (a
        // drive on Windows, the root's folder elsewhere).
        let outside = if std::path::Path::new("E:/").is_absolute() {
            format!("E:{sep}Other{sep}live.flac")
        } else {
            String::from("/Other/live.flac")
        };
        assert_eq!(
            text,
            format!(
                "#EXTM3U\n\
                 #EXTINF:246,Okean Elzy - Obijmy\nOkean Elzy{sep}03 Obijmy.mp3\n\
                 #EXTINF:-1,\n{outside}\n\
                 #EXTINF:-1,Jazz FM\nhttp://radio.example.com:8000/jazz\n"
            )
        );
    }

    /// A folder given with forward slashes on the command line, joined with
    /// Windows' backslashes.
    #[cfg(windows)]
    #[test]
    fn mixed_separators_are_written_the_windows_way() {
        let item = Item {
            location: file("D:/Dropbox/Music\\01.mp3"),
            title: None,
            duration: None,
        };
        let text = write(Kind::M3u, &[item], Path::new("E:/Lists"));
        assert_eq!(text.lines().nth(2), Some("D:\\Dropbox\\Music\\01.mp3"));
    }

    #[test]
    fn m3u_and_m3u8_come_back_as_written() {
        let base = Path::new("D:/Music");
        for kind in [Kind::M3u, Kind::M3u8] {
            let back = parse(kind, &write(kind, &sample_items(), base), base);
            assert_eq!(back.len(), 3);
            assert_eq!(back[0].location, file("D:/Music/Okean Elzy/03 Obijmy.mp3"));
            assert_eq!(back[0].title.as_deref(), Some("Okean Elzy - Obijmy"));
            assert_eq!(back[0].duration, Some(246.));
            assert_eq!(back[1], sample_items()[1], "no title, no length");
            assert_eq!(back[2].location, sample_items()[2].location);
        }
    }

    #[test]
    fn plain_m3u_without_extinf_and_with_comments() {
        let text = "# saved by hand\r\n\r\n01.mp3\r\nhttps://radio.example.com/a\r\n";
        let back = parse(Kind::M3u, text, Path::new("D:/Album"));
        assert_eq!(
            back,
            [
                Item {
                    location: file("D:/Album/01.mp3"),
                    title: None,
                    duration: None
                },
                Item {
                    location: Location::Url("https://radio.example.com/a".into()),
                    title: None,
                    duration: None
                },
            ]
        );
    }

    #[test]
    fn extinf_attributes_before_the_comma_are_skipped() {
        let text = "#EXTM3U\n#EXTINF:-1 tvg-id=\"jazz\",Jazz FM\nhttp://radio.example.com/j\n";
        let back = parse(Kind::M3u8, text, Path::new(""));
        assert_eq!(back[0].title.as_deref(), Some("Jazz FM"));
        assert_eq!(back[0].duration, None);
    }

    #[test]
    fn pls_comes_back_as_written() {
        let base = Path::new("D:/Music");
        let text = write(Kind::Pls, &sample_items(), base);
        assert!(text.starts_with("[playlist]\nFile1="));
        assert!(text.contains("Title3=Jazz FM\nLength3=-1\n"));
        assert!(text.ends_with("NumberOfEntries=3\nVersion=2\n"));
        let back = parse(Kind::Pls, &text, base);
        assert_eq!(back.len(), 3);
        assert_eq!(back[0].location, sample_items()[0].location);
        assert_eq!(back[0].duration, Some(246.));
        assert_eq!(back[1], sample_items()[1]);
        assert_eq!(back[2].title.as_deref(), Some("Jazz FM"));
    }

    #[test]
    fn pls_keys_in_any_case_and_order() {
        let text = "[Playlist]\nnumberofentries=2\nFILE2=b.mp3\nfile1=a.mp3\nTITLE1=First\n";
        let back = parse(Kind::Pls, text, Path::new("D:/x"));
        assert_eq!(back[0].location, file("D:/x/a.mp3"));
        assert_eq!(back[0].title.as_deref(), Some("First"));
        assert_eq!(back[1].location, file("D:/x/b.mp3"));
    }

    #[test]
    fn entries_become_lines_and_cue_tracks_their_sheet() {
        use crate::media::TrackMeta;
        let tagged = Entry::new(
            file("D:/Music/a.mp3"),
            TrackMeta {
                artist: Some("Okean Elzy".into()),
                title: Some("Obijmy".into()),
                duration: Some(245.),
                ..TrackMeta::default()
            },
        );
        let cue = |n: u32| {
            let mut entry = Entry::new(file("D:/Rips/Gloria.flac"), TrackMeta::default());
            entry.sheet = Some(PathBuf::from("D:/Rips/Gloria.cue"));
            entry.span = Some(crate::playlist::Span {
                start: f64::from(n),
                end: None,
                number: n,
            });
            entry
        };
        let lines = items(&[cue(1), cue(2), tagged, cue(3)]);
        let locations: Vec<&Location> = lines.iter().map(|item| &item.location).collect();
        assert_eq!(
            locations,
            [
                &file("D:/Rips/Gloria.cue"),
                &file("D:/Music/a.mp3"),
                &file("D:/Rips/Gloria.cue"),
            ]
        );
        assert_eq!(lines[1].title.as_deref(), Some("Okean Elzy - Obijmy"));
        assert_eq!(lines[1].duration, Some(245.));
    }

    #[test]
    fn the_songs_of_one_file_become_the_file_once_a_run() {
        use crate::media::TrackMeta;
        let song = |n: u32| {
            let mut entry = Entry::new(file("D:/Games/Steppe Run.nsf"), TrackMeta::default());
            entry.song = Some(n);
            entry
        };
        let other = Entry::new(file("D:/Music/a.mp3"), TrackMeta::default());
        let lines = items(&[song(0), song(1), song(4), other, song(2)]);
        let locations: Vec<&Location> = lines.iter().map(|item| &item.location).collect();
        assert_eq!(
            locations,
            [
                &file("D:/Games/Steppe Run.nsf"),
                &file("D:/Music/a.mp3"),
                &file("D:/Games/Steppe Run.nsf"),
            ]
        );
        assert_eq!(lines[0].title, None, "the file brings its songs' own names");
        assert_eq!(lines[0].duration, None);
    }

    #[test]
    fn a_name_starting_with_a_hash_and_a_title_of_two_lines_survive() {
        let base = Path::new("D:/Music");
        let items = [Item {
            location: file("D:/Music/#1 Crush.mp3"),
            title: Some("Crush\r\nBurn".into()),
            duration: None,
        }];
        for kind in [Kind::M3u8, Kind::Pls] {
            let back = parse(kind, &write(kind, &items, base), base);
            assert_eq!(back.len(), 1, "{kind:?}");
            assert_eq!(back[0].location, items[0].location);
            assert_eq!(back[0].title.as_deref(), Some("Crush  Burn"));
        }
    }

    #[test]
    fn a_relative_line_reads_as_the_path_it_means() {
        let base = Path::new("D:/Music/Lists");
        let back = parse(Kind::M3u, "../x.mp3\n./a/../y.mp3\nRock\\z.mp3\n", base);
        let locations: Vec<&Location> = back.iter().map(|item| &item.location).collect();
        assert_eq!(
            locations,
            [
                &file("D:/Music/x.mp3"),
                &file("D:/Music/Lists/y.mp3"),
                &file("D:/Music/Lists/Rock/z.mp3"),
            ]
        );
    }

    #[test]
    fn lengths_no_track_has_are_unknown() {
        let base = Path::new("");
        for length in ["inf", "1e20", "NaN", "360001"] {
            let m3u = parse(Kind::M3u, &format!("#EXTINF:{length},x\na.mp3\n"), base);
            assert_eq!(m3u[0].duration, None, "{length}");
            let pls = parse(Kind::Pls, &format!("File1=a.mp3\nLength1={length}\n"), base);
            assert_eq!(pls[0].duration, None, "{length}");
        }
        let long = parse(Kind::M3u, "#EXTINF:36000,x\na.mp3\n", base);
        assert_eq!(long[0].duration, Some(36_000.));
    }

    #[test]
    fn a_save_that_fails_leaves_the_old_list_whole() {
        let dir = std::env::temp_dir().join(format!("bitstream-list-fail-{}", std::process::id()));
        // The temporary file can't be made where a folder has its name.
        std::fs::create_dir_all(dir.join("mix.m3u8.tmp")).unwrap();
        let path = dir.join("mix.m3u8");
        std::fs::write(&path, "old.mp3\n").unwrap();
        let saved = save(&path, &sample_items());
        let kept = std::fs::read_to_string(&path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(saved.is_err());
        assert_eq!(kept.unwrap(), "old.mp3\n");
    }

    #[test]
    fn a_saved_file_reads_back_from_the_disk() {
        let dir = std::env::temp_dir().join(format!("bitstream-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mix.m3u8");
        let entries = vec![Item {
            location: Location::File(dir.join("Обійми.mp3")),
            title: Some("Океан Ельзи - Обійми".into()),
            duration: Some(240.),
        }];
        save(&path, &entries).unwrap();
        let back = read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(back, entries);
        assert!(read(Path::new("D:/a.txt")).is_err());
    }
}
