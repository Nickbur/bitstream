//! Debug scenarios (spec 13): `bitstream --scenario <name>` in a debug build
//! opens the player in a prepared state that is hard to reach by hand, for
//! the design review and its screenshots. Release builds have none of this.
//!
//! A scenario runs on a data folder of its own in the system's temp folder,
//! with generated music (`sound`) and made-up tags (`library`). It never
//! reads or writes the owner's settings, playlist, equalizer, resume or
//! open-request files; it takes no single-instance lock, registers no global
//! hotkeys and no media keys, and its Settings switches leave the login item
//! and the Explorer menu alone (`config::sandboxed`).

mod begin;
mod library;
mod sound;

use crate::audio::devices::OutputDevice;
use crate::audio::station::{Programme, Station};
use crate::playlist::scan;
use crate::playlist::{Entry, Location, store};
use crate::settings::Settings;
use anyhow::{Context, Result, bail};
use library::{Body, Song};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// The command line switch.
const ARG: &str = "--scenario";

/// How long the track-change card stays in a scenario: until the next
/// scenario, so the screenshot can be taken at leisure.
pub const CARD_STAYS: Duration = Duration::from_secs(3_600);

/// The states a scenario opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// The first launch: no settings, an empty playlist (G10).
    Empty,
    /// A track playing, the equalizer on a preset, queued tracks: the
    /// README's picture.
    Playing,
    /// A damaged file of a playable kind picked by hand.
    Broken,
    /// A file that is gone, with its file info open.
    Missing,
    /// A format the player refuses: a SID tune (spec 10).
    Unsupported,
    /// An internet radio station, served from this machine, with its titles.
    Stream,
    /// A station that can't be reached.
    StreamDown,
    /// Very long titles in the display and the playlist.
    Long,
    /// The file info of a track with very long tags.
    LongInfo,
    /// The track-change card by the tray, the window hidden.
    Card,
    /// The card for a track with very long tags.
    CardLong,
    /// The card for a file with no tags.
    CardBare,
    /// The Settings window open; a device with a very long name.
    Settings,
    /// An album kept as one file with its CUE sheet.
    Cue,
    /// A playlist past a hundred hours, part of it selected.
    HundredHours,
    /// A slow add: "Finding files..." and "Reading tags: n of 1195".
    Reading,
    /// A folder with no audio files added.
    NoAudio,
    /// A playlist file with no tracks opened in place of the list.
    BadPlaylist,
    /// The playlist saved into a folder that is gone.
    SaveFailed,
}

impl Scenario {
    pub const ALL: [Scenario; 19] = [
        Scenario::Empty,
        Scenario::Playing,
        Scenario::Broken,
        Scenario::Missing,
        Scenario::Unsupported,
        Scenario::Stream,
        Scenario::StreamDown,
        Scenario::Long,
        Scenario::LongInfo,
        Scenario::Card,
        Scenario::CardLong,
        Scenario::CardBare,
        Scenario::Settings,
        Scenario::Cue,
        Scenario::HundredHours,
        Scenario::Reading,
        Scenario::NoAudio,
        Scenario::BadPlaylist,
        Scenario::SaveFailed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Scenario::Empty => "empty",
            Scenario::Playing => "playing",
            Scenario::Broken => "broken",
            Scenario::Missing => "missing",
            Scenario::Unsupported => "unsupported",
            Scenario::Stream => "stream",
            Scenario::StreamDown => "stream-down",
            Scenario::Long => "long",
            Scenario::LongInfo => "long-info",
            Scenario::Card => "card",
            Scenario::CardLong => "card-long",
            Scenario::CardBare => "card-bare",
            Scenario::Settings => "settings",
            Scenario::Cue => "cue",
            Scenario::HundredHours => "hundred-hours",
            Scenario::Reading => "reading",
            Scenario::NoAudio => "no-audio",
            Scenario::BadPlaylist => "bad-playlist",
            Scenario::SaveFailed => "save-failed",
        }
    }

    fn named(name: &str) -> Option<Scenario> {
        Scenario::ALL
            .into_iter()
            .find(|scenario| scenario.name() == name)
    }
}

fn names() -> String {
    Scenario::ALL.map(Scenario::name).join(", ")
}

