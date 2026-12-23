//! What the playlist section does to the list (spec 6): selection with Ctrl
//! and Shift, the four ways to remove, dragging rows, sorting, shuffling and
//! reversing the list, and the search that narrows it.
//!
//! Selection works on the rows the section shows (`view`: indices into the
//! list, in order), so a search that narrows the list never selects or
//! removes tracks that are out of sight.

use super::{Entry, Location, Playlist};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What Sort orders by (spec 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    /// "Artist - Title", as the row shows it.
    Title,
    FileName,
    Path,
}

/// What "Copy file path" and "Copy file name" put on the clipboard (spec 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyText {
    Path,
    Name,
}

/// One folder to open in the file manager, and the files in it to select
/// (none: just the folder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reveal {
    pub folder: PathBuf,
    pub files: Vec<PathBuf>,
}

/// What "Show in Explorer" does for the selected tracks: the folders to open,
/// and the names of the tracks whose file and folder are both gone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RevealPlan {
    pub folders: Vec<Reveal>,
    pub gone: Vec<String>,
}

/// What [`Playlist::add`] did: how many tracks went in, where the first track
/// asked for is now (new or already there), and where the tracks already
/// there are, in the order they were asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Added {
    pub added: usize,
    pub first: Option<usize>,
    pub old: Vec<usize>,
}

/// What Delete from disk takes (spec 6, BS32): the rows that leave the list,
/// and their files, each once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Deletion {
    pub ids: Vec<u64>,
    pub files: Vec<PathBuf>,
}

/// What makes two entries one track for "no duplicates" (spec 6, BS32): the
/// file, whichever slashes (Windows) and letter case (Windows and macOS,
/// whose disks ignore case) its path came with, plus a CUE track's or a
/// song's number; a stream's address as written.
fn same_track(entry: &Entry) -> String {
    match entry.location {
        Location::File(_) => folded(entry.key()),
        Location::Url(_) => entry.key(),
    }
}

/// A path as "no duplicates" compares it.
fn folded(path: String) -> String {
    if cfg!(windows) {
        path.replace('\\', "/").to_lowercase()
    } else if cfg!(target_os = "macos") {
        path.to_lowercase()
    } else {
        path
    }
}

/// Whether the entry is one part of its file: a CUE track or a song.
fn is_part(entry: &Entry) -> bool {
    entry.span.is_some() || entry.song.is_some()
}

impl Playlist {
    /// A click on row `row` of `view`: alone, it selects only that track;
    /// with Ctrl it toggles it; with Shift it selects the rows from the last
    /// clicked one to this one (added to the selection with Ctrl too).
    pub fn click(&mut self, view: &[usize], row: usize, ctrl: bool, shift: bool) {
        let Some(&index) = view.get(row) else {
            return;
        };
        if shift {
            let anchor_row = self
                .anchor
                .and_then(|id| view.iter().position(|&i| self.entries[i].id == id))
                .unwrap_or(row);
            if !ctrl {
                self.select_none();
            }
            let (from, to) = (anchor_row.min(row), anchor_row.max(row));
            for &i in &view[from..=to] {
                self.entries[i].selected = true;
            }
            return;
        }
        if ctrl {
            self.entries[index].selected = !self.entries[index].selected;
        } else {
            self.select_none();
            self.entries[index].selected = true;
        }
        self.anchor = Some(self.entries[index].id);
    }

    pub fn select_all(&mut self, view: &[usize]) {
        for &i in view {
            self.entries[i].selected = true;
        }
    }

    pub fn select_none(&mut self) {
        for entry in &mut self.entries {
            entry.selected = false;
        }
    }

    pub fn invert_selection(&mut self, view: &[usize]) {
        for &i in view {
            self.entries[i].selected = !self.entries[i].selected;
        }
    }

    /// Deselect every row that is not in `view`, so what a command does to
    /// the selected tracks never reaches one a search hides.
    pub fn keep_selection_in(&mut self, view: &[usize]) {
        let mut shown = vec![false; self.entries.len()];
        for &index in view {
            shown[index] = true;
        }
        for (entry, shown) in self.entries.iter_mut().zip(shown) {
            entry.selected &= shown;
        }
    }

    pub fn selected_count(&self) -> usize {
        self.entries.iter().filter(|entry| entry.selected).count()
    }

    /// Remove the selected tracks; how many went.
    pub fn remove_selected(&mut self) -> usize {
        self.retain(|entry| !entry.selected)
    }

    /// Remove every track but the selected ones.
    pub fn remove_unselected(&mut self) -> usize {
        if self.selected_count() == 0 {
            return 0;
        }
        self.retain(|entry| entry.selected)
    }

    pub fn clear(&mut self) -> usize {
        self.retain(|_| false)
    }

    /// Remove the tracks whose file is gone. Streams stay. Nothing is
    /// deleted from the disk (spec 6).
    pub fn remove_missing(&mut self, exists: impl Fn(&Path) -> bool) -> usize {
        self.retain(|entry| entry.location.file().is_none_or(&exists))
    }

