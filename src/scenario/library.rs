//! The music data of the scenarios: albums, singles, a stream and broken
//! files with tags and lengths like a real library's (unslop 4.7). The
//! artists and albums are made up; the music is generated (`sound`).

use crate::media::{Format, TrackMeta};

/// What a scenario's row is on the disk.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Body {
    /// Generated music of the song's length, tagged.
    Music,
    /// A file of a playable kind whose bytes are no audio.
    Damaged,
    /// A SID tune, the one format the player refuses (spec 10).
    Unsupported,
    /// No file at all.
    Missing,
    /// An internet radio address.
    Stream,
}

/// The stream properties a row states, as lofty would have read them from
/// the real file. Generated music states CD values, so the display looks
/// like a real library's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    pub format: Format,
    pub kbps: u32,
    pub rate: u32,
    pub bits: Option<u8>,
    pub channels: u8,
}

pub const CD: Quality = Quality {
    format: Format::Wav,
    kbps: 1411,
    rate: 44_100,
    bits: Some(16),
    channels: 2,
};
const FLAC: Quality = Quality {
    format: Format::Flac,
    kbps: 912,
    rate: 44_100,
    bits: Some(16),
    channels: 2,
};
const HI_RES: Quality = Quality {
    format: Format::Flac,
    kbps: 2_917,
    rate: 96_000,
    bits: Some(24),
    channels: 2,
};
const MP3: Quality = Quality {
    format: Format::Mp3,
    kbps: 256,
    rate: 44_100,
    bits: None,
    channels: 2,
};

/// One row of a scenario's playlist.
#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    /// Under the scenario's Music folder; the address of a stream.
    pub file: String,
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub year: Option<u32>,
    /// The number on its album, and how many the album has.
    pub track: Option<(u32, u32)>,
    pub genre: Option<String>,
    pub comment: Option<String>,
    pub seconds: Option<u32>,
    pub quality: Option<Quality>,
    pub body: Body,
}

impl Song {
    fn new(file: impl Into<String>, seconds: u32, body: Body, quality: Quality) -> Song {
        Song {
            file: file.into(),
            artist: None,
            title: None,
            album: None,
            album_artist: None,
            year: None,
            track: None,
            genre: None,
            comment: None,
            seconds: Some(seconds),
            quality: Some(quality),
            body,
        }
    }

    /// A Commodore 64 SID tune: the one format the player refuses (spec 10),
    /// so nothing reads its tags or stream.
    fn sid(file: &str, seconds: u32) -> Song {
        Song {
            quality: None,
            ..Song::new(file, seconds, Body::Unsupported, MP3)
        }
    }

    fn stream(address: &str, title: &str) -> Song {
        Song {
            title: Some(title.into()),
            seconds: None,
            quality: None,
            ..Song::new(address, 0, Body::Stream, MP3)
        }
    }

    fn by(mut self, artist: &str, title: &str) -> Song {
        self.artist = Some(artist.into());
        self.title = Some(title.into());
        self
    }

    fn on(mut self, album: &str, year: u32, number: u32, of: u32, genre: &str) -> Song {
        self.album = Some(album.into());
        self.album_artist.clone_from(&self.artist);
        self.year = Some(year);
        self.track = Some((number, of));
        self.genre = Some(genre.into());
        self
    }

    fn note(mut self, comment: &str) -> Song {
        self.comment = Some(comment.into());
        self
    }

    /// What the playlist keeps for the row: the tags and stream properties
    /// the scan would have read.
    pub fn meta(&self) -> TrackMeta {
        TrackMeta {
            artist: self.artist.clone(),
            title: self.title.clone(),
            album: self.album.clone(),
            track: self.track.map(|(number, _)| number),
            duration: self.seconds.map(f64::from),
            kbps: self.quality.map(|q| q.kbps),
            sample_rate: self.quality.map(|q| q.rate),
            bit_depth: self.quality.and_then(|q| q.bits),
            channels: self.quality.map(|q| q.channels),
            format: self.quality.map(|q| q.format),
            about: Some(crate::media::About {
                genre: self.genre.clone(),
                year: self.year.map(|year| year.to_string()),
                bpm: None,
            }),
        }
    }

    /// The seed of the song's generated music: its file name, so the same
    /// song sounds the same on every run.
    pub fn seed(&self) -> u64 {
        self.file.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }
}

const KALYNA: &str = "Kalyna Drift";
const LATE_TRAMS: &str = "Late Trams";