/// Take `--scenario <name>` (or `--scenario=<name>`) out of the command
/// line: the rest of it, and the scenario. A missing or unknown name is an
/// error that lists the names.
pub fn split_args(args: Vec<OsString>) -> Result<(Vec<OsString>, Option<Scenario>), String> {
    let mut rest = Vec::with_capacity(args.len());
    let mut scenario = None;
    let mut words = args.into_iter();
    while let Some(word) = words.next() {
        let name = match word.to_str() {
            Some(ARG) => match words.next() {
                Some(name) => name,
                None => return Err(format!("{ARG} needs a name: {}", names())),
            },
            Some(text) if text.starts_with(&format!("{ARG}=")) => {
                OsString::from(&text[ARG.len() + 1..])
            }
            _ => {
                rest.push(word);
                continue;
            }
        };
        let text = name.to_string_lossy();
        match Scenario::named(&text) {
            Some(found) => scenario = Some(found),
            None => {
                return Err(format!(
                    "there is no scenario \"{text}\"; the scenarios are: {}",
                    names()
                ));
            }
        }
    }
    Ok((rest, scenario))
}

/// What the scenario does once the window is up.
#[derive(Debug, Default, PartialEq)]
pub struct Start {
    /// The playlist row to play.
    pub play: Option<usize>,
    /// The rows to select, first and last.
    pub select: Option<(usize, usize)>,
    /// The rows to queue, in order.
    pub queue: Vec<usize>,
    /// Open the file info panel of the first selected row.
    pub file_info: bool,
    /// Open the Settings window.
    pub settings: bool,
    /// The equalizer preset to load.
    pub preset: Option<&'static str>,
    /// A path to add as if it were chosen in a dialog; true to open it in
    /// place of the list, as a playlist file is.
    pub add: Option<(PathBuf, bool)>,
    /// Save the playlist to this file.
    pub save_to: Option<PathBuf>,
    /// Count up a slow add of this many files, then add them.
    pub reading: Option<usize>,
}

/// A prepared scenario.
#[derive(Debug)]
pub struct Stage {
    pub scenario: Scenario,
    /// Its own data folder: settings, playlist, equalizer, resume.
    pub data_dir: PathBuf,
    /// Where its music lies, shared by every scenario and kept between runs.
    pub music: PathBuf,
    /// The window starts hidden, as at a login launch.
    pub hidden: bool,
    pub start: Start,
}

static RUNNING: OnceLock<Stage> = OnceLock::new();

/// The scenario this run plays, if any.
pub fn running() -> Option<&'static Stage> {
    RUNNING.get()
}

/// Read `--scenario`, prepare its data and run as it from now on: the rest
/// of the command line.
pub fn take(args: Vec<OsString>) -> Result<Vec<OsString>> {
    let (rest, scenario) = split_args(args).map_err(anyhow::Error::msg)?;
    let Some(scenario) = scenario else {
        return Ok(rest);
    };
    let root = std::env::temp_dir().join("bitstream-scenario");
    eprintln!(
        "bitstream: scenario {}, data in {}; the first run writes its music, which takes a moment",
        scenario.name(),
        root.join(scenario.name()).display()
    );
    let stage = prepare(scenario, &root, &|path, song| {
        sound::write(path, song.seed(), song.seconds.map_or(1., |s| s as f32))
    })?;
    let _ = RUNNING.set(stage);
    Ok(rest)
}

/// The output devices the Settings and long-name scenarios add to the
/// system's in Settings, Playback: one with a very long name. Choosing it
/// plays on the system default.
pub fn devices() -> Vec<OutputDevice> {
    let long_names = running().is_some_and(|stage| {
        matches!(
            stage.scenario,
            Scenario::Settings | Scenario::Long | Scenario::LongInfo
        )
    });
    if !long_names {
        return Vec::new();
    }
    vec![OutputDevice {
        id: "bitstream-scenario-long-name".into(),
        name: "Speakers (Living room amplifier, optical out through the USB DAC behind the TV)"
            .into(),
    }]
}

/// Writes a song's generated music to a path.
type WriteMusic<'a> = &'a dyn Fn(&Path, &Song) -> std::io::Result<()>;