    /// Add tracks before `at` (the end with none), passing over every one
    /// the list has already, and a file that comes twice (spec 6, BS32). A
    /// whole file is also there when the list has parts of it: its songs, as
    /// it was read, or its CUE tracks.
    pub fn add(&mut self, entries: Vec<Entry>, at: Option<usize>) -> Added {
        // Where each track is: an id already in the list, or the place among
        // the new ones.
        let mut known: HashMap<String, Result<usize, u64>> = HashMap::new();
        // The same by file, for the files that are in as parts.
        let mut parts: HashMap<String, Result<usize, u64>> = HashMap::new();
        for entry in &self.entries {
            known.entry(same_track(entry)).or_insert(Err(entry.id));
            if is_part(entry) {
                parts
                    .entry(folded(entry.location.full()))
                    .or_insert(Err(entry.id));
            }
        }
        let mut new: Vec<Entry> = Vec::new();
        let mut places = Vec::with_capacity(entries.len());
        let mut came = HashSet::new();
        for entry in entries {
            let key = same_track(&entry);
            if !came.insert(key.clone()) {
                continue;
            }
            let whole = !is_part(&entry) && entry.location.file().is_some();
            let there = known.get(&key).copied().or_else(|| {
                whole
                    .then(|| parts.get(&folded(entry.location.full())).copied())
                    .flatten()
            });
            match there {
                Some(place) => places.push(place),
                None => {
                    if is_part(&entry) {
                        parts
                            .entry(folded(entry.location.full()))
                            .or_insert(Ok(new.len()));
                    }
                    places.push(Ok(new.len()));
                    new.push(entry);
                }
            }
        }
        let added = new.len();
        let start = match at {
            Some(at) => self.insert(at, new),
            None => self.append(new),
        };
        let index = |place: &Result<usize, u64>| match place {
            Ok(n) => start.map(|start| start + n),
            Err(id) => self.index_of(*id),
        };
        let first = places.first().and_then(index);
        let old = places
            .iter()
            .filter(|place| place.is_err())
            .filter_map(index)
            .collect();
        Added { added, first, old }
    }

    /// What Delete from disk takes of the selection (spec 6, BS32): the
    /// tracks that are whole files. A CUE track's file holds the whole album,
    /// a song's file the file's other songs, and a station has no file, so
    /// they stay; with nothing else selected the menu item is greyed.
    pub fn deletion(&self) -> Deletion {
        self.deletion_where(|entry| entry.selected)
    }

    /// The same for the tracks with these ids (spec 8.1).
    pub fn deletion_of(&self, ids: &[u64]) -> Deletion {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        self.deletion_where(|entry| ids.contains(&entry.id))
    }

    fn deletion_where(&self, taken: impl Fn(&Entry) -> bool) -> Deletion {
        let mut deletion = Deletion::default();
        let mut seen = HashSet::new();
        for entry in self
            .entries
            .iter()
            .filter(|entry| taken(entry) && entry.span.is_none() && entry.song.is_none())
        {
            if let Location::File(path) = &entry.location {
                deletion.ids.push(entry.id);
                if seen.insert(path) {
                    deletion.files.push(path.clone());
                }
            }
        }
        deletion
    }

    /// The selected tracks' paths or file names for the clipboard, one per
    /// line in list order (spec 6, Row menu). A CUE track gives its audio
    /// file's; a station its address, or its row name for the name.
    pub fn copy_text(&self, what: CopyText) -> String {
        let lines: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| entry.selected)
            .map(|entry| match (what, &entry.location) {
                (CopyText::Path, location) => location.full(),
                (CopyText::Name, Location::File(_)) => entry.location.file_name(),
                (CopyText::Name, Location::Url(_)) => entry.name(),
            })
            .collect();
        lines.join("\n")
    }

    /// How many tracks have not had their tags read yet (BS49).
    pub fn unread_count(&self) -> usize {
        self.entries.iter().filter(|entry| entry.unread).count()
    }

    /// Per row: whether its tags are still to be read.
    pub fn unread_flags(&self) -> Vec<bool> {
        self.entries.iter().map(|entry| entry.unread).collect()
    }

    /// The reading job of the track at `index`, when it has one.
    pub fn read_job(&self, index: usize) -> Option<super::reader::Job> {
        let entry = self.entries.get(index).filter(|entry| entry.unread)?;
        Some(super::reader::Job {
            id: entry.id,
            path: entry.location.file()?.to_path_buf(),
        })
    }

    /// Put what the reader read into the rows (BS49): each track gets its
    /// tags and length; a file that holds several songs gets a row per song.
    /// A track that left the list meanwhile is skipped, and so is a result
    /// for a row read already: a file can be asked for twice. How many rows
    /// changed.
    pub fn apply_reads(&mut self, batch: Vec<(u64, super::reader::Songs)>) -> usize {
        let at: HashMap<u64, usize> = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.id, index))
            .collect();
        let mut seen = HashSet::new();
        let mut work: Vec<(usize, super::reader::Songs)> = batch
            .into_iter()
            .filter_map(|(id, songs)| Some((*at.get(&id)?, songs)))
            .filter(|&(index, _)| self.entries[index].unread && seen.insert(index))
            .collect();
        // From the end of the list, so the rows added for extra songs don't
        // move the ones still to be filled.
        work.sort_by_key(|(index, _)| std::cmp::Reverse(*index));
        let changed = work.len();
        for (index, songs) in work {
            let entry = &self.entries[index];
            let carrier = Entry::new(entry.location.clone(), entry.meta.clone());
            let mut read = super::scan::finish(carrier, songs).into_iter();
            if let Some(first) = read.next() {
                let entry = &mut self.entries[index];
                entry.meta = first.meta;
                entry.song = first.song;
                entry.unread = false;
            }
            let extra: Vec<Entry> = read.collect();
            if !extra.is_empty() {
                self.insert(index + 1, extra);
            }
        }
        changed
    }

    /// Whether "Show in Explorer" has anything to show: a selected track
    /// that has a file (a station has none).
    pub fn has_revealable(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.selected && entry.location.file().is_some())
    }

    /// The files of the selected tracks, in list order: a CUE track gives its
    /// audio file, a station has none.
    pub fn selected_files(&self) -> Vec<PathBuf> {
        self.files_where(|entry| entry.selected)
    }

    /// The same for the tracks with these ids (spec 8.1).
    pub fn files_of(&self, ids: &[u64]) -> Vec<PathBuf> {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        self.files_where(|entry| ids.contains(&entry.id))
    }

    fn files_where(&self, taken: impl Fn(&Entry) -> bool) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|entry| taken(entry))
            .filter_map(|entry| entry.location.file().map(Path::to_path_buf))
            .collect()
    }

    /// Remove the rows with these ids.
    pub fn remove_ids(&mut self, ids: &[u64]) -> usize {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        self.retain(|entry| !ids.contains(&entry.id))
    }

    /// Select only the tracks at `indices`, as a click would select one.
    pub fn select_only(&mut self, indices: &[usize]) {
        self.select_none();
        for &index in indices {
            if let Some(entry) = self.entries.get_mut(index) {
                entry.selected = true;
            }
        }
        self.anchor = indices
            .first()
            .and_then(|&index| self.entries.get(index))
            .map(|entry| entry.id);
    }

    /// Replace the whole list (opening a playlist file, spec 6). A file with
    /// no track in it, or one that couldn't be read, leaves the list as it
    /// was: it never wipes the list for nothing.
    pub fn replace(&mut self, entries: Vec<Entry>) -> Option<usize> {
        if entries.is_empty() {
            return None;
        }
        self.clear();
        self.append(entries)
    }

    /// Keep the entries `keep` likes. When the current track goes, Next
    /// continues with the one that took its place.
    fn retain(&mut self, keep: impl Fn(&Entry) -> bool) -> usize {
        let before = self.entries.len();
        if let Some(current) = self.current_index
            && !keep(&self.entries[current])
        {
            self.gap = Some(self.entries[..current].iter().filter(|e| keep(e)).count());
            self.current = None;
        }
        self.entries.retain(|entry| keep(entry));
        self.reindex();
        before - self.entries.len()
    }

    /// Move the selected tracks, in their order, to just before the entry at
    /// `before` (the end of the list when past it), as dragging rows does.
    pub fn move_selected(&mut self, before: usize) {
        self.move_where(|entry| entry.selected, before);
    }

    /// The same for the tracks with these ids (spec 8.1).
    pub fn move_ids(&mut self, ids: &[u64], before: usize) {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        self.move_where(|entry| ids.contains(&entry.id), before);
    }

    fn move_where(&mut self, moved: impl Fn(&Entry) -> bool, before: usize) {
        let before = before.min(self.entries.len());
        let at = self.entries[..before]
            .iter()
            .filter(|entry| !moved(entry))
            .count();
        let (mut moved, mut rest): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition(|entry| moved(entry));
        let tail = rest.split_off(at);
        rest.append(&mut moved);
        rest.extend(tail);
        self.entries = rest;
        self.reindex();
    }

    /// Sort the list; tracks that compare equal keep their order.
    pub fn sort(&mut self, key: SortKey) {
        self.entries.sort_by_cached_key(|entry| match key {
            SortKey::Title => NaturalKey(entry.name()),
            SortKey::FileName => NaturalKey(entry.location.file_name()),
            SortKey::Path => NaturalKey(entry.location.full()),
        });
        self.reindex();
    }

    /// Put the list in a random order. `pick(n)` returns a random number
    /// below `n`.
    pub fn shuffle_list(&mut self, pick: &mut dyn FnMut(usize) -> usize) {
        for i in (1..self.entries.len()).rev() {
            let j = pick(i + 1).min(i);
            self.entries.swap(i, j);
        }
        self.reindex();
    }

    pub fn reverse(&mut self) {
        self.entries.reverse();
        self.reindex();
    }

    /// The rows the section shows: every track, or those that match `query`.
    pub fn view(&self, query: &str) -> Vec<usize> {
        search(&self.entries, query)
    }
}