/// "Late Trams" by Kalyna Drift: an indie folk album ripped from CD.
pub fn late_trams() -> Vec<Song> {
    let songs = [
        ("Podil at Six", 227),
        ("Late Trams", 252),
        ("Ice on the Dnipro", 292),
        ("Paper Lanterns", 161),
        ("Bread and Salt", 238),
        ("Kyiv, January", 266),
        ("Window Light", 189),
        ("The Last Ferry", 273),
    ];
    let total = songs.len() as u32;
    songs
        .iter()
        .zip(1..)
        .map(|(&(title, seconds), number)| {
            let file = format!("{KALYNA}/2019 - {LATE_TRAMS}/{number:02} {title}.wav");
            Song::new(file, seconds, Body::Music, CD)
                .by(KALYNA, title)
                .on(LATE_TRAMS, 2019, number, total, "Indie folk")
        })
        .collect()
}

/// The playlist most scenarios open with: an album, an untagged rip, a
/// format the prototype doesn't play, a damaged file, a missing one and a
/// stream, in that order (`EVERYDAY_*` name their rows).
pub fn everyday() -> Vec<Song> {
    let mut songs = late_trams();
    songs[2] = songs[2]
        .clone()
        .note("Recorded in one take at the band's rehearsal room on Podil.");
    songs.extend([
        Song::new("Rips/Track 07.wav", 196, Body::Music, CD),
        Song::sid("Pixel Kozak/Steppe Run.sid", 188).by("Pixel Kozak", "Steppe Run"),
        Song::new(
            "Sea of Reeds/2021 - Delta/02 Tern.flac",
            314,
            Body::Damaged,
            HI_RES,
        )
        .by("Sea of Reeds", "Tern")
        .on("Delta", 2021, 2, 7, "Ambient"),
        Song::new(
            "Hromada Brass/Kolomyika for Andriy.mp3",
            211,
            Body::Missing,
            MP3,
        )
        .by("Hromada Brass", "Kolomyika for Andriy"),
        // The address is set when the scenario is prepared: a station on
        // this machine, or a port nothing listens on (`scenario::stations`).
        Song::stream("http://127.0.0.1/night-jazz", "Night Jazz"),
    ]);
    songs
}

/// Rows of [`everyday`].
pub const EVERYDAY_PLAYING: usize = 2;
pub const EVERYDAY_UNTAGGED: usize = 8;
pub const EVERYDAY_UNSUPPORTED: usize = 9;
pub const EVERYDAY_DAMAGED: usize = 10;
pub const EVERYDAY_MISSING: usize = 11;
pub const EVERYDAY_STREAM: usize = 12;

/// Very long names: a live classical recording, a field recording with a
/// Cyrillic title, an untagged rehearsal take, a band with a long name, an
/// hour-long mix; then two ordinary songs.
pub fn long_titles() -> Vec<Song> {
    let trams = late_trams();
    vec![
        Song::new(
            "Classical/Beethoven - Symphonies (Hlibov Chamber Ensemble, 1998 live)/2-02 Symphony No. 3 - II. Marcia funebre.wav",
            461,
            Body::Music,
            CD,
        )
        .by(
            "Hlibov Chamber Ensemble, Kyiv Municipal Choir and Ostap Lysak (conductor)",
            "Symphony No. 3 in E-flat major, Op. 55 'Eroica': II. Marcia funebre. Adagio assai (live at the Organ Hall, 14 March 1998)",
        )
        .on(
            "Beethoven: The Nine Symphonies, Complete Live Recordings 1998 (Remastered), Disc 2 of 5",
            1998,
            2,
            6,
            "Classical",
        )
        .note("Recorded live at the Organ Hall, Kyiv. Remastered from the original DAT tapes in 2021."),
        Song::new(
            "Field recordings/Ансамбль Полонина - Коломийки з Верховини (весілля в Криворівні, 1987).wav",
            238,
            Body::Music,
            CD,
        )
        .by(
            "Ансамбль Полонина",
            "Коломийки з Верховини, записані на весіллі в Криворівні, серпень 1987 року",
        )
        .on("Польові записи Гуцульщини, 1985-1991", 1987, 11, 24, "Folk"),
        Song::new(
            "Rehearsals/2019-11-02 rehearsal room, take 4, full band with the new bridge and the long outro.wav",
            127,
            Body::Music,
            CD,
        ),
        Song::new(
            "Wednesday Evening Society/Hum.wav",
            112,
            Body::Music,
            CD,
        )
        .by("Wednesday Evening Society for Slow Music and Strong Tea", "Hum")
        .on(
            "Collected Singles and B-Sides, Volume Two (2009-2016)",
            2017,
            14,
            21,
            "Indie",
        ),
        Song::new(
            "Small Hours Radio/Live set, 31 December 2022 (continuous mix).mp3",
            4_325,
            Body::Missing,
            MP3,
        )
        .by("Small Hours Radio", "Live set, 31 December 2022 (continuous mix)"),
        trams[0].clone(),
        trams[1].clone(),
    ]
}

