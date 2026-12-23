//! The playlist (spec 6): its entries, which one is current, the queue, and
//! the order of play: what Next and Previous pick and what follows when a
//! track ends, with the queue, shuffle and repeat (spec 3).
//!
//! Entries carry an id of their own, so the current track, the queue and the
//! shuffle history stay right while the list is sorted, reordered or cut.

pub mod cue;
mod edit;
pub mod listfile;
pub mod reader;
pub mod scan;
pub mod store;

pub use edit::{
    Added, CopyText, Deletion, Reveal, RevealPlan, SortKey, natural_cmp, plan_reveal, search,
};

use crate::media::TrackMeta;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Repeat cycles off, the whole playlist, one track (spec 3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn next(self) -> Repeat {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }

    /// The toggle's text.
    pub fn label(self) -> &'static str {
        match self {
            Repeat::Off => "Repeat",
            Repeat::All => "Repeat all",
            Repeat::One => "Repeat one",
        }
    }
}

/// Why the next track is wanted: the user asked, or the track ran out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advance {
    User,
    TrackEnd,
}

/// Where a track comes from: a file, or an internet radio stream.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Location {
    File(PathBuf),
    Url(String),
}

impl Location {
    /// A line of a playlist file or a typed address: a URL when it starts
    /// with a scheme ("http://", "https://"...), a path otherwise. A
    /// `file://` URL is the path it names.
    pub fn parse(text: &str) -> Location {
        let text = text.trim();
        if let Some(rest) = text.strip_prefix("file://") {
            return Location::File(PathBuf::from(file_url_path(rest, cfg!(windows))));
        }
        match text.split_once("://") {
            Some((scheme, _))
                if !scheme.is_empty()
                    && scheme
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '+') =>
            {
                Location::Url(text.to_string())
            }
            _ => Location::File(PathBuf::from(text)),
        }
    }

    pub fn file(&self) -> Option<&Path> {
        match self {
            Location::File(path) => Some(path),
            Location::Url(_) => None,
        }
    }

    /// What a track is called when its tags say nothing: the file name
    /// without its extension, or the address of a stream.
    pub fn fallback_name(&self) -> String {
        match self {
            Location::File(path) => path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
            Location::Url(url) => url.clone(),
        }
    }

    /// The file name with its extension, or the address.
    pub fn file_name(&self) -> String {
        match self {
            Location::File(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Location::Url(url) => url.clone(),
        }
    }

    /// The whole path, or the address.
    pub fn full(&self) -> String {
        match self {
            Location::File(path) => path.to_string_lossy().into_owned(),
            Location::Url(url) => url.clone(),
        }
    }
}

/// The path a `file://` URL names, `rest` being what follows the two
/// slashes. A host other than localhost is a network share, which `windows`
/// writes as a UNC path.
fn file_url_path(rest: &str, windows: bool) -> String {
    let decoded = percent_decode(rest);
    let (host, path) = decoded.split_at(decoded.find('/').unwrap_or(decoded.len()));
    // A drive letter after two slashes is a sloppy local path, not a host.
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        // file:///C:/Music/a.mp3 and file:///home/a.mp3 both keep one
        // leading slash for Unix paths and none before a drive letter.
        return match path.strip_prefix('/') {
            Some(after) if after.as_bytes().get(1) == Some(&b':') => after.to_string(),
            _ => path.to_string(),
        };
    }
    if host.as_bytes().get(1) == Some(&b':') {
        return decoded;
    }
    let share = format!("//{host}{path}");
    if windows {
        share.replace('/', "\\")
    } else {
        share
    }
}

/// `%20` and the other escapes of a `file://` URL.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[i], bytes.get(i + 1), bytes.get(i + 2)) {
            (b'%', Some(&h), Some(&l)) if hex(h).is_some() && hex(l).is_some() => {
                out.push((hex(h).unwrap_or(0) * 16 + hex(l).unwrap_or(0)) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The part of one file a CUE sheet makes a track of (spec 6): from `start`
/// to `end` seconds, or to the end of the file, and the track's number in the
/// sheet.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub start: f64,
    pub end: Option<f64>,
    pub number: u32,
}

pub struct Entry {
    /// Given by the playlist when the entry is added.
    id: u64,
    pub location: Location,
    pub meta: TrackMeta,
    pub span: Option<Span>,
    /// The CUE sheet a span came from: a saved playlist names the sheet,
    /// since a playlist file can't name part of a file.
    pub sheet: Option<PathBuf>,
    /// The song's place in its file, from 0, for a file that holds several
    /// (a game's soundtrack, a module's subsongs; spec 6).
    pub song: Option<u32>,
    pub selected: bool,
    /// Its tags are not read yet: the background reader fills them in
    /// (BS49).
    pub unread: bool,
    /// The track couldn't be played: its row shows it.
    pub failed: bool,
}

impl Entry {
    pub fn new(location: Location, meta: TrackMeta) -> Entry {
        Entry {
            id: 0,
            location,
            meta,
            span: None,
            sheet: None,
            song: None,
            selected: false,
            unread: false,
            failed: false,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// "Artist - Title" from the tags, or the file name without them.
    pub fn name(&self) -> String {
        crate::format::track_name(
            &self.meta,
            &fallback_name(&self.location, self.span, self.song),
        )
    }

    /// See [`track_key`].
    pub fn key(&self) -> String {
        track_key(&self.location, self.span, self.song)
    }
}

/// What a track is called when its tags give no title: the file name
/// without its extension, a stream's address; for a CUE track with no TITLE
/// line or a song of a file with no name of its own, the file's name and
/// its number ("CDImage, track 3"), so the tracks of one file don't all
/// read the same.
pub fn fallback_name(location: &Location, span: Option<Span>, song: Option<u32>) -> String {
    match (span, song) {
        (Some(span), _) => format!("{}, track {}", location.fallback_name(), span.number),
        (None, Some(song)) => format!("{}, track {}", location.fallback_name(), song + 1),
        (None, None) => location.fallback_name(),
    }
}

/// What names a track across launches: its path or address, plus its number
/// in a CUE sheet, or "::" and its number for a song of a file that holds
/// several. AUTO remembers presets by it (spec 5).
pub fn track_key(location: &Location, span: Option<Span>, song: Option<u32>) -> String {
    match (span, song) {
        (Some(span), _) => format!("{}#{}", location.full(), span.number),
        (None, Some(song)) => format!("{}::{}", location.full(), song + 1),
        (None, None) => location.full(),
    }
}

/// Track count and total length (spec 6, the bottom line). `unknown`: some
/// tracks have no known length, so the time is at least `seconds`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub count: usize,
    pub seconds: f64,
    pub unknown: bool,
}

/// The shuffle round by position in the list, kept in `playlist.json` so it
/// survives a restart (spec 3, BS32): the tracks already played in it, in
/// list order, the order they played in, for Previous, and the tracks
/// Previous stepped back over, for Next to replay (the last plays first).
/// Positions, since a track's id lasts only while the player runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Round {
    #[serde(default)]
    pub played: Vec<usize>,
    #[serde(default)]
    pub history: Vec<usize>,
    #[serde(default)]
    pub forward: Vec<usize>,
}

impl Round {
    pub fn is_empty(&self) -> bool {
        self.played.is_empty() && self.history.is_empty() && self.forward.is_empty()
    }
}

/// Where the track `choose` picked comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Shuffle's pick, the queue, or the next in the list.
    Fresh,
    /// Shuffle starts a new round with it.
    NewRound,
    /// A track Previous stepped back over, played again in its order.
    Forward,
}