/// The folders to open for these files, each once with its files, in the
/// order given (spec 6, Row menu). A file that is gone opens its folder when
/// that is still there; with the folder gone too, its name is listed. It asks
/// the disk about every file, so it runs off the window's thread.
pub fn plan_reveal(files: &[PathBuf], exists: impl Fn(&Path) -> bool) -> RevealPlan {
    let mut plan = RevealPlan::default();
    let mut folders: HashMap<PathBuf, usize> = HashMap::new();
    let mut listed = HashSet::new();
    for file in files {
        let folder = file.parent().unwrap_or(Path::new("")).to_path_buf();
        let there = exists(file);
        if !there && !exists(&folder) {
            plan.gone.push(Location::File(file.clone()).file_name());
            continue;
        }
        let at = *folders.entry(folder.clone()).or_insert_with(|| {
            plan.folders.push(Reveal {
                folder,
                files: Vec::new(),
            });
            plan.folders.len() - 1
        });
        if there && listed.insert(file) {
            plan.folders[at].files.push(file.clone());
        }
    }
    plan
}

/// The indices of the entries that match `query` (spec 6, J): every word of
/// it, in any case, appears in the row's name or in the file name.
pub fn search(entries: &[Entry], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return (0..entries.len()).collect();
    }
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            let text = format!("{}\n{}", entry.name(), entry.location.file_name()).to_lowercase();
            words.iter().all(|word| text.contains(word.as_str()))
        })
        .map(|(i, _)| i)
        .collect()
}

/// A string that sorts the way people read: case aside, and numbers by
/// their value ("Track 2" before "Track 10").
#[derive(PartialEq, Eq)]
struct NaturalKey(String);

impl Ord for NaturalKey {
    fn cmp(&self, other: &Self) -> Ordering {
        natural_cmp(&self.0, &other.0)
    }
}

impl PartialOrd for NaturalKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The Ukrainian and Russian alphabets in one: Unicode puts the letters only
/// one of them has (ё, є, і, ї, ґ) outside the run of the others.
const CYRILLIC: &str = "абвгґдеёєжзиіїйклмнопрстуфхцчшщъыьэюя";

/// Where a lowercase letter sorts: a Cyrillic one by its place in the
/// alphabet, among the Cyrillic block; anything else by its code point.
fn letter_key(c: char) -> (u32, usize) {
    match CYRILLIC.chars().position(|letter| letter == c) {
        Some(place) => (u32::from('а'), place),
        None => (u32::from(c), 0),
    }
}

