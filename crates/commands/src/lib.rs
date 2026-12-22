//! What Bitstream can be told from outside (spec 8.1, BS60): the commands as
//! the player takes them, how they are written, and the help. The player and
//! `bitstream-do` share it, so both always mean the same.

pub mod guide;
mod help;
mod read;
mod words;

pub use help::TOPICS;
pub use read::read;

use outside::App;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The player behind the door. A debug build has its own channel, as it has
/// its own data, so it can run beside an installed Bitstream.
pub const APP: App = App {
    name: "Bitstream",
    id: if cfg!(debug_assertions) {
        "net.burakov.Bitstream-Dev"
    } else {
        "net.burakov.Bitstream"
    },
    program: "bitstream",
    quiet: "--minimized",
};

/// The tags a file can have (spec 6.1), as an option names them:
/// "--album-artist".
pub const TAGS: [&str; 13] = [
    "track",
    "disc",
    "bpm",
    "title",
    "artist",
    "album",
    "album-artist",
    "year",
    "genre",
    "comment",
    "composer",
    "publisher",
    "lyrics",
];

/// The equalizer's bands (spec 5), as a command names them.
pub const BANDS: [&str; 10] = [
    "60", "170", "310", "600", "1k", "3k", "6k", "12k", "14k", "16k",
];

const ON_OFF: &str = "on | off";
const SPEEDS: &str = "slowest | slower | medium | faster | fastest";
const KEYS: &str = "<keys, like Shift+Alt+B> | none";

/// Every setting (spec 11) and what it can be.
pub const SETTINGS: [(&str, &str); 30] = [
    ("always-on-top", ON_OFF),
    ("scale", "75 | 85 | 100 | 125 | 150 | 200"),
    ("playlist-height", "<120 or more>"),
    ("clock", "elapsed | remaining"),
    ("track-card", "always | when-hidden | off"),
    ("tray-animation", ON_OFF),
    ("launch-at-login", ON_OFF),
    ("output-device", "default | <name>"),
    ("exclusive-mode", "on | off (Windows only)"),
    ("replay-gain", "off | track | album"),
    ("resume", ON_OFF),
    ("visualization", "spectrum | oscilloscope | off"),
    ("spectrum-style", "normal | fire | line"),
    ("spectrum-bands", "thick | thin"),
    ("spectrum-peaks", ON_OFF),
    ("bar-falloff", SPEEDS),
    ("peak-falloff", SPEEDS),
    ("oscilloscope-style", "dots | lines | solid"),
    ("hotkey-previous", KEYS),
    ("hotkey-play-pause", KEYS),
    ("hotkey-next", KEYS),
    ("hotkey-stop", KEYS),
    ("hotkey-volume-up", KEYS),
    ("hotkey-volume-down", KEYS),
    ("hotkey-show-window", KEYS),
    ("hotkeys", "default"),
    ("explorer-menu", "on | off (Windows only)"),
    ("update-check", ON_OFF),
    ("tell-ai-agents", ON_OFF),
    ("default-player", "(no value: opens the system's page)"),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Command {
    State,
    /// Go on, or play this track from its start.
    Play(Option<Track>),
    Pause,
    Stop,
    Next,
    Previous,
    Seek(Seek),
    Volume(Volume),
    /// From -1, left, to 1, right.
    Balance(f32),
    Shuffle(bool),
    Repeat(Repeat),
    List(Listing),
    /// The genres of the playlist, and how many tracks have each.
    Genres,
    Add {
        /// Full paths and addresses.
        what: Vec<String>,
        /// The end when none.
        before: Option<Track>,
        play: bool,
    },
    Remove(Removal),
    Move {
        tracks: Vec<Which>,
        /// The end when none.
        before: Option<Track>,
    },
    Sort(SortBy),
    Mix,
    Reverse,
    Select(Selection),
    Queue {
        tracks: Vec<Which>,
        on: bool,
    },
    OpenList(PathBuf),
    SaveList(PathBuf),
    DeleteFiles(Vec<Which>),
    Reveal(Vec<Which>),
    Tags {
        tracks: Vec<Which>,
        /// Where to put the first track's cover.
        cover: Option<PathBuf>,
    },
    SetTags(TagChange),
    FindInfo(Vec<Which>),
    /// How it stands when none.
    Equalizer(Option<Curve>),
    Preset(Preset),
    Settings,
    Set {
        name: String,
        value: String,
    },
    Show(Option<Part>),
    Hide(Option<Section>),
    Minimize,
    Quit,
    Update(Update),
}

/// How a caller names one track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Track {
    Current,
    /// Its place in the playlist, from 1.
    Place(usize),
    /// The id the player gave it, good until the player quits.
    Id(u64),
}

/// How a caller names tracks; several of these add up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Which {
    One(Track),
    /// From this place to that one, both included.
    Places(usize, usize),
    Selected,
    All,
}

/// In seconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Seek {
    To(f64),
    By(f64),
}

/// In percent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Volume {
    To(u8),
    By(i16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Repeat {
    Off,
    All,
    One,
}

/// Which tracks "list" tells about, and in what order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub search: Option<String>,
    pub genre: Option<String>,
    pub selected: bool,
    pub queued: bool,
    pub order: Order,
    /// The first to tell, from 1, and how many.
    pub from: usize,
    pub count: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Order {
    #[default]
    List,
    /// Never played first, then the longest ago.
    LastPlayed,
    /// The least played first.
    Plays,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Removal {
    Tracks(Vec<Which>),
    AllBut(Vec<Which>),
    /// Those whose file is gone.
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SortBy {
    Title,
    FileName,
    Path,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Selection {
    Tracks(Vec<Which>),
    None,
    Invert,
}

/// What "set-tags" writes, and to which tracks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagChange {
    pub tracks: Vec<Which>,
    /// Names out of [`TAGS`]; an empty value clears the tag.
    pub tags: Vec<(String, String)>,
    pub cover: Option<Cover>,
    /// A candidate "find-info" named, from 1.
    pub found: Option<usize>,
    /// The candidate's values replace the ones a track has; without, they
    /// fill the empty ones.
    pub replace: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cover {
    Remove,
    /// The picture in this file.
    From(PathBuf),
}

/// In dB.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Curve {
    On(bool),
    Auto(bool),
    Preamp(f32),
    /// One band, by its place in [`BANDS`].
    Band(usize, f32),
    Bands([f32; 10]),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Preset {
    List,
    Load(String),
    Save(String),
    Rename { old: String, new: String },
    Delete(String),
    Reset,
}

/// What "show" brings into sight with the window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Part {
    Playlist,
    Equalizer,
    Settings,
    Info(Vec<Which>),
    Search(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Section {
    Playlist,
    Equalizer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Update {
    Check,
    Install,
}

impl Command {
    /// Whether a player that isn't running is started for it.
    pub fn starts(&self) -> bool {
        !matches!(self, Command::State | Command::Quit)
    }

    /// Whether it works through files or asks the network, so its answer can
    /// take a while.
    pub fn is_long(&self) -> bool {
        matches!(
            self,
            Command::Add { .. }
                | Command::OpenList(_)
                | Command::SaveList(_)
                | Command::DeleteFiles(_)
                | Command::Tags { .. }
                | Command::SetTags(_)
                | Command::FindInfo(_)
                | Command::Update(_)
        )
    }
}