#[derive(Default)]
pub struct Playlist {
    entries: Vec<Entry>,
    next_id: u64,
    current: Option<u64>,
    /// Where the current entry sits in `entries`.
    current_index: Option<usize>,
    /// Where the current entry was when it was removed: Next goes on with
    /// the track that took its place.
    gap: Option<usize>,
    /// Tracks played in this shuffle round, so shuffle plays each once.
    played: HashSet<u64>,
    /// The order shuffle played tracks in, for Previous.
    history: Vec<u64>,
    /// The tracks Previous stepped back over, the next to play last: Next
    /// replays them before shuffle picks a new track. A track picked by hand
    /// or from the queue drops them.
    forward: Vec<u64>,
    /// The shuffle round changed since the window last asked: it is saved
    /// with the list (spec 3, BS32).
    round_changed: bool,
    /// Tracks queued to play next, in order (spec 6, Q).
    queue: Vec<u64>,
    /// Where a Shift-click range starts.
    anchor: Option<u64>,
}

impl Playlist {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }

    pub fn current(&self) -> Option<(usize, &Entry)> {
        let index = self.current_index?;
        self.entries.get(index).map(|entry| (index, entry))
    }

    /// This shuffle round by position in the list (spec 3, BS32).
    pub fn round(&self) -> Round {
        let at: HashMap<u64, usize> = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.id, index))
            .collect();
        let mut played: Vec<usize> = self
            .played
            .iter()
            .filter_map(|id| at.get(id).copied())
            .collect();
        played.sort_unstable();
        let history = self
            .history
            .iter()
            .filter_map(|id| at.get(id).copied())
            .collect();
        let forward = self
            .forward
            .iter()
            .filter_map(|id| at.get(id).copied())
            .collect();
        Round {
            played,
            history,
            forward,
        }
    }

    /// Take up the round saved with the list; positions past its end are
    /// left out.
    pub fn restore_round(&mut self, round: &Round) {
        let id = |index: &usize| self.entries.get(*index).map(|entry| entry.id);
        self.played = round.played.iter().filter_map(id).collect();
        self.history = round.history.iter().filter_map(id).collect();
        self.forward = round.forward.iter().filter_map(id).collect();
        self.trim_history();
    }

    /// Previous goes back at most as many tracks as the list holds, so the
    /// history and what `playlist.json` keeps of it stay bounded.
    fn trim_history(&mut self) {
        let extra = self.history.len().saturating_sub(self.entries.len());
        self.history.drain(..extra);
    }

    /// Whether the round changed since the last ask: the window saves the
    /// list when it has.
    pub fn take_round_change(&mut self) -> bool {
        std::mem::take(&mut self.round_changed)
    }

    /// Add entries to the end; the index of the first one added.
    pub fn append(&mut self, entries: Vec<Entry>) -> Option<usize> {
        let at = self.entries.len();
        self.insert(at, entries)
    }

    /// Add entries before `at` (the end when past it); the index of the
    /// first one added.
    pub fn insert(&mut self, at: usize, mut entries: Vec<Entry>) -> Option<usize> {
        if entries.is_empty() {
            return None;
        }
        let at = at.min(self.entries.len());
        for entry in &mut entries {
            self.next_id += 1;
            entry.id = self.next_id;
            entry.selected = false;
        }
        // Tracks put where the removed current track was play next; those
        // put above it push its place down.
        if let Some(gap) = &mut self.gap
            && *gap > at
        {
            *gap += entries.len();
        }
        self.entries.splice(at..at, entries);
        self.reindex();
        Some(at)
    }

    /// Make `index` the current track, as playing it by hand does: a queued
    /// track leaves the queue, and the tracks Previous stepped back over are
    /// forgotten.
    pub fn set_current(&mut self, index: usize) {
        self.forward.clear();
        self.step_to(index);
    }

    /// The engine's hand-over to the track it opened ahead is heard: current
    /// as `next` would have made it, so a track from the forward history
    /// plays on through it (spec 9, BS42). With `shuffle`, a track that had
    /// played in a round with nothing left starts the next one, as `next`
    /// does (BS32).
    pub fn heard(&mut self, index: usize, shuffle: bool) {
        let ahead = self.forward.iter().rev().find_map(|&id| self.index_of(id));
        if ahead == Some(index) {
            self.step_forward(index);
            return;
        }
        if shuffle && self.starts_new_round(index) {
            self.played.clear();
        }
        self.set_current(index);
    }

    /// Whether playing `index` begins a new shuffle round: it has played
    /// already and no other track is left. A queued track or the current one
    /// played again says nothing about the round.
    fn starts_new_round(&self, index: usize) -> bool {
        let Some(id) = self.entries.get(index).map(|entry| entry.id) else {
            return false;
        };
        self.current_index != Some(index)
            && !self.queue.contains(&id)
            && self.played.contains(&id)
            && self
                .entries
                .iter()
                .enumerate()
                .all(|(i, entry)| Some(i) == self.current_index || self.played.contains(&entry.id))
    }

    /// Make `index`, the last valid track of the forward history, current;
    /// it and the tracks removed from the list above it leave the history.
    fn step_forward(&mut self, index: usize) {
        while let Some(id) = self.forward.pop() {
            if self.index_of(id) == Some(index) {
                break;
            }
        }
        self.step_to(index);
    }

    /// Put back the track that was current when the player last quit, as the
    /// saved round has it: nothing of the round changes (spec 3, BS42).
    pub fn resume_to(&mut self, index: usize) {
        self.step_to(index);
    }

    /// Make the track at `index` current, the one before it going into the
    /// history.
    fn step_to(&mut self, index: usize) {
        let Some(id) = self.entries.get(index).map(|entry| entry.id) else {
            return;
        };
        if let Some(current) = self.current
            && current != id
        {
            self.history.push(current);
            self.trim_history();
        }
        self.current = Some(id);
        self.current_index = Some(index);
        self.gap = None;
        self.played.insert(id);
        self.round_changed = true;
        self.queue.retain(|&queued| queued != id);
    }

    /// The track after the current one, made current. `pick(n)` returns a
    /// random number below `n` for shuffle. None: nothing more to play.
    ///
    /// The queue comes first. Then a track that ends follows repeat: one
    /// plays it again, all wraps to the start, off stops at the end. Next by
    /// hand always moves on and wraps.
    pub fn next(
        &mut self,
        advance: Advance,
        repeat: Repeat,
        shuffle: bool,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Option<usize> {
        let (index, step) = self.choose(advance, repeat, shuffle, pick)?;
        match step {
            Step::Forward => self.step_forward(index),
            Step::NewRound => {
                self.played.clear();
                self.set_current(index);
            }
            Step::Fresh => self.set_current(index),
        }
        Some(index)
    }

    /// The track that follows when the current one ends, as `next` would
    /// pick it with the same `pick`, the list left as it is: the engine
    /// opens it ahead for a gapless hand-over (spec 9).
    pub fn upcoming(
        &self,
        repeat: Repeat,
        shuffle: bool,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Option<usize> {
        self.choose(Advance::TrackEnd, repeat, shuffle, pick)
            .map(|(index, _)| index)
    }

    /// The next track, and where it comes from.
    fn choose(
        &self,
        advance: Advance,
        repeat: Repeat,
        shuffle: bool,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Option<(usize, Step)> {
        let len = self.entries.len();
        if len == 0 {
            return None;
        }
        let wraps = advance == Advance::User || repeat == Repeat::All;
        let queued = self.queue.iter().find_map(|&id| self.index_of(id));
        let index = match (queued, self.current_index) {
            (Some(queued), _) => queued,
            (None, Some(current)) if advance == Advance::TrackEnd && repeat == Repeat::One => {
                current
            }
            _ if shuffle => {
                return match self.forward.iter().rev().find_map(|&id| self.index_of(id)) {
                    Some(index) => Some((index, Step::Forward)),
                    None => self.shuffled(wraps, pick),
                };
            }
            (None, Some(current)) if current + 1 < len => current + 1,
            (None, Some(_)) if wraps => 0,
            (None, Some(_)) => return None,
            (None, None) => match self.gap {
                Some(gap) if gap < len => gap,
                Some(_) if wraps => 0,
                Some(_) => return None,
                None => 0,
            },
        };
        Some((index, Step::Fresh))
    }

    /// A track of this shuffle round that hasn't played yet; one of a new
    /// round (true) when all have and `wraps`.
    fn shuffled(&self, wraps: bool, pick: &mut dyn FnMut(usize) -> usize) -> Option<(usize, Step)> {
        let len = self.entries.len();
        let current = self.current_index;
        let mut left: Vec<usize> = (0..len)
            .filter(|&i| !self.played.contains(&self.entries[i].id) && Some(i) != current)
            .collect();
        let new_round = left.is_empty();
        if new_round {
            if !wraps {
                return None;
            }
            left = (0..len)
                .filter(|&i| Some(i) != current || len == 1)
                .collect();
        }
        let step = if new_round {
            Step::NewRound
        } else {
            Step::Fresh
        };
        Some((left[pick(left.len()).min(left.len() - 1)], step))
    }

    /// The track before the current one, made current: the one shuffle played
    /// before it, or the one above it in the list (from the first, the last).
    pub fn previous(&mut self, shuffle: bool) -> Option<usize> {
        let len = self.entries.len();
        let index = if shuffle {
            loop {
                let id = self.history.pop()?;
                self.round_changed = true;
                if let Some(index) = self.index_of(id) {
                    // Next steps forward over what Previous steps back over.
                    self.forward.extend(self.current);
                    break index;
                }
            }
        } else {
            self.forward.clear();
            match (self.current_index, self.gap) {
                (Some(0), _) | (None, Some(0)) if len > 0 => len - 1,
                (Some(current), _) => current - 1,
                (None, Some(gap)) if len > 0 => (gap - 1).min(len - 1),
                _ => return None,
            }
        };
        self.current = Some(self.entries[index].id);
        self.current_index = Some(index);
        self.gap = None;
        Some(index)
    }

    /// Queue the selected tracks to play next, in list order; a selected
    /// track already queued leaves the queue (spec 6, Q).
    pub fn toggle_queue(&mut self) {
        let selected: Vec<u64> = self
            .entries
            .iter()
            .filter(|entry| entry.selected)
            .map(|entry| entry.id)
            .collect();
        for id in selected {
            if let Some(at) = self.queue.iter().position(|&queued| queued == id) {
                self.queue.remove(at);
            } else {
                self.queue.push(id);
            }
        }
    }

    /// Put these tracks into the queue, in this order, or take them out
    /// (spec 8.1). A track queued already keeps its place.
    pub fn set_queued(&mut self, ids: &[u64], on: bool) {
        for &id in ids {
            let at = self.queue.iter().position(|&queued| queued == id);
            match (at, on) {
                (None, true) => self.queue.push(id),
                (Some(at), false) => {
                    self.queue.remove(at);
                }
                _ => {}
            }
        }
    }

    /// The track's place in the queue, from 1.
    pub fn queue_number(&self, id: u64) -> Option<usize> {
        self.queue
            .iter()
            .position(|&queued| queued == id)
            .map(|at| at + 1)
    }

    /// Mark the track with this id as one that couldn't be played, or as
    /// fine again.
    pub fn mark_failed(&mut self, id: u64, failed: bool) {
        if let Some(index) = self.index_of(id) {
            self.entries[index].failed = failed;
        }
    }

    /// Let `change` fill in what playing the track taught about it (a
    /// station's name, a length nobody knew); true when it changed the
    /// entry, so the playlist is saved.
    pub fn update_meta(&mut self, id: u64, change: impl FnOnce(&mut TrackMeta) -> bool) -> bool {
        match self.index_of(id) {
            Some(index) => change(&mut self.entries[index].meta),
            None => false,
        }
    }

    /// The album track number of a track kept from before the playlist
    /// stored numbers, read when the track-change card needs it (spec 2,
    /// G9). True when the entry took it.
    pub fn set_track_number(&mut self, id: u64, number: u32) -> bool {
        match self.index_of(id) {
            Some(index) if self.entries[index].meta.track != Some(number) => {
                self.entries[index].meta.track = Some(number);
                true
            }
            _ => false,
        }
    }

    /// Count and length of all tracks, or of the selected ones.
    pub fn totals(&self, selected_only: bool) -> Totals {
        let mut totals = Totals::default();
        for entry in self
            .entries
            .iter()
            .filter(|entry| !selected_only || entry.selected)
        {
            totals.count += 1;
            match entry.meta.duration {
                Some(seconds) => totals.seconds += seconds,
                None => totals.unknown = true,
            }
        }
        totals
    }

    /// Bring the current index, the queue, the history and the anchor in
    /// step with the entries after a change.
    fn reindex(&mut self) {
        let ids: HashSet<u64> = self.entries.iter().map(|entry| entry.id).collect();
        self.current_index = self.current.and_then(|id| self.index_of(id));
        if self.current_index.is_none() {
            self.current = None;
        }
        self.queue.retain(|id| ids.contains(id));
        let round = (self.history.len(), self.played.len());
        self.history.retain(|id| ids.contains(id));
        self.trim_history();
        self.played.retain(|id| ids.contains(id));
        self.round_changed |= round != (self.history.len(), self.played.len());
        if self.anchor.is_some_and(|id| !ids.contains(&id)) {
            self.anchor = None;
        }
        if let Some(gap) = &mut self.gap {
            *gap = (*gap).min(self.entries.len());
        }
    }
}

#[cfg(test)]
pub(crate) fn test_entries(n: usize) -> Vec<Entry> {
    (0..n)
        .map(|i| {
            Entry::new(
                Location::File(PathBuf::from(format!("D:/Music/{i:02}.flac"))),
                TrackMeta::default(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> Playlist {
        let mut playlist = Playlist::default();
        playlist.append(test_entries(n));
        playlist
    }

    fn first(_: usize) -> usize {
        0
    }

    fn select(playlist: &mut Playlist, indices: &[usize]) {
        for &i in indices {
            playlist.entries[i].selected = true;
        }
    }

    #[test]
    fn repeat_cycles_off_all_one() {
        assert_eq!(Repeat::Off.next(), Repeat::All);
        assert_eq!(Repeat::All.next(), Repeat::One);
        assert_eq!(Repeat::One.next(), Repeat::Off);
        assert_eq!(Repeat::One.label(), "Repeat one");
    }

    #[test]
    fn locations_tell_streams_from_files() {
        assert_eq!(
            Location::parse("http://radio.example.com:8000/live"),
            Location::Url("http://radio.example.com:8000/live".into())
        );
        assert_eq!(
            Location::parse(" D:\\Music\\a.mp3 "),
            Location::File(PathBuf::from("D:\\Music\\a.mp3"))
        );
        assert_eq!(
            Location::parse("file:///D:/Music/Okean%20Elzy/a.mp3"),
            Location::File(PathBuf::from("D:/Music/Okean Elzy/a.mp3"))
        );
        assert_eq!(
            Location::parse("file:///home/olena/a.mp3"),
            Location::File(PathBuf::from("/home/olena/a.mp3"))
        );
        let stream = Location::Url("https://radio.example.com/jazz".into());
        assert_eq!(stream.fallback_name(), "https://radio.example.com/jazz");
        assert_eq!(stream.file(), None);
        let file = Location::File(PathBuf::from("D:/Music/03 Obijmy.mp3"));
        assert_eq!(file.fallback_name(), "03 Obijmy");
        assert_eq!(file.file_name(), "03 Obijmy.mp3");
    }

    #[test]
    fn an_untitled_cue_track_is_named_by_its_file_and_number() {
        let album = Location::File(PathBuf::from("D:/Rips/CDImage.flac"));
        let span = Span {
            start: 240.,
            end: None,
            number: 3,
        };
        assert_eq!(fallback_name(&album, Some(span), None), "CDImage, track 3");
        assert_eq!(fallback_name(&album, None, None), "CDImage");
        let mut entry = Entry::new(album, TrackMeta::default());
        entry.span = Some(span);
        assert_eq!(entry.name(), "CDImage, track 3");
        entry.meta.title = Some("Druh".into());
        assert_eq!(entry.name(), "Druh", "a title from the sheet wins");
    }

    #[test]
    fn a_cue_track_is_keyed_by_its_number() {
        let mut entry = Entry::new(
            Location::File(PathBuf::from("D:/Music/album.flac")),
            TrackMeta::default(),
        );
        assert_eq!(entry.key(), "D:/Music/album.flac");
        entry.span = Some(Span {
            start: 0.,
            end: None,
            number: 4,
        });
        assert_eq!(entry.key(), "D:/Music/album.flac#4");
    }

    #[test]
    fn a_song_of_a_file_is_named_and_keyed_by_its_number() {
        let soundtrack = Location::File(PathBuf::from("D:/Games/Steppe Run.nsf"));
        assert_eq!(
            fallback_name(&soundtrack, None, Some(2)),
            "Steppe Run, track 3"
        );
        let mut entry = Entry::new(soundtrack, TrackMeta::default());
        entry.song = Some(2);
        assert_eq!(entry.name(), "Steppe Run, track 3");
        assert_eq!(entry.key(), "D:/Games/Steppe Run.nsf::3");
        entry.meta.title = Some("Kurgan".into());
        assert_eq!(entry.name(), "Kurgan", "the file's own title wins");
    }

    #[test]
    fn adding_returns_where_the_new_tracks_start() {
        let mut playlist = list(3);
        assert_eq!(playlist.append(Vec::new()), None);
        assert_eq!(playlist.append(test_entries(1)), Some(3));
        assert_eq!(playlist.insert(1, test_entries(2)), Some(1));
        assert_eq!(playlist.len(), 6);
        let ids: HashSet<u64> = playlist.entries().iter().map(Entry::id).collect();
        assert_eq!(ids.len(), 6, "every entry has an id of its own");
    }

    #[test]
    fn inserting_above_the_current_track_keeps_it_current() {
        let mut playlist = list(3);
        playlist.set_current(1);
        playlist.insert(0, test_entries(2));
        assert_eq!(playlist.current().unwrap().0, 3);
    }

    #[test]
    fn tracks_put_where_the_removed_current_track_was_play_next() {
        let mut playlist = list(4);
        let mut pick = first;
        playlist.set_current(2);
        playlist.entries[2].selected = true;
        playlist.remove_selected();
        playlist.insert(0, test_entries(1));
        assert_eq!(
            playlist.next(Advance::User, Repeat::Off, false, &mut pick),
            Some(3),
            "tracks put above push its place down"
        );
        playlist.entries[3].selected = true;
        playlist.remove_selected();
        let added = playlist.insert(3, test_entries(2)).unwrap();
        assert_eq!(
            playlist.next(Advance::User, Repeat::Off, false, &mut pick),
            Some(added),
            "tracks put in its place come next"
        );
    }

    #[test]
    fn tracks_play_in_order_and_stop_at_the_end() {
        let mut playlist = list(3);
        let mut pick = first;
        for expected in [Some(0), Some(1), Some(2), None] {
            assert_eq!(
                playlist.next(Advance::TrackEnd, Repeat::Off, false, &mut pick),
                expected
            );
        }
        assert_eq!(
            playlist.current().unwrap().0,
            2,
            "the last track stays current"
        );
    }

    #[test]
    fn repeat_all_wraps_and_repeat_one_stays() {
        let mut playlist = list(2);
        let mut pick = first;
        playlist.set_current(1);
        assert_eq!(
            playlist.next(Advance::TrackEnd, Repeat::All, false, &mut pick),
            Some(0)
        );
        assert_eq!(
            playlist.next(Advance::TrackEnd, Repeat::One, false, &mut pick),
            Some(0)
        );
        assert_eq!(
            playlist.next(Advance::User, Repeat::One, false, &mut pick),
            Some(1),
            "Next by hand moves on even with repeat one"
        );
        assert_eq!(
            playlist.next(Advance::User, Repeat::Off, false, &mut pick),
            Some(0),
            "Next by hand wraps"
        );
    }

    #[test]
    fn previous_goes_up_and_wraps_to_the_last() {
        let mut playlist = list(3);
        assert_eq!(playlist.previous(false), None, "nothing is current");
        playlist.set_current(1);
        assert_eq!(playlist.previous(false), Some(0));
        assert_eq!(playlist.previous(false), Some(2));
    }

    #[test]
    fn shuffle_plays_every_track_once_per_round() {
        let mut playlist = list(4);
        let mut pick = |n: usize| n - 1;
        let mut order = Vec::new();
        while let Some(i) = playlist.next(Advance::TrackEnd, Repeat::Off, true, &mut pick) {
            order.push(i);
        }
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, [0, 1, 2, 3], "{order:?}");
        let again = playlist.next(Advance::TrackEnd, Repeat::All, true, &mut pick);
        assert!(again.is_some(), "repeat all starts a new round");
        assert_ne!(again, Some(order[3]), "never the track that just played");
    }

    #[test]
    fn previous_with_shuffle_retraces_the_played_order() {
        let mut playlist = list(5);
        let mut pick = |n: usize| n / 2;
        let mut next = || {
            playlist
                .next(Advance::User, Repeat::Off, true, &mut pick)
                .unwrap()
        };
        let (a, b, c) = (next(), next(), next());
        assert_ne!(b, c);
        assert_eq!(playlist.previous(true), Some(b));
        assert_eq!(playlist.previous(true), Some(a));
        assert_eq!(playlist.previous(true), None, "the history is used up");
    }

    /// A shuffle that has played `steps` new tracks after track 0 chosen by
    /// hand, always taking the last track still unplayed: 7, 6, 5...
    fn shuffled(steps: usize) -> Playlist {
        let mut playlist = list(8);
        playlist.set_current(0);
        for _ in 0..steps {
            playlist.next(Advance::User, Repeat::Off, true, &mut last);
        }
        playlist
    }

    fn last(n: usize) -> usize {
        n - 1
    }

    fn next_in_shuffle(playlist: &mut Playlist) -> Option<usize> {
        playlist.next(Advance::User, Repeat::Off, true, &mut last)
    }

    /// BS42: Previous and Next walk the shuffle history like Back and
    /// Forward in a browser.
    #[test]
    fn next_after_previous_plays_the_track_it_stepped_back_over() {
        let mut playlist = shuffled(0);
        assert_eq!(next_in_shuffle(&mut playlist), Some(7), "track 2");
        assert_eq!(next_in_shuffle(&mut playlist), Some(6), "track 3");
        assert_eq!(playlist.previous(true), Some(7), "back to track 2");
        assert_eq!(next_in_shuffle(&mut playlist), Some(6), "track 3 again");
    }

    #[test]
    fn several_previous_steps_are_replayed_in_order_before_a_new_pick() {
        let mut playlist = shuffled(4);
        let back: Vec<_> = (0..3).map(|_| playlist.previous(true).unwrap()).collect();
        assert_eq!(back, [5, 6, 7]);
        let forward: Vec<_> = (0..3)
            .map(|_| next_in_shuffle(&mut playlist).unwrap())
            .collect();
        assert_eq!(forward, [6, 5, 4]);
        assert_eq!(next_in_shuffle(&mut playlist), Some(3), "a new pick");
        assert_eq!(playlist.previous(true), Some(4), "and the history goes on");
    }

    #[test]
    fn a_track_picked_by_hand_drops_the_forward_part() {
        let mut playlist = shuffled(3);
        playlist.previous(true);
        playlist.previous(true);
        assert_eq!(playlist.round().forward.len(), 2);
        playlist.set_current(1);
        assert!(playlist.round().forward.is_empty());
        let after = next_in_shuffle(&mut playlist).unwrap();
        assert_eq!(after, 4, "shuffle's own pick, not a replayed track");
        assert_eq!(
            playlist.previous(true),
            Some(1),
            "the hand pick is the latest"
        );
    }

    #[test]
    fn a_queued_track_drops_the_forward_part_too() {
        let mut playlist = shuffled(3);
        playlist.previous(true);
        playlist.previous(true);
        select(&mut playlist, &[2]);
        playlist.toggle_queue();
        assert_eq!(next_in_shuffle(&mut playlist), Some(2), "the queue first");
        assert!(playlist.round().forward.is_empty());
        assert_eq!(next_in_shuffle(&mut playlist), Some(4), "then a new pick");
    }

    #[test]
    fn the_upcoming_track_is_the_one_next_plays_in_the_forward_history() {
        let mut playlist = shuffled(3);
        playlist.previous(true);
        playlist.previous(true);
        let before = playlist.round();
        let upcoming = playlist.upcoming(Repeat::Off, true, &mut last);
        assert_eq!(upcoming, Some(6));
        assert_eq!(playlist.round(), before, "looking ahead changes nothing");
        assert_eq!(
            playlist.next(Advance::TrackEnd, Repeat::Off, true, &mut last),
            upcoming,
            "a track that ends goes on the same way"
        );
    }

    #[test]
    fn a_hand_over_ahead_of_time_follows_the_forward_history_too() {
        let mut playlist = shuffled(3);
        playlist.previous(true);
        playlist.previous(true);
        let ahead = playlist.upcoming(Repeat::Off, true, &mut last).unwrap();
        // The engine heard its gapless hand-over: same as Next.
        playlist.heard(ahead, true);
        assert_eq!(playlist.round().forward, [5], "one track replayed");
        assert_eq!(next_in_shuffle(&mut playlist), Some(5));
        // A hand-over to something else (a track that left) is a pick.
        playlist.previous(true);
        playlist.heard(1, true);
        assert!(playlist.round().forward.is_empty());
    }

    #[test]
    fn the_place_in_the_history_comes_back_after_a_restart() {
        let mut playlist = shuffled(3);
        playlist.previous(true);
        playlist.previous(true);
        let round = playlist.round();
        assert_eq!(round.forward, [5, 6]);
        // The next launch: the same list, the saved round, and the track that
        // played put back as the current one.
        let mut again = list(8);
        again.restore_round(&round);
        again.resume_to(7);
        assert_eq!(again.round(), round);
        assert_eq!(next_in_shuffle(&mut again), Some(6));
        assert_eq!(next_in_shuffle(&mut again), Some(5));
        assert_eq!(next_in_shuffle(&mut again), Some(4), "then a new pick");
    }

    #[test]
    fn a_removed_track_in_the_forward_history_is_skipped() {
        let mut playlist = shuffled(3);
        playlist.previous(true);
        playlist.previous(true);
        let gone = playlist.entries()[6].id();
        playlist.remove_ids(&[gone]);
        assert_eq!(next_in_shuffle(&mut playlist), Some(5));
    }

    #[test]
    fn the_shuffle_round_comes_back_by_position_after_a_restart() {
        let mut playlist = Playlist::default();
        playlist.append(test_entries(5));
        let mut order = [3usize, 0, 0].into_iter();
        let mut pick = |n: usize| order.next().unwrap_or(0).min(n - 1);
        playlist.next(Advance::User, Repeat::All, true, &mut pick);
        playlist.next(Advance::User, Repeat::All, true, &mut pick);
        let played: Vec<usize> = playlist.round().played;
        assert!(playlist.take_round_change(), "playing changed the round");
        assert!(!playlist.take_round_change());
        let round = playlist.round();
        assert_eq!(round.played, played);
        assert_eq!(round.history.len(), 1);

        // The next launch: the same list, new ids.
        let mut again = Playlist::default();
        again.append(test_entries(5));
        again.restore_round(&round);
        assert_eq!(again.round(), round);
        for _ in 0..3 {
            let index = again
                .next(Advance::TrackEnd, Repeat::Off, true, &mut |n| n - 1)
                .unwrap();
            assert!(!round.played.contains(&index), "a played track came back");
        }
        assert_eq!(
            again.next(Advance::TrackEnd, Repeat::Off, true, &mut |_| 0),
            None,
            "the round is used up"
        );
        // Previous retraces the saved order back to the first track played.
        let mut back = Playlist::default();
        back.append(test_entries(5));
        back.restore_round(&round);
        back.set_current(round.played[0]);
        assert_eq!(back.previous(true), Some(round.history[0]));
    }

    #[test]
    fn a_saved_round_past_the_list_s_end_is_left_out() {
        let mut playlist = Playlist::default();
        playlist.append(test_entries(3));
        playlist.restore_round(&Round {
            played: vec![1, 7],
            history: vec![9, 1],
            forward: vec![8, 1],
        });
        assert_eq!(
            playlist.round(),
            Round {
                played: vec![1],
                history: vec![1],
                forward: vec![1],
            }
        );
        assert!(Round::default().is_empty());
    }

    /// Gapless hand-overs go through `upcoming` and `heard`: they start a new
    /// round when one is over, as `next` does (BS32).
    #[test]
    fn a_hand_over_past_the_end_of_a_round_starts_the_next_one() {
        let mut playlist = list(3);
        playlist.set_current(0);
        let hand_over = |playlist: &mut Playlist| {
            let index = playlist
                .upcoming(Repeat::All, true, &mut |_| 0)
                .expect("repeat all never ends");
            playlist.heard(index, true);
            index
        };
        hand_over(&mut playlist);
        hand_over(&mut playlist);
        let second: Vec<usize> = (0..3).map(|_| hand_over(&mut playlist)).collect();
        assert_eq!(
            playlist.round().played.len(),
            3,
            "the new round filled up again"
        );
        let mut sorted = second.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, [0, 1, 2], "each once in the round: {second:?}");
    }

    #[test]
    fn the_history_never_outgrows_the_list() {
        let mut playlist = list(3);
        for _ in 0..20 {
            playlist.next(Advance::User, Repeat::All, false, &mut |_| 0);
        }
        assert_eq!(playlist.round().history.len(), 3);
        playlist.restore_round(&Round {
            history: vec![0, 1, 2, 0, 1, 2, 0],
            ..Round::default()
        });
        assert_eq!(playlist.round().history, [1, 2, 0], "the newest stay");
    }

    #[test]
    fn a_file_url_names_a_local_file_or_a_share() {
        assert_eq!(
            file_url_path("/C:/Music/a%20b.mp3", true),
            "C:/Music/a b.mp3"
        );
        assert_eq!(file_url_path("localhost/home/a.mp3", false), "/home/a.mp3");
        assert_eq!(file_url_path("LocalHost/C:/a.mp3", true), "C:/a.mp3");
        assert_eq!(file_url_path("C:/a.mp3", true), "C:/a.mp3");
        assert_eq!(
            file_url_path("nas.example.com/music/a.mp3", true),
            r"\\nas.example.com\music\a.mp3"
        );
        assert_eq!(
            file_url_path("nas.example.com/music/a.mp3", false),
            "//nas.example.com/music/a.mp3"
        );
    }

    #[test]
    fn a_single_track_shuffles_onto_itself() {
        let mut playlist = list(1);
        let mut pick = first;
        assert_eq!(
            playlist.next(Advance::User, Repeat::Off, true, &mut pick),
            Some(0)
        );
        assert_eq!(
            playlist.next(Advance::User, Repeat::Off, true, &mut pick),
            Some(0)
        );
        assert_eq!(
            playlist.next(Advance::TrackEnd, Repeat::Off, true, &mut pick),
            None
        );
    }

    #[test]
    fn an_empty_playlist_has_nothing_to_play() {
        let mut playlist = Playlist::default();
        let mut pick = first;
        assert_eq!(
            playlist.next(Advance::User, Repeat::All, true, &mut pick),
            None
        );
        assert_eq!(playlist.previous(false), None);
        assert!(playlist.current().is_none());
        playlist.set_current(3);
        assert!(playlist.current().is_none(), "out of range");
    }

    #[test]
    fn queued_tracks_play_next_in_queue_order() {
        let mut playlist = list(5);
        let mut pick = first;
        playlist.set_current(0);
        select(&mut playlist, &[3]);
        playlist.toggle_queue();
        playlist.entries[3].selected = false;
        select(&mut playlist, &[1]);
        playlist.toggle_queue();
        let (three, one) = (playlist.entries[3].id, playlist.entries[1].id);
        assert_eq!(playlist.queue_number(three), Some(1));
        assert_eq!(playlist.queue_number(one), Some(2));
        assert_eq!(
            playlist.next(Advance::TrackEnd, Repeat::One, false, &mut pick),
            Some(3),
            "the queue goes before repeat one"
        );
        assert_eq!(
            playlist.next(Advance::User, Repeat::Off, true, &mut pick),
            Some(1),
            "and before shuffle"
        );
        assert_eq!(playlist.queue_number(one), None, "played tracks leave it");
        assert_eq!(
            playlist.next(Advance::User, Repeat::Off, false, &mut pick),
            Some(2),
            "then the list goes on from the queued track"
        );
    }

    #[test]
    fn queueing_twice_takes_a_track_off_the_queue() {
        let mut playlist = list(3);
        select(&mut playlist, &[0, 2]);
        playlist.toggle_queue();
        assert_eq!(playlist.queue_number(playlist.entries[2].id), Some(2));
        playlist.entries[2].selected = false;
        playlist.toggle_queue();
        assert_eq!(playlist.queue_number(playlist.entries[0].id), None);
        assert_eq!(playlist.queue_number(playlist.entries[2].id), Some(1));
    }

    #[test]
    fn playing_a_queued_track_by_hand_takes_it_off_the_queue() {
        let mut playlist = list(3);
        select(&mut playlist, &[2]);
        playlist.toggle_queue();
        playlist.set_current(2);
        assert_eq!(playlist.queue_number(playlist.entries[2].id), None);
    }

    /// The track opened ahead for a gapless hand-over is the one the end of
    /// the current track then plays, and peeking changes nothing.
    #[test]
    fn the_upcoming_track_is_what_the_end_of_this_one_plays() {
        let mut playlist = list(4);
        let mut pick = |n: usize| n - 1;
        playlist.set_current(1);
        assert_eq!(playlist.upcoming(Repeat::Off, false, &mut pick), Some(2));
        assert_eq!(playlist.upcoming(Repeat::One, false, &mut pick), Some(1));
        select(&mut playlist, &[3]);
        playlist.toggle_queue();
        let queued = playlist.entries[3].id;
        assert_eq!(playlist.upcoming(Repeat::One, false, &mut pick), Some(3));
        assert_eq!(
            playlist.queue_number(queued),
            Some(1),
            "peeking keeps the queue"
        );
        playlist.toggle_queue();
        let shuffled = playlist.upcoming(Repeat::Off, true, &mut pick);
        assert_eq!(
            shuffled,
            playlist.next(Advance::TrackEnd, Repeat::Off, true, &mut pick),
            "the same pick, the same track"
        );
        playlist.set_current(3);
        assert_eq!(
            playlist.upcoming(Repeat::Off, false, &mut pick),
            None,
            "the end"
        );
        assert_eq!(playlist.upcoming(Repeat::All, false, &mut pick), Some(0));
    }

    #[test]
    fn what_playing_teaches_fills_in_the_entry() {
        let mut playlist = list(2);
        let id = playlist.entries[1].id;
        assert!(playlist.update_meta(id, |meta| {
            meta.duration = Some(61.);
            true
        }));
        assert_eq!(playlist.entries[1].meta.duration, Some(61.));
        assert!(!playlist.update_meta(9_999, |_| true), "no such entry");
    }

    #[test]
    fn totals_count_all_or_the_selected_tracks() {
        let mut playlist = list(3);
        playlist.entries[0].meta.duration = Some(60.);
        playlist.entries[1].meta.duration = Some(125.5);
        let all = playlist.totals(false);
        assert_eq!(all.count, 3);
        assert_eq!(all.seconds, 185.5);
        assert!(all.unknown, "one track has no length");
        select(&mut playlist, &[0, 1]);
        assert_eq!(
            playlist.totals(true),
            Totals {
                count: 2,
                seconds: 185.5,
                unknown: false
            }
        );
    }

    #[test]
    fn a_failed_track_is_marked_and_cleared() {
        let mut playlist = list(2);
        let id = playlist.entries[1].id;
        playlist.mark_failed(id, true);
        assert!(playlist.entries[1].failed);
        playlist.mark_failed(id, false);
        assert!(!playlist.entries[1].failed);
    }

    #[test]
    fn a_track_number_read_later_is_kept_once() {
        let mut playlist = list(2);
        let id = playlist.entries[1].id;
        assert!(playlist.set_track_number(id, 7));
        assert_eq!(playlist.entries[1].meta.track, Some(7));
        assert!(!playlist.set_track_number(id, 7), "already there");
        assert!(!playlist.set_track_number(9_999, 3), "not in the playlist");
    }

    #[test]
    fn tracks_go_into_the_queue_in_the_order_named_and_leave_it_by_name() {
        let mut playlist = list(4);
        let id = |playlist: &Playlist, i: usize| playlist.entries[i].id;
        let (a, b, c) = (id(&playlist, 2), id(&playlist, 0), id(&playlist, 3));
        playlist.set_queued(&[a, b], true);
        playlist.set_queued(&[c, a], true);
        assert_eq!(playlist.queue_number(a), Some(1), "queued already");
        assert_eq!(playlist.queue_number(b), Some(2));
        assert_eq!(playlist.queue_number(c), Some(3));
        playlist.set_queued(&[b, id(&playlist, 1)], false);
        assert_eq!(playlist.queue_number(b), None);
        assert_eq!(playlist.queue_number(c), Some(2));
    }
}