/// Rows of [`long_titles`].
pub const LONG_CLASSICAL: usize = 0;
pub const LONG_CYRILLIC: usize = 1;

/// "Delta" by Sea of Reeds as one file and its CUE sheet: the sheet's
/// tracks and their lengths in seconds.
pub const DELTA: [(&str, u32); 4] = [
    ("Low Water", 258),
    ("Tern", 227),
    ("Salt Marsh", 245),
    ("The Long Shore", 302),
];

/// The one file of an album kept with its CUE sheet: no tags of its own,
/// the sheet names the tracks.
pub fn album_file(file: &str, seconds: u32) -> Song {
    Song::new(file, seconds, Body::Music, CD)
}

/// The CUE sheet of [`DELTA`] for the album file `audio`.
pub fn delta_sheet(audio: &str) -> String {
    let mut sheet = format!(
        "REM GENRE Ambient\nREM DATE 2021\nPERFORMER \"Sea of Reeds\"\nTITLE \"Delta\"\nFILE \"{audio}\" WAVE\n"
    );
    let mut start = 0;
    for (number, (title, seconds)) in DELTA.iter().enumerate() {
        sheet.push_str(&format!(
            "  TRACK {:02} AUDIO\n    TITLE \"{title}\"\n    INDEX 01 {:02}:{:02}:00\n",
            number + 1,
            start / 60,
            start % 60
        ));
        start += seconds;
    }
    sheet
}

/// Made-up artists, album words and title words for a big library.
const ARTISTS: [&str; 30] = [
    "Kalyna Drift",
    "Dvir Quartet",
    "Sea of Reeds",
    "Hromada Brass",
    "Nichna Zmina",
    "Small Hours Radio",
    "Low Ceiling",
    "Tram 18",
    "Orchard Static",
    "The Salt Steppe",
    "Bilyi Shum",
    "Northern Bypass",
    "Kava i Dym",
    "Late Bloomers Club",
    "Tykhi Vody",
    "Signal Hill Choir",
    "Yellow Flat",
    "Pidval",
    "Marta and the Ferrymen",
    "Sixth Floor Walk-up",
    "Ostriv",
    "Lviv Kite Club",
    "Vechirnii Dzvin",
    "Rooftop Antenna",
    "Kurai",
    "Second Shift",
    "Polova",
    "Glass Bay",
    "Teplyi Veter",
    "Dovha Doroha",
];
const ALBUM_FIRST: [&str; 14] = [
    "Late", "Small", "Quiet", "Winter", "Night", "Salt", "Paper", "Long", "Northern", "Second",
    "Low", "Empty", "Yellow", "Open",
];
const ALBUM_SECOND: [&str; 12] = [
    "Trams", "Rooms", "Rivers", "Hours", "Fields", "Lights", "Streets", "Harbours", "Windows",
    "Letters", "Bridges", "Weather",
];
const TITLE_WORDS: [&str; 24] = [
    "Morning", "Ferry", "Lanterns", "Bread", "January", "Window", "Shift", "Platform", "Snow",
    "Radio", "Balcony", "Tea", "Smoke", "Summer", "Cassette", "Orchard", "Station", "Blue",
    "Letter", "Coast", "Kitchen", "Overpass", "Swallows", "Dust",
];
const TITLE_ENDINGS: [&str; 5] = ["", "", "", " (Live)", " (Demo)"];

/// A big library of `count` rows, album by album, the same on every run:
/// lengths from a minute and a half to six and a half, about four on
/// average, and every 250th row with no
/// known length (its tags couldn't be read). The files aren't on the disk.
pub fn library(count: usize) -> Vec<Song> {
    let mut rng = fastrand::Rng::with_seed(1198);
    let mut songs = Vec::with_capacity(count);
    while songs.len() < count {
        let artist = ARTISTS[rng.usize(..ARTISTS.len())];
        let album = format!(
            "{} {}",
            ALBUM_FIRST[rng.usize(..ALBUM_FIRST.len())],
            ALBUM_SECOND[rng.usize(..ALBUM_SECOND.len())]
        );
        let year = rng.u32(1994..=2024);
        let tracks = rng.u32(7..=14);
        for number in 1..=tracks {
            let title = format!(
                "{} {}{}",
                TITLE_WORDS[rng.usize(..TITLE_WORDS.len())],
                TITLE_WORDS[rng.usize(..TITLE_WORDS.len())],
                TITLE_ENDINGS[rng.usize(..TITLE_ENDINGS.len())]
            );
            let seconds = 90 + rng.u32(0..150) + rng.u32(0..150);
            let file = format!("{artist}/{year} - {album}/{number:02} {title}.flac");
            let mut song = Song::new(file, seconds, Body::Missing, FLAC)
                .by(artist, &title)
                .on(&album, year, number, tracks, "Indie");
            if (songs.len() + 1) % 250 == 0 {
                song.seconds = None;
            }
            songs.push(song);
        }
    }
    songs.truncate(count);
    songs
}