/// The rows of a scenario's playlist, the CUE album's folder if it has one,
/// and what it does at the start.
fn plan(scenario: Scenario, data_dir: &Path) -> (Vec<Song>, Start) {
    use library::*;
    let mut start = Start::default();
    let songs = match scenario {
        Scenario::Empty | Scenario::Reading => Vec::new(),
        Scenario::Long | Scenario::LongInfo | Scenario::CardLong => long_titles(),
        Scenario::HundredHours => {
            let mut songs = library(BIG);
            songs[BIG_PLAYING] = late_trams()[7].clone();
            songs
        }
        _ => everyday(),
    };
    match scenario {
        Scenario::Empty | Scenario::Cue => {}
        Scenario::Playing => {
            start.play = Some(EVERYDAY_PLAYING);
            start.queue = vec![5, 7];
            start.select = Some((4, 4));
            start.preset = Some("Rock");
        }
        Scenario::Broken => start.play = Some(EVERYDAY_DAMAGED),
        Scenario::Missing => {
            start.play = Some(EVERYDAY_MISSING);
            start.select = Some((EVERYDAY_MISSING, EVERYDAY_MISSING));
            start.file_info = true;
        }
        Scenario::Unsupported => start.play = Some(EVERYDAY_UNSUPPORTED),
        Scenario::Stream | Scenario::StreamDown => start.play = Some(EVERYDAY_STREAM),
        Scenario::Long | Scenario::CardLong => start.play = Some(LONG_CLASSICAL),
        Scenario::LongInfo => {
            start.play = Some(LONG_CYRILLIC);
            start.select = Some((LONG_CLASSICAL, LONG_CLASSICAL));
            start.file_info = true;
        }
        Scenario::Card => start.play = Some(1),
        Scenario::CardBare => start.play = Some(EVERYDAY_UNTAGGED),
        Scenario::Settings => start.settings = true,
        Scenario::HundredHours => {
            start.play = Some(BIG_PLAYING);
            start.select = Some(BIG_SELECTED);
        }
        Scenario::Reading => start.reading = Some(1_195),
        Scenario::NoAudio => start.add = Some((data_dir.join("Downloads"), false)),
        Scenario::BadPlaylist => start.add = Some((data_dir.join("Road trip.m3u8"), true)),
        Scenario::SaveFailed => {
            start.save_to = Some(data_dir.join("Gone").join("Road trip.m3u8"));
        }
    }
    (songs, start)
}