/// Compare two strings as people read them: letters without regard to case
/// and in the order of their alphabet, runs of digits by their value.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = chars.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(c);
                        chars.next();
                    }
                    digits
                };
                let (x, y) = (take(&mut a), take(&mut b));
                let (tx, ty) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let order = tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x
                    .to_lowercase()
                    .map(letter_key)
                    .cmp(y.to_lowercase().map(letter_key));
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::TrackMeta;
    use crate::playlist::{Advance, Location, Repeat, test_entries};
    use std::path::PathBuf;

    fn list(n: usize) -> Playlist {
        let mut playlist = Playlist::default();
        playlist.append(test_entries(n));
        playlist
    }

    fn selected(playlist: &Playlist) -> Vec<usize> {
        (0..playlist.len())
            .filter(|&i| playlist.entries[i].selected)
            .collect()
    }

    /// The file names, in list order.
    fn names(playlist: &Playlist) -> Vec<String> {
        playlist
            .entries()
            .iter()
            .map(|e| e.location.fallback_name())
            .collect()
    }

    fn named(path: &str, artist: Option<&str>, title: Option<&str>) -> Entry {
        Entry::new(
            Location::File(PathBuf::from(path)),
            TrackMeta {
                artist: artist.map(Into::into),
                title: title.map(Into::into),
                ..TrackMeta::default()
            },
        )
    }

    #[test]
    fn a_click_selects_one_ctrl_toggles_shift_spans() {
        let mut playlist = list(6);
        let view: Vec<usize> = (0..6).collect();
        playlist.click(&view, 1, false, false);
        assert_eq!(selected(&playlist), [1]);
        playlist.click(&view, 3, true, false);
        assert_eq!(selected(&playlist), [1, 3]);
        playlist.click(&view, 1, true, false);
        assert_eq!(selected(&playlist), [3], "Ctrl takes a selected row out");
        playlist.click(&view, 3, false, false);
        playlist.click(&view, 5, false, true);
        assert_eq!(selected(&playlist), [3, 4, 5], "from the last clicked row");
        playlist.click(&view, 0, true, true);
        assert_eq!(
            selected(&playlist),
            [0, 1, 2, 3, 4, 5],
            "Ctrl+Shift adds the range"
        );
        playlist.click(&view, 2, false, false);
        assert_eq!(selected(&playlist), [2]);
        playlist.click(&view, 9, false, false);
        assert_eq!(selected(&playlist), [2], "a row past the end does nothing");
    }

    #[test]
    fn shift_click_ranges_over_the_rows_in_sight() {
        let mut playlist = list(6);
        let view = vec![0, 2, 4];
        playlist.click(&view, 0, false, false);
        playlist.click(&view, 2, false, true);
        assert_eq!(selected(&playlist), [0, 2, 4], "hidden rows stay out");
    }

    #[test]
    fn select_all_none_and_invert_work_on_the_rows_in_sight() {
        let mut playlist = list(5);
        playlist.select_all(&[1, 2, 3]);
        assert_eq!(selected(&playlist), [1, 2, 3]);
        playlist.invert_selection(&[0, 1, 2, 3, 4]);
        assert_eq!(selected(&playlist), [0, 4]);
        assert_eq!(playlist.selected_count(), 2);
        playlist.select_none();
        assert!(selected(&playlist).is_empty());
    }

    #[test]
    fn the_four_ways_to_remove() {
        let mut playlist = list(5);
        playlist.select_all(&[1, 3]);
        assert_eq!(playlist.remove_selected(), 2);
        assert_eq!(names(&playlist), ["00", "02", "04"]);

        playlist.select_all(&[1]);
        assert_eq!(playlist.remove_unselected(), 2);
        assert_eq!(names(&playlist), ["02"]);
        playlist.select_none();
        assert_eq!(
            playlist.remove_unselected(),
            0,
            "nothing selected keeps everything"
        );

        assert_eq!(playlist.clear(), 1);
        assert!(playlist.is_empty());
    }

    #[test]
    fn missing_files_go_and_streams_stay() {
        let mut playlist = list(3);
        playlist.append(vec![Entry::new(
            Location::Url("http://radio.example.com/live".into()),
            TrackMeta::default(),
        )]);
        let removed = playlist.remove_missing(|path| path.ends_with("01.flac"));
        assert_eq!(removed, 2);
        assert_eq!(names(&playlist), ["01", "http://radio.example.com/live"]);
    }

    #[test]
    fn removing_the_current_track_lets_next_go_on_from_its_place() {
        let mut playlist = list(5);
        let mut pick = |_: usize| 0;
        playlist.set_current(2);
        playlist.select_all(&[1, 2]);
        playlist.remove_selected();
        assert!(playlist.current().is_none());
        assert_eq!(
            playlist.next(Advance::User, Repeat::Off, false, &mut pick),
            Some(1)
        );
        assert_eq!(names(&playlist)[1], "03", "the track after the removed one");

        playlist.set_current(2);
        playlist.select_none();
        playlist.select_all(&[2]);
        playlist.remove_selected();
        assert_eq!(
            playlist.previous(false),
            Some(1),
            "Previous goes to the one above"
        );

        playlist.set_current(1);
        playlist.select_none();
        playlist.select_all(&[1]);
        playlist.remove_selected();
        assert_eq!(
            playlist.next(Advance::TrackEnd, Repeat::Off, false, &mut pick),
            None,
            "the removed track was the last"
        );
    }

    #[test]
    fn replacing_the_list_starts_over_from_the_first_track() {
        let mut playlist = list(3);
        let mut pick = |_: usize| 0;
        playlist.set_current(2);
        assert_eq!(playlist.replace(test_entries(2)), Some(0));
        assert!(playlist.current().is_none());
        assert_eq!(
            playlist.next(Advance::TrackEnd, Repeat::Off, false, &mut pick),
            Some(0)
        );
    }

    #[test]
    fn a_playlist_file_with_nothing_in_it_keeps_the_list() {
        let mut playlist = list(3);
        playlist.set_current(1);
        assert_eq!(playlist.replace(Vec::new()), None);
        assert_eq!(playlist.len(), 3);
        assert_eq!(playlist.current().map(|(index, _)| index), Some(1));
    }

    #[test]
    fn dragged_rows_land_before_the_target_in_their_order() {
        let mut playlist = list(6);
        playlist.set_current(4);
        playlist.select_all(&[1, 4]);
        playlist.move_selected(3);
        assert_eq!(names(&playlist), ["00", "02", "01", "04", "03", "05"]);
        assert_eq!(playlist.current().unwrap().0, 3, "the current track moved");
        playlist.move_selected(99);
        assert_eq!(names(&playlist), ["00", "02", "03", "05", "01", "04"]);
        playlist.move_selected(0);
        assert_eq!(names(&playlist), ["01", "04", "00", "02", "03", "05"]);
    }

    #[test]
    fn sorting_reads_numbers_by_value_and_ignores_case() {
        let mut playlist = Playlist::default();
        playlist.append(vec![
            named("D:/b/Track 10.mp3", None, None),
            named("D:/a/track 2.mp3", None, None),
            named("D:/c/Track 1.mp3", Some("Zemfira"), Some("Iskala")),
        ]);
        playlist.sort(SortKey::FileName);
        assert_eq!(
            names(&playlist),
            ["Track 1", "track 2", "Track 10"],
            "by file name"
        );
        playlist.sort(SortKey::Path);
        assert_eq!(names(&playlist), ["track 2", "Track 10", "Track 1"]);
        playlist.sort(SortKey::Title);
        assert_eq!(
            playlist.entries()[2].name(),
            "Zemfira - Iskala",
            "by the name the row shows"
        );
    }

    #[test]
    fn sorting_keeps_the_current_track_and_the_queue() {
        let mut playlist = list(3);
        playlist.set_current(0);
        playlist.select_all(&[1]);
        playlist.toggle_queue();
        let queued = playlist.entries[1].id;
        playlist.reverse();
        assert_eq!(names(&playlist), ["02", "01", "00"]);
        assert_eq!(playlist.current().unwrap().0, 2);
        assert_eq!(playlist.queue_number(queued), Some(1));
    }

    #[test]
    fn shuffling_the_list_keeps_every_track() {
        let mut playlist = list(8);
        let mut seed = 7usize;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(31).wrapping_add(11);
            seed % n
        };
        playlist.shuffle_list(&mut pick);
        let mut after = names(&playlist);
        assert_ne!(after, names(&list(8)), "the order changed");
        after.sort();
        assert_eq!(after, names(&list(8)));
    }

    #[test]
    fn search_matches_every_word_in_the_name_or_file_name() {
        let entries = vec![
            named("D:/Music/Okean Elzy - Obijmy.mp3", None, None),
            named("D:/Music/05.flac", Some("Okean Elzy"), Some("Druh")),
            named("D:/Music/07.flac", Some("DakhaBrakha"), Some("Vesna")),
        ];
        assert_eq!(search(&entries, ""), [0, 1, 2]);
        assert_eq!(search(&entries, "  okean "), [0, 1]);
        assert_eq!(search(&entries, "elzy DRUH"), [1]);
        assert_eq!(search(&entries, "07.flac"), [2], "the file name counts");
        assert!(search(&entries, "okean vesna").is_empty());
    }

    #[test]
    fn natural_order_reads_like_people_do() {
        assert_eq!(natural_cmp("track 2", "Track 10"), Ordering::Less);
        assert_eq!(natural_cmp("a", "B"), Ordering::Less);
        assert_eq!(natural_cmp("007", "7"), Ordering::Equal);
        assert_eq!(
            natural_cmp("disc 1 track 9", "disc 1 track 10"),
            Ordering::Less
        );
        assert_eq!(natural_cmp("abc", "ab"), Ordering::Greater);
        assert_eq!(natural_cmp("", "a"), Ordering::Less);
    }
    fn file(path: &str) -> Entry {
        Entry::new(Location::File(PathBuf::from(path)), TrackMeta::default())
    }

    #[test]
    fn an_add_passes_over_tracks_the_list_has_and_says_where_they_are() {
        let mut playlist = list(3);
        // 01 is there already; 07 is new; 01 again and 07 again count once.
        let added = playlist.add(
            vec![
                file("D:/Music/01.flac"),
                file("D:/Music/07.flac"),
                file("D:/Music/01.flac"),
                file("D:/Music/07.flac"),
            ],
            None,
        );
        assert_eq!(playlist.len(), 4);
        assert_eq!(
            added,
            Added {
                added: 1,
                first: Some(1),
                old: vec![1],
            }
        );
        // Adding the same folder again adds nothing.
        let again = playlist.add(test_entries(3), None);
        assert_eq!(again.added, 0);
        assert_eq!(again.old, [0, 1, 2]);
        assert_eq!(again.first, Some(0));
        assert_eq!(playlist.len(), 4);
    }

    #[test]
    fn a_new_track_asked_for_first_is_where_it_went_in() {
        let mut playlist = list(3);
        // Dropped on row 1: the new track goes before it, the old one moves.
        let added = playlist.add(
            vec![file("D:/Music/09.flac"), file("D:/Music/02.flac")],
            Some(1),
        );
        assert_eq!(added.first, Some(1));
        assert_eq!(added.old, [3], "02 moved down by the one that went in");
        assert_eq!(playlist.len(), 4);
    }

    #[test]
    fn cue_tracks_and_streams_are_told_apart_by_number_and_address() {
        let mut playlist = Playlist::default();
        let track = |number| {
            let mut entry = file("D:/Rips/Gloria.flac");
            entry.span = Some(crate::playlist::Span {
                start: 0.,
                end: None,
                number,
            });
            entry
        };
        playlist.add(vec![track(1), track(2)], None);
        let again = playlist.add(vec![track(2), track(3)], None);
        assert_eq!((again.added, again.old.clone()), (1, vec![1]));
        let radio = |url: &str| Entry::new(Location::Url(url.into()), TrackMeta::default());
        playlist.add(vec![radio("http://radio.example.com/jazz")], None);
        let more = playlist.add(
            vec![
                radio("http://radio.example.com/jazz"),
                radio("http://radio.example.com/Jazz"),
            ],
            None,
        );
        assert_eq!(more.added, 1, "an address keeps its case");
        assert_eq!(more.old, [3]);
    }

    #[test]
    fn songs_of_one_file_are_told_apart_and_stay_on_the_disk() {
        let song = |n| {
            let mut entry = file("D:/Games/Steppe Run.nsf");
            entry.song = Some(n);
            entry
        };
        let mut playlist = Playlist::default();
        playlist.add(vec![song(0), song(1)], None);
        let again = playlist.add(vec![song(1), song(2)], None);
        assert_eq!((again.added, again.old.clone()), (1, vec![1]));
        // Deleting the file would take the other songs with it.
        playlist.select_all(&[0, 1, 2]);
        assert_eq!(playlist.deletion(), Deletion::default());
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_a_path_matches_whatever_its_slashes_and_case() {
        let mut playlist = list(2);
        let added = playlist.add(vec![file(r"d:\music\01.FLAC")], None);
        assert_eq!((added.added, added.old), (0, vec![1]));
    }

    /// A whole file as the walk finds it, its tags not read yet.
    fn found(path: &str) -> Entry {
        let mut entry = file(path);
        entry.unread = true;
        entry
    }

    #[test]
    fn a_file_listed_as_its_songs_or_cue_tracks_is_not_added_again() {
        let mut playlist = Playlist::default();
        let song = |n| {
            let mut entry = file("D:/Games/Steppe Run.nsf");
            entry.song = Some(n);
            entry
        };
        let mut cue = file("D:/Rips/Gloria.flac");
        cue.span = Some(crate::playlist::Span {
            start: 0.,
            end: None,
            number: 1,
        });
        playlist.add(vec![song(0), song(1), cue], None);
        let again = playlist.add(
            vec![
                found("D:/Games/Steppe Run.nsf"),
                found("D:/Rips/Gloria.flac"),
            ],
            None,
        );
        assert_eq!(again.added, 0);
        assert_eq!(again.old, [0, 2], "the first row of each file");
        assert_eq!(again.first, Some(0));
        assert_eq!(playlist.len(), 3);
    }

    #[test]
    fn a_whole_file_picked_with_its_cue_sheet_comes_in_once() {
        let mut playlist = Playlist::default();
        let mut cue = file("D:/Rips/Gloria.flac");
        cue.span = Some(crate::playlist::Span {
            start: 0.,
            end: None,
            number: 1,
        });
        let added = playlist.add(vec![cue, found("D:/Rips/Gloria.flac")], None);
        assert_eq!((added.added, playlist.len()), (1, 1));
    }

    #[test]
    fn a_result_for_a_row_read_already_changes_nothing() {
        let mut playlist = unread_list();
        let id = playlist.entries()[1].id();
        let three = songs(&["Dawn", "Dusk", "Night"]);
        assert_eq!(
            playlist.apply_reads(vec![(id, three.clone()), (id, three.clone())]),
            1
        );
        assert_eq!(playlist.len(), 5);
        assert_eq!(playlist.apply_reads(vec![(id, three)]), 0);
        assert_eq!(playlist.len(), 5);
    }

    #[test]
    fn a_search_deselects_the_rows_out_of_sight() {
        let mut playlist = list(4);
        playlist.select_all(&[0, 1, 2, 3]);
        playlist.keep_selection_in(&[1, 3]);
        assert_eq!(selected(&playlist), [1, 3]);
    }

    #[test]
    fn cyrillic_letters_sort_in_the_order_of_their_alphabets() {
        let in_order = |letters: &str| {
            let mut sorted: Vec<String> = letters.split(' ').rev().map(String::from).collect();
            sorted.sort_by(|a, b| natural_cmp(a, b));
            assert_eq!(sorted.join(" "), letters);
        };
        in_order("а б в г ґ д е є ж з и і ї й к л м н о п р с т у ф х ц ч ш щ ь ю я");
        in_order("д е ё ж щ ъ ы ь э ю я");
        assert_eq!(natural_cmp("Іскра", "іскра"), Ordering::Equal);
        assert_eq!(natural_cmp("Пісня 2", "пісня 10"), Ordering::Less);
        assert_eq!(natural_cmp("zebra", "Їжак"), Ordering::Less);
    }

    #[test]
    fn delete_from_disk_takes_whole_files_and_leaves_cue_tracks_and_stations() {
        let mut playlist = Playlist::default();
        let mut cue = file("D:/Rips/Gloria.flac");
        cue.span = Some(crate::playlist::Span {
            start: 0.,
            end: None,
            number: 1,
        });
        playlist.append(vec![
            file("D:/Music/a.mp3"),
            cue,
            Entry::new(
                Location::Url("http://radio.example.com/jazz".into()),
                TrackMeta::default(),
            ),
            file("D:/Music/b.flac"),
        ]);
        let ids: Vec<u64> = playlist.entries().iter().map(Entry::id).collect();
        playlist.select_all(&[0, 1, 2, 3]);
        let deletion = playlist.deletion();
        assert_eq!(deletion.ids, [ids[0], ids[3]]);
        assert_eq!(
            deletion.files,
            [
                PathBuf::from("D:/Music/a.mp3"),
                PathBuf::from("D:/Music/b.flac")
            ]
        );
        // Only a CUE track and a station selected: the item is greyed.
        playlist.select_only(&[1, 2]);
        assert_eq!(playlist.deletion(), Deletion::default());
        playlist.select_none();
        assert!(playlist.deletion().ids.is_empty());
        // The rows leave the list once their files went.
        playlist.select_only(&[0, 3]);
        assert_eq!(playlist.remove_ids(&playlist.deletion().ids), 2);
        assert_eq!(playlist.len(), 2);
    }

    #[test]
    fn select_only_leaves_just_those_tracks_selected() {
        let mut playlist = list(4);
        playlist.select_all(&[0, 1, 2, 3]);
        playlist.select_only(&[1, 3]);
        let selected: Vec<bool> = playlist
            .entries()
            .iter()
            .map(|entry| entry.selected)
            .collect();
        assert_eq!(selected, [false, true, false, true]);
    }

    fn copy_list() -> Playlist {
        let mut playlist = Playlist::default();
        let mut cue = Entry::new(
            Location::File(PathBuf::from("D:/Music/Gloria/CDImage.flac")),
            TrackMeta::default(),
        );
        cue.span = Some(crate::playlist::Span {
            start: 0.,
            end: None,
            number: 3,
        });
        let station = TrackMeta {
            title: Some("Night Jazz".into()),
            ..TrackMeta::default()
        };
        playlist.append(vec![
            Entry::new(
                Location::File(PathBuf::from("D:/Music/Okean Elzy/Obijmy.flac")),
                TrackMeta::default(),
            ),
            cue,
            Entry::new(
                Location::Url("http://radio.example.com/jazz".into()),
                station,
            ),
            Entry::new(
                Location::File(PathBuf::from("D:/Music/b.mp3")),
                TrackMeta::default(),
            ),
        ]);
        playlist
    }

    #[test]
    fn copying_one_file_gives_its_path_or_its_name_with_the_extension() {
        let mut playlist = copy_list();
        playlist.select_only(&[0]);
        assert_eq!(
            playlist.copy_text(CopyText::Path),
            "D:/Music/Okean Elzy/Obijmy.flac"
        );
        assert_eq!(playlist.copy_text(CopyText::Name), "Obijmy.flac");
        playlist.select_none();
        assert_eq!(playlist.copy_text(CopyText::Path), "");
    }

    #[test]
    fn copying_several_files_gives_one_line_each_in_list_order() {
        let mut playlist = copy_list();
        playlist.select_only(&[3, 0]);
        assert_eq!(
            playlist.copy_text(CopyText::Path),
            "D:/Music/Okean Elzy/Obijmy.flac\nD:/Music/b.mp3"
        );
        assert_eq!(playlist.copy_text(CopyText::Name), "Obijmy.flac\nb.mp3");
    }

    #[test]
    fn copying_a_cue_track_gives_its_audio_file() {
        let mut playlist = copy_list();
        playlist.select_only(&[1]);
        assert_eq!(
            playlist.copy_text(CopyText::Path),
            "D:/Music/Gloria/CDImage.flac"
        );
        assert_eq!(playlist.copy_text(CopyText::Name), "CDImage.flac");
    }

    #[test]
    fn copying_a_station_gives_its_address_and_its_row_name() {
        let mut playlist = copy_list();
        playlist.select_only(&[2]);
        assert_eq!(
            playlist.copy_text(CopyText::Path),
            "http://radio.example.com/jazz"
        );
        assert_eq!(playlist.copy_text(CopyText::Name), "Night Jazz");
    }

    #[test]
    fn copying_a_mixed_selection_gives_each_kind_its_own_line() {
        let mut playlist = copy_list();
        playlist.select_only(&[0, 1, 2]);
        assert_eq!(
            playlist.copy_text(CopyText::Name),
            "Obijmy.flac\nCDImage.flac\nNight Jazz"
        );
        assert_eq!(
            playlist.copy_text(CopyText::Path),
            "D:/Music/Okean Elzy/Obijmy.flac\nD:/Music/Gloria/CDImage.flac\nhttp://radio.example.com/jazz"
        );
    }

    fn reveal_list() -> Playlist {
        let mut playlist = Playlist::default();
        let mut cue = Entry::new(
            Location::File(PathBuf::from("D:/Music/Gloria/CDImage.flac")),
            TrackMeta::default(),
        );
        cue.span = Some(crate::playlist::Span {
            start: 0.,
            end: None,
            number: 2,
        });
        let file =
            |path: &str| Entry::new(Location::File(PathBuf::from(path)), TrackMeta::default());
        playlist.append(vec![
            file("D:/Music/Okean Elzy/Obijmy.flac"),
            file("D:/Music/Okean Elzy/Druh.flac"),
            cue,
            Entry::new(
                Location::Url("http://radio.example.com/jazz".into()),
                TrackMeta::default(),
            ),
            file("E:/Old/gone.mp3"),
            file("D:/Music/Okean Elzy/Obijmy.flac"),
        ]);
        playlist
    }

    fn there(path: &Path) -> bool {
        !path.starts_with("E:/Old") && !path.ends_with("Missing.flac")
    }

    #[test]
    fn one_file_opens_its_folder_with_it_selected() {
        let mut playlist = reveal_list();
        playlist.select_only(&[0]);
        let plan = plan_reveal(&playlist.selected_files(), there);
        assert_eq!(
            plan.folders,
            [Reveal {
                folder: PathBuf::from("D:/Music/Okean Elzy"),
                files: vec![PathBuf::from("D:/Music/Okean Elzy/Obijmy.flac")],
            }]
        );
        assert!(plan.gone.is_empty());
    }

    #[test]
    fn several_files_of_one_folder_open_it_once() {
        let mut playlist = reveal_list();
        playlist.select_only(&[1, 0]);
        let plan = plan_reveal(&playlist.selected_files(), there);
        assert_eq!(plan.folders.len(), 1);
        assert_eq!(
            plan.folders[0].files,
            [
                PathBuf::from("D:/Music/Okean Elzy/Obijmy.flac"),
                PathBuf::from("D:/Music/Okean Elzy/Druh.flac")
            ],
            "in list order"
        );
    }

    #[test]
    fn files_of_several_folders_open_each_folder_once_in_list_order() {
        let mut playlist = reveal_list();
        playlist.select_only(&[2, 0, 1]);
        let folders: Vec<_> = plan_reveal(&playlist.selected_files(), there)
            .folders
            .into_iter()
            .map(|reveal| (reveal.folder, reveal.files.len()))
            .collect();
        assert_eq!(
            folders,
            [
                (PathBuf::from("D:/Music/Okean Elzy"), 2),
                (PathBuf::from("D:/Music/Gloria"), 1)
            ]
        );
    }

    #[test]
    fn a_cue_track_shows_its_audio_file_and_a_station_shows_nothing() {
        let mut playlist = reveal_list();
        playlist.select_only(&[2]);
        assert_eq!(
            plan_reveal(&playlist.selected_files(), there).folders[0].files,
            [PathBuf::from("D:/Music/Gloria/CDImage.flac")]
        );
        playlist.select_only(&[3]);
        assert_eq!(
            plan_reveal(&playlist.selected_files(), there),
            RevealPlan::default()
        );
        assert!(!playlist.has_revealable(), "greyed for a station alone");
        playlist.select_only(&[3, 0]);
        assert!(playlist.has_revealable());
        assert_eq!(
            plan_reveal(&playlist.selected_files(), there).folders.len(),
            1
        );
        playlist.select_none();
        assert!(!playlist.has_revealable());
    }

    #[test]
    fn a_gone_file_opens_its_folder_or_is_named_when_the_folder_is_gone() {
        let mut playlist = reveal_list();
        // Folder there, file gone: the folder opens with nothing selected.
        let missing = |path: &Path| there(path) && !path.ends_with("Druh.flac");
        playlist.select_only(&[1]);
        let plan = plan_reveal(&playlist.selected_files(), missing);
        assert_eq!(
            plan.folders,
            [Reveal {
                folder: PathBuf::from("D:/Music/Okean Elzy"),
                files: Vec::new(),
            }]
        );
        // File and folder gone: a notice's worth of names.
        playlist.select_only(&[4, 0]);
        let plan = plan_reveal(&playlist.selected_files(), there);
        assert_eq!(plan.gone, ["gone.mp3"]);
        assert_eq!(plan.folders.len(), 1);
    }

    #[test]
    fn a_file_listed_twice_is_selected_once() {
        let mut playlist = reveal_list();
        playlist.select_only(&[0, 5]);
        assert_eq!(
            plan_reveal(&playlist.selected_files(), there).folders[0]
                .files
                .len(),
            1
        );
    }

    fn unread_list() -> Playlist {
        let mut playlist = Playlist::default();
        let rows: Vec<Entry> = ["a", "b", "c"]
            .iter()
            .map(|name| {
                let mut entry = Entry::new(
                    Location::File(PathBuf::from(format!("D:/Music/{name}.mp3"))),
                    TrackMeta::default(),
                );
                entry.unread = true;
                entry
            })
            .collect();
        playlist.append(rows);
        playlist
    }

    fn songs(titles: &[&str]) -> crate::playlist::reader::Songs {
        match titles {
            [only] => vec![(
                None,
                TrackMeta {
                    title: Some((*only).into()),
                    duration: Some(60.),
                    ..TrackMeta::default()
                },
            )],
            many => many
                .iter()
                .enumerate()
                .map(|(n, title)| {
                    (
                        Some(n as u32),
                        TrackMeta {
                            title: Some((*title).into()),
                            ..TrackMeta::default()
                        },
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn what_the_reader_read_fills_the_rows_and_unread_counts_fall() {
        let mut playlist = unread_list();
        assert_eq!(playlist.unread_count(), 3);
        assert_eq!(playlist.unread_flags(), [true, true, true]);
        let ids: Vec<u64> = playlist.entries().iter().map(Entry::id).collect();
        let changed = playlist.apply_reads(vec![
            (ids[2], songs(&["Third"])),
            (ids[0], songs(&["First"])),
        ]);
        assert_eq!(changed, 2);
        assert_eq!(playlist.entries()[0].meta.title.as_deref(), Some("First"));
        assert_eq!(playlist.entries()[0].meta.duration, Some(60.));
        assert!(!playlist.entries()[0].unread && playlist.entries()[1].unread);
        assert_eq!(playlist.unread_count(), 1);
        assert_eq!(playlist.read_job(1).unwrap().id, ids[1]);
        assert!(playlist.read_job(0).is_none(), "read rows have no job");
        // A track that left the list meanwhile is skipped.
        playlist.remove_ids(&[ids[1]]);
        assert_eq!(playlist.apply_reads(vec![(ids[1], songs(&["Gone"]))]), 0);
    }

    #[test]
    fn a_file_of_several_songs_gets_a_row_per_song_when_read() {
        let mut playlist = unread_list();
        let id = playlist.entries()[1].id();
        playlist.select_only(&[2]);
        playlist.apply_reads(vec![(id, songs(&["Dawn", "Dusk", "Night"]))]);
        let titles: Vec<_> = playlist
            .entries()
            .iter()
            .map(|entry| entry.meta.title.clone().unwrap_or_default())
            .collect();
        assert_eq!(titles, ["", "Dawn", "Dusk", "Night", ""]);
        assert_eq!(playlist.entries()[2].song, Some(1));
        assert!(playlist.entries()[3].song == Some(2) && !playlist.entries()[3].unread);
        assert!(
            playlist.entries()[4].selected,
            "the selection moved with its row"
        );
    }

    #[test]
    fn tracks_named_by_id_move_go_to_the_bin_and_are_shown_like_the_selected_ones() {
        let mut playlist = list(5);
        let ids: Vec<u64> = playlist.entries().iter().map(Entry::id).collect();
        playlist.move_ids(&[ids[3], ids[0]], 2);
        assert_eq!(names(&playlist), ["01", "00", "03", "02", "04"]);
        playlist.move_ids(&[ids[1]], usize::MAX);
        assert_eq!(names(&playlist), ["00", "03", "02", "04", "01"]);
        let deletion = playlist.deletion_of(&[ids[2], ids[4]]);
        assert_eq!(deletion.ids, [ids[2], ids[4]]);
        assert_eq!(deletion.files.len(), 2);
        assert!(playlist.deletion().ids.is_empty(), "nothing is selected");
        let plan = plan_reveal(&playlist.files_of(&[ids[2]]), |_| true);
        assert_eq!(plan.folders.len(), 1);
        assert_eq!(plan.folders[0].files, [PathBuf::from("D:/Music/02.flac")]);
        assert_eq!(
            plan_reveal(&playlist.selected_files(), |_| true),
            RevealPlan::default()
        );
    }
}