/// The library past a hundred hours: its size, the row that plays, and the
/// rows selected.
pub const BIG: usize = 1_641;
pub const BIG_PLAYING: usize = 1_202;
pub const BIG_SELECTED: (usize, usize) = (1_180, 1_391);

#[cfg(test)]
mod tests {
    use super::*;

    fn hours(songs: &[Song]) -> f64 {
        songs
            .iter()
            .filter_map(|s| s.seconds)
            .map(f64::from)
            .sum::<f64>()
            / 3600.
    }

    #[test]
    fn the_everyday_playlist_holds_every_kind_of_row() {
        let songs = everyday();
        assert_eq!(songs.len(), 13);
        assert_eq!(songs[EVERYDAY_PLAYING].body, Body::Music);
        assert_eq!(songs[EVERYDAY_UNTAGGED].title, None, "a rip with no tags");
        assert_eq!(songs[EVERYDAY_UNSUPPORTED].body, Body::Unsupported);
        assert_eq!(songs[EVERYDAY_DAMAGED].body, Body::Damaged);
        assert_eq!(songs[EVERYDAY_MISSING].body, Body::Missing);
        assert_eq!(songs[EVERYDAY_STREAM].body, Body::Stream);
        assert_eq!(songs[EVERYDAY_STREAM].seconds, None);
        assert!(
            songs[EVERYDAY_DAMAGED].file.ends_with(".flac"),
            "a playable kind"
        );
    }

    #[test]
    fn an_album_track_reads_like_its_tags() {
        let song = &late_trams()[2];
        let meta = song.meta();
        assert_eq!(meta.artist.as_deref(), Some("Kalyna Drift"));
        assert_eq!(meta.title.as_deref(), Some("Ice on the Dnipro"));
        assert_eq!(meta.album.as_deref(), Some("Late Trams"));
        assert_eq!(meta.track, Some(3));
        assert_eq!(meta.duration, Some(292.));
        assert_eq!(meta.format, Some(Format::Wav));
        assert_eq!(song.track, Some((3, 8)));
        assert_eq!(
            song.file,
            "Kalyna Drift/2019 - Late Trams/03 Ice on the Dnipro.wav"
        );
        let stream = &everyday()[EVERYDAY_STREAM];
        assert_eq!(stream.meta().format, None, "a stream says nothing yet");
    }

    #[test]
    fn songs_differ_by_seed_and_keep_it() {
        let songs = late_trams();
        assert_eq!(songs[0].seed(), late_trams()[0].seed());
        assert_ne!(songs[0].seed(), songs[1].seed());
    }

    #[test]
    fn long_names_are_long() {
        let songs = long_titles();
        let classical = &songs[LONG_CLASSICAL];
        assert!(classical.meta().title.unwrap().len() > 100);
        assert!(classical.artist.as_ref().unwrap().len() > 60);
        assert!(songs[LONG_CYRILLIC].title.as_ref().unwrap().chars().count() > 60);
        assert!(songs.iter().any(|s| s.title.is_none() && s.file.len() > 80));
        assert!(
            songs.iter().any(|s| s.seconds > Some(3_600)),
            "a length with hours"
        );
    }

    #[test]
    fn the_big_library_passes_a_hundred_hours() {
        let songs = library(BIG);
        assert_eq!(songs.len(), BIG);
        assert!(hours(&songs) > 100., "{}", hours(&songs));
        assert_eq!(songs.iter().filter(|s| s.seconds.is_none()).count(), 6);
        assert_eq!(songs, library(BIG), "the same on every run");
        let (first, last) = BIG_SELECTED;
        assert!(
            (first..=last).contains(&BIG_PLAYING),
            "the playing row is selected"
        );
        assert!(last < BIG);
        let lengths: Vec<u32> = songs.iter().filter_map(|s| s.seconds).collect();
        assert!(lengths.iter().all(|&s| (90..390).contains(&s)));
    }

    #[test]
    fn the_cue_sheet_starts_each_track_where_the_last_ended() {
        let sheet = delta_sheet("Sea of Reeds - Delta.wav");
        assert!(sheet.contains("FILE \"Sea of Reeds - Delta.wav\" WAVE"));
        assert!(sheet.contains("TRACK 01 AUDIO\n    TITLE \"Low Water\"\n    INDEX 01 00:00:00"));
        assert!(sheet.contains("TRACK 03 AUDIO\n    TITLE \"Salt Marsh\"\n    INDEX 01 08:05:00"));
        let parsed = crate::playlist::cue::parse(&sheet);
        assert_eq!(parsed.files[0].tracks.len(), DELTA.len());
    }
}