/// Put a song on the disk as its body says: music, bytes that aren't audio,
/// or nothing.
fn place(path: &Path, song: &Song, write_music: WriteMusic) -> Result<()> {
    let bytes: &[u8] = match song.body {
        Body::Missing | Body::Stream => return Ok(()),
        Body::Music if path.exists() => return Ok(()),
        Body::Music => &[],
        // A FLAC file cut short after its first bytes.
        Body::Damaged => b"fLaC and then the bytes stop making sense",
        // The header a PSID file starts with.
        Body::Unsupported => b"PSID\x00\x02\x00\x7c Steppe Run",
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    if song.body == Body::Music {
        write_music(path, song).with_context(|| format!("cannot write {}", path.display()))?;
        tag(path, song)
    } else {
        std::fs::write(path, bytes).with_context(|| format!("cannot write {}", path.display()))
    }
}

/// Write a song's tags into its generated file, so the file info panel
/// reads them from the disk as it would from a real file.
fn tag(path: &Path, song: &Song) -> Result<()> {
    use lofty::config::WriteOptions;
    use lofty::tag::{Accessor as _, ItemKey, Tag, TagExt as _, TagType};
    if song.artist.is_none() && song.title.is_none() {
        return Ok(());
    }
    let mut tag = Tag::new(TagType::Id3v2);
    if let Some(artist) = &song.artist {
        tag.set_artist(artist.clone());
    }
    if let Some(title) = &song.title {
        tag.set_title(title.clone());
    }
    if let Some(album) = &song.album {
        tag.set_album(album.clone());
    }
    if let Some(album_artist) = &song.album_artist {
        tag.insert_text(ItemKey::AlbumArtist, album_artist.clone());
    }
    if let Some(year) = song.year {
        tag.insert_text(ItemKey::RecordingDate, year.to_string());
    }
    if let Some((number, total)) = song.track {
        tag.set_track(number);
        tag.set_track_total(total);
    }
    if let Some(genre) = &song.genre {
        tag.set_genre(genre.clone());
    }
    if let Some(comment) = &song.comment {
        tag.set_comment(comment.clone());
    }
    tag.save_to_path(path, WriteOptions::default())
        .with_context(|| format!("cannot tag {}", path.display()))
}

/// A song's file under the Music folder, with the system's separators.
fn under(music: &Path, file: &str) -> PathBuf {
    file.split('/')
        .fold(music.to_path_buf(), |path, part| path.join(part))
}

/// The scenario's playlist rows.
fn entries(songs: &[Song], music: &Path) -> Vec<Entry> {
    songs
        .iter()
        .map(|song| {
            let location = match song.body {
                Body::Stream => Location::Url(song.file.clone()),
                _ => Location::File(under(music, &song.file)),
            };
            Entry::new(location, song.meta())
        })
        .collect()
}

/// The everyday playlist with the CUE album "Delta" after it, read with the
/// real scan from its sheet.
fn with_cue_album(
    mut rows: Vec<Entry>,
    music: &Path,
    write_music: WriteMusic,
) -> Result<Vec<Entry>> {
    let folder = music.join("Sea of Reeds").join("2021 - Delta (one file)");
    let audio = "Sea of Reeds - Delta.wav";
    let seconds: u32 = library::DELTA.iter().map(|(_, s)| s).sum();
    place(
        &folder.join(audio),
        &library::album_file(audio, seconds),
        write_music,
    )?;
    let sheet = folder.join("Sea of Reeds - Delta.cue");
    std::fs::write(&sheet, library::delta_sheet(audio))?;
    let mut tracks = scan::expand(vec![sheet]);
    // The generated file is smaller than a CD rip: the rows state a CD's
    // values like the rest of the library.
    for track in &mut tracks {
        let cd = library::CD;
        track.meta.format = Some(cd.format);
        track.meta.kbps = Some(cd.kbps);
        track.meta.sample_rate = Some(cd.rate);
        track.meta.bit_depth = cd.bits;
        track.meta.channels = Some(cd.channels);
    }
    rows.extend(tracks);
    Ok(rows)
}

/// The station the `stream` scenario plays, kept for the whole run.
static STATION: OnceLock<Station> = OnceLock::new();

/// Bytes of sound between two titles of the scenario's station: 20 s.
const TITLE_EVERY: usize = sound::RATE as usize * 2 * 20;

/// The address of the scenario playlist's station: in `stream`, a station
/// on this machine playing generated music with two titles in turn; in the
/// others, a port on this machine nothing listens on, so playing it fails
/// at once and nothing goes online.
fn station_address(scenario: Scenario, songs: &[Song], music: &Path) -> Result<String> {
    if scenario != Scenario::Stream {
        let free = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let port = free.local_addr()?.port();
        return Ok(format!("http://127.0.0.1:{port}/night-jazz"));
    }
    if let Some(station) = STATION.get() {
        return Ok(station.address().to_string());
    }
    let song = songs
        .iter()
        .find(|song| song.body == Body::Music)
        .context("the station needs a song to play")?;
    let wav = std::fs::read(under(music, &song.file))?;
    let titles = songs
        .iter()
        .filter(|song| song.body == Body::Music)
        .take(2)
        .map(|song| crate::playlist::Entry::new(Location::Url(String::new()), song.meta()).name())
        .collect();
    let station = Station::start(Programme {
        audio: sound::endless_wav(&wav).context("the generated song isn't a WAV file")?,
        head: 44,
        content_type: "audio/wav",
        name: "Night Jazz".into(),
        kbps: sound::RATE * 16 / 1000,
        titles,
        title_every: TITLE_EVERY,
        drop_first_after: None,
        down_for: std::time::Duration::ZERO,
    })?;
    let address = station.address().to_string();
    let _ = STATION.set(station);
    Ok(address)
}

/// The everyday row the CUE scenario plays: the album's third track.
const CUE_PLAYING: usize = 13 + 2;

/// Prepare `scenario` under `root`: a fresh data folder of its own with its
/// settings and playlist, and the music it needs in the shared Music folder.
fn prepare(scenario: Scenario, root: &Path, write_music: WriteMusic) -> Result<Stage> {
    let data_dir = root.join(scenario.name());
    if data_dir.exists() {
        std::fs::remove_dir_all(&data_dir)
            .with_context(|| format!("cannot clear {}", data_dir.display()))?;
    }
    std::fs::create_dir_all(&data_dir)?;
    let music = root.join("Music");
    let (songs, mut start) = plan(scenario, &data_dir);
    for song in songs.iter().filter(|song| song.body != Body::Stream) {
        place(&under(&music, &song.file), song, write_music)?;
    }
    let mut rows = entries(&songs, &music);
    let address = station_address(scenario, &songs, &music)?;
    for row in &mut rows {
        if let Location::Url(url) = &mut row.location {
            url.clone_from(&address);
        }
    }
    match scenario {
        Scenario::Cue => {
            rows = with_cue_album(rows, &music, write_music)?;
            start.play = Some(CUE_PLAYING);
        }
        Scenario::NoAudio => {
            let downloads = data_dir.join("Downloads");
            std::fs::create_dir_all(downloads.join("Receipts"))?;
            std::fs::write(downloads.join("IMG_2041.jpg"), b"not a photo")?;
            std::fs::write(downloads.join("lease-2024.pdf"), b"not a lease")?;
            std::fs::write(downloads.join("Receipts").join("march.txt"), b"coffee")?;
        }
        Scenario::BadPlaylist => {
            std::fs::write(
                data_dir.join("Road trip.m3u8"),
                "#EXTM3U\n# nothing was saved\n",
            )?;
        }
        _ => {}
    }
    if rows.len() < start.play.map_or(0, |row| row + 1) {
        bail!("scenario {}: no row to play", scenario.name());
    }
    crate::config::write_atomic(
        &crate::config::playlist_path(&data_dir),
        &store::to_json(&rows, &crate::playlist::Round::default())?,
    )?;
    // A first launch's settings (G10); the equalizer shows where the
    // scenario is about it. The update check stays off: nothing goes online.
    let settings = Settings {
        show_equalizer: matches!(scenario, Scenario::Playing),
        ..Settings::default()
    };
    settings.save(&crate::config::settings_path(&data_dir))?;
    Ok(Stage {
        scenario,
        data_dir,
        music,
        hidden: matches!(
            scenario,
            Scenario::Card | Scenario::CardLong | Scenario::CardBare
        ),
        start,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Root {
            let dir = std::env::temp_dir().join(format!(
                "bitstream-scenario-test-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            Root(dir)
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Generated music half a second long, so the tests stay quick.
    fn short_music(path: &Path, song: &Song) -> std::io::Result<()> {
        sound::write(path, song.seed(), 0.5)
    }

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_switch_names_a_scenario_and_leaves_the_rest() {
        let (rest, scenario) = split_args(args(&["--scenario", "card", "a.mp3"])).unwrap();
        assert_eq!(scenario, Some(Scenario::Card));
        assert_eq!(rest, args(&["a.mp3"]));
        let (rest, scenario) = split_args(args(&["--scenario=long-info"])).unwrap();
        assert_eq!(scenario, Some(Scenario::LongInfo));
        assert!(rest.is_empty());
        let (rest, scenario) = split_args(args(&["--add", "b.flac"])).unwrap();
        assert_eq!(scenario, None);
        assert_eq!(rest, args(&["--add", "b.flac"]));
    }

    #[test]
    fn song_files_use_the_system_s_separators() {
        let path = under(
            Path::new("Music"),
            "Kalyna Drift/2019 - Late Trams/01 Podil at Six.wav",
        );
        let parts: Vec<_> = path
            .iter()
            .map(|part| part.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            parts,
            [
                "Music",
                "Kalyna Drift",
                "2019 - Late Trams",
                "01 Podil at Six.wav"
            ]
        );
    }

    #[test]
    fn a_missing_or_unknown_name_lists_the_scenarios() {
        let missing = split_args(args(&["--scenario"])).unwrap_err();
        assert!(missing.contains("needs a name") && missing.contains("hundred-hours"));
        let unknown = split_args(args(&["--scenario", "karaoke"])).unwrap_err();
        assert!(unknown.starts_with("there is no scenario \"karaoke\""));
        assert!(unknown.contains("empty, playing, broken"));
    }

    #[test]
    fn every_scenario_has_a_name_of_its_own() {
        for scenario in Scenario::ALL {
            assert_eq!(Scenario::named(scenario.name()), Some(scenario));
        }
        let mut names: Vec<_> = Scenario::ALL.map(Scenario::name).to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Scenario::ALL.len());
    }

    #[test]
    fn every_scenario_prepares_its_own_data_and_rows_to_act_on() {
        let root = Root::new("all");
        for scenario in Scenario::ALL {
            let stage = prepare(scenario, &root.0, &short_music).unwrap();
            assert_eq!(stage.data_dir, root.0.join(scenario.name()));
            let rows = store::load_with_round(&crate::config::playlist_path(&stage.data_dir)).0;
            let settings = Settings::load(&crate::config::settings_path(&stage.data_dir));
            assert!(settings.show_playlist && !settings.update_check);
            let start = &stage.start;
            for row in start.play.iter().chain(&start.queue) {
                assert!(*row < rows.len(), "{scenario:?} row {row}");
            }
            if let Some((first, last)) = start.select {
                assert!(first <= last && last < rows.len(), "{scenario:?}");
            }
            if let Some(row) = start.play
                && let Location::File(path) = &rows[row].location
            {
                let expected = !matches!(scenario, Scenario::Missing);
                assert_eq!(path.exists(), expected, "{scenario:?}");
            }
        }
    }

    #[test]
    fn a_scenario_starts_from_fresh_data_and_keeps_its_music() {
        let root = Root::new("fresh");
        let stage = prepare(Scenario::Playing, &root.0, &short_music).unwrap();
        let stray = stage.data_dir.join("resume.json");
        std::fs::write(&stray, "{}").unwrap();
        let song = under(&stage.music, &library::late_trams()[0].file);
        let made = std::fs::metadata(&song).unwrap().modified().unwrap();
        prepare(Scenario::Playing, &root.0, &short_music).unwrap();
        assert!(!stray.exists(), "the last run's data is gone");
        assert_eq!(
            std::fs::metadata(&song).unwrap().modified().unwrap(),
            made,
            "the music is written once"
        );
    }

    #[test]
    fn the_rows_are_what_their_names_say() {
        let root = Root::new("rows");
        let stage = prepare(Scenario::Broken, &root.0, &short_music).unwrap();
        let rows = store::load_with_round(&crate::config::playlist_path(&stage.data_dir)).0;
        let file = |row: usize| rows[row].location.file().unwrap().to_path_buf();
        let open = |row: usize| {
            crate::audio::Decoder::open(&crate::audio::Input::File(file(row)), None, 48_000).err()
        };
        assert_eq!(
            open(library::EVERYDAY_DAMAGED),
            Some(crate::audio::LoadError::Damaged)
        );
        assert_eq!(
            open(library::EVERYDAY_UNSUPPORTED),
            Some(crate::audio::LoadError::Unsupported)
        );
        assert!(!file(library::EVERYDAY_MISSING).exists());
        assert!(matches!(
            rows[library::EVERYDAY_STREAM].location,
            Location::Url(_)
        ));
        let tags = crate::tags::read(&file(library::EVERYDAY_PLAYING)).unwrap();
        assert_eq!(tags.title.as_deref(), Some("Ice on the Dnipro"));
        assert_eq!(tags.album_artist.as_deref(), Some("Kalyna Drift"));
        assert_eq!(tags.year.as_deref(), Some("2019"));
        assert_eq!(tags.track, Some(3));
        let playing = crate::audio::Input::File(file(library::EVERYDAY_PLAYING));
        let mut source = crate::audio::Source::open(&playing, None).unwrap();
        assert!(
            source.next().unwrap().is_some(),
            "the tagged file still plays"
        );
        assert_eq!(
            crate::tags::read(&file(library::EVERYDAY_UNTAGGED)).unwrap(),
            crate::tags::Fields::default()
        );
    }

    #[test]
    fn the_cue_scenario_reads_its_album_through_the_sheet() {
        let root = Root::new("cue");
        let stage = prepare(Scenario::Cue, &root.0, &short_music).unwrap();
        let rows = store::load_with_round(&crate::config::playlist_path(&stage.data_dir)).0;
        assert_eq!(rows.len(), 13 + library::DELTA.len());
        let playing = &rows[CUE_PLAYING];
        assert_eq!(playing.meta.title.as_deref(), Some("Salt Marsh"));
        assert_eq!(playing.meta.artist.as_deref(), Some("Sea of Reeds"));
        assert_eq!(playing.span.map(|span| span.number), Some(3));
        assert!(playing.sheet.is_some());
    }

    #[test]
    fn the_failures_find_nothing_to_add_or_nowhere_to_save() {
        let root = Root::new("failures");
        let stage = prepare(Scenario::NoAudio, &root.0, &short_music).unwrap();
        let (folder, replace) = stage.start.add.clone().unwrap();
        assert!(!replace && folder.is_dir());
        assert!(scan::expand(vec![folder]).is_empty());
        let stage = prepare(Scenario::BadPlaylist, &root.0, &short_music).unwrap();
        let (list, replace) = stage.start.add.clone().unwrap();
        assert!(replace);
        assert!(scan::expand(vec![list]).is_empty());
        let stage = prepare(Scenario::SaveFailed, &root.0, &short_music).unwrap();
        let target = stage.start.save_to.unwrap();
        assert!(!target.parent().unwrap().exists());
    }

    #[test]
    fn only_the_card_scenarios_start_hidden() {
        let root = Root::new("hidden");
        for scenario in [Scenario::Card, Scenario::Empty, Scenario::CardBare] {
            let stage = prepare(scenario, &root.0, &short_music).unwrap();
            assert_eq!(stage.hidden, scenario != Scenario::Empty);
        }
    }
}
