//! The playlist from outside: what is in it, adding, removing, moving,
//! sorting, selecting and queueing tracks, playlist files, and the files on
//! the disk (spec 6, 8.1).

use super::{Reply, later};
use crate::playlist::{Location, SortKey, listfile, scan};
use crate::ui::Player;
use crate::ui::playlist_ops::{AddReport, Insert};
use commands::{Listing, Order, Removal, Selection, SortBy, Track, Which};
use gpui_kit::*;
use outside::Answer;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

/// How many folders "reveal" names; it opens them all.
const NAMED: usize = 20;
/// Between two looks for work done off the window's thread.
const PAUSE: Duration = Duration::from_millis(10);

/// What `receiver` gets, waited for without holding the window's thread;
/// none when the sender went away. The pauses are slept on a thread of their
/// own, not timed, as the add's walk does: they follow the disk and the
/// network.
pub(super) async fn arrival<T>(receiver: &Receiver<T>, cx: &mut AsyncApp) -> Option<T> {
    loop {
        match receiver.try_recv() {
            Ok(value) => return Some(value),
            Err(TryRecvError::Disconnected) => return None,
            Err(TryRecvError::Empty) => {
                cx.background_spawn(async { std::thread::sleep(PAUSE) })
                    .await;
            }
        }
    }
}

impl Player {
    pub(super) fn list(
        &mut self,
        listing: &Listing,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let search = listing.search.as_deref().unwrap_or_default();
        let genre = listing.genre.as_deref().map(str::to_lowercase);
        let mut found: Vec<usize> = crate::playlist::search(self.playlist.entries(), search)
            .into_iter()
            .filter(|&index| {
                let entry = &self.playlist.entries()[index];
                (!listing.selected || entry.selected)
                    && (!listing.queued || self.playlist.queue_number(entry.id()).is_some())
                    && genre.as_ref().is_none_or(|genre| {
                        entry
                            .meta
                            .about
                            .as_ref()
                            .and_then(|about| about.genre.as_ref())
                            .is_some_and(|has| has.to_lowercase().contains(genre.as_str()))
                    })
            })
            .collect();
        let play = |index: usize| self.plays.of(&self.playlist.entries()[index].key());
        match listing.order {
            Order::List => {}
            Order::LastPlayed => {
                found.sort_by_key(|&index| play(index).map_or(0, |play| play.last))
            }
            Order::Plays => found.sort_by_key(|&index| play(index).map_or(0, |play| play.count)),
        }
        let total = found.len();
        let shown: Vec<usize> = found
            .into_iter()
            .skip(listing.from - 1)
            .take(listing.count)
            .collect();
        let rows: Vec<(serde_json::Map<String, Value>, Option<PathBuf>)> = shown
            .iter()
            .map(|&index| {
                let entry = &self.playlist.entries()[index];
                let mut row = self.about_track(Some(index), entry);
                if let Some(number) = self.playlist.queue_number(entry.id()) {
                    row.insert("queue".into(), number.into());
                }
                if let Some(play) = play(index) {
                    row.insert("plays".into(), play.count.into());
                    row.insert("last-played".into(), crate::format::utc(play.last).into());
                }
                if entry.selected {
                    row.insert("selected".into(), true.into());
                }
                if entry.failed {
                    row.insert("failed".into(), true.into());
                }
                if self
                    .track
                    .as_ref()
                    .is_some_and(|track| track.id == entry.id())
                {
                    row.insert("current".into(), true.into());
                }
                (row, entry.location.file().map(Path::to_path_buf))
            })
            .collect();
        let (from, count) = (listing.from, rows.len());
        Ok(later(|told| {
            // Whether each file is there asks the disk, which may sleep.
            cx.background_spawn(async move {
                let tracks: Vec<Value> = rows
                    .into_iter()
                    .map(|(mut row, file)| {
                        if file.is_some_and(|file| !file.exists()) {
                            row.insert("missing".into(), true.into());
                        }
                        Value::Object(row)
                    })
                    .collect();
                let _ = told.send(Answer::Done(json!({
                    "tracks": tracks,
                    "found": total,
                    "from": from,
                    "more": from - 1 + count < total,
                })));
            })
            .detach();
        }))
    }

    /// The genres and how many tracks have each, the most first.
    pub(super) fn genres(&self) -> Value {
        let mut genres: Vec<(String, usize)> = Vec::new();
        let (mut without, mut unread) = (0, 0);
        for entry in self.playlist.entries() {
            match entry
                .meta
                .about
                .as_ref()
                .map(|about| about.genre.as_deref())
            {
                None => unread += 1,
                Some(None) => without += 1,
                Some(Some(genre)) => match genres
                    .iter_mut()
                    .find(|(known, _)| known.eq_ignore_ascii_case(genre))
                {
                    Some((_, count)) => *count += 1,
                    None => genres.push((genre.to_string(), 1)),
                },
            }
        }
        genres.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let genres: Vec<Value> = genres
            .into_iter()
            .map(|(genre, tracks)| json!({ "genre": genre, "tracks": tracks }))
            .collect();
        let mut told = json!({ "genres": genres, "without-genre": without });
        if unread > 0 {
            // A playlist saved before the player kept genres is read in the
            // background after a start.
            told["not-read-yet"] = unread.into();
        }
        told
    }

    pub(super) fn add_as_told(
        &mut self,
        what: &[String],
        before: Option<Track>,
        play: bool,
        slow: bool,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let at = before.map(|track| self.find(track)).transpose()?;
        let (mut streams, mut paths, mut missing) = (Vec::new(), Vec::new(), Vec::new());
        for item in what {
            match Location::parse(item) {
                Location::Url(url) => streams.push(scan::stream(url, None)),
                Location::File(path) if path.exists() => paths.push(path),
                Location::File(_) => missing.push(item.clone()),
            }
        }
        if streams.is_empty() && paths.is_empty() {
            return Err(format!(
                "Nothing to add: {} isn't there.",
                missing.join(", ")
            ));
        }
        let streams_added = self.playlist.add(streams, at);
        let first_stream = streams_added
            .first
            .and_then(|index| self.playlist.get(index))
            .map(crate::playlist::Entry::id);
        self.refresh_view(cx);
        self.playlist_changed();
        let insert = match at {
            Some(at) => Insert::Before(at + streams_added.added),
            None if play && first_stream.is_none() => Insert::EndAndPlay,
            None => Insert::End,
        };
        let (report, reports) = std::sync::mpsc::channel();
        self.add_paths_telling(paths, insert, Some(report), slow, cx);
        Ok(later(|told| {
            cx.spawn(async move |this, cx: &mut AsyncApp| {
                let files = arrival(&reports, cx).await.unwrap_or_default();
                let answer = this.update(cx, |this, cx| {
                    let first = first_stream.or(files.first);
                    if play
                        && insert != Insert::EndAndPlay
                        && let Some(index) = first.and_then(|id| this.playlist.index_of(id))
                    {
                        this.start(index, crate::playlist::Advance::User);
                        cx.notify();
                    }
                    let mut told = json!({
                        "added": streams_added.added + files.added,
                        "already-there": streams_added.old.len() + files.already,
                        "tracks": this.playlist.len(),
                    });
                    if !missing.is_empty() {
                        told["not-found"] = missing.clone().into();
                    }
                    if play {
                        told["playing"] = Value::Object(this.playing());
                    }
                    Answer::Done(told)
                });
                let _ = told
                    .send(answer.unwrap_or_else(|_| Answer::Failed("The player closed.".into())));
            })
            .detach();
        }))
    }

    pub(super) fn remove_as_told(
        &mut self,
        removal: &Removal,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let removed = match removal {
            Removal::Tracks(named) => {
                let ids = self.find_ids(named)?;
                let mut removed = 0;
                self.edit_list(cx, |list| removed = list.remove_ids(&ids));
                removed
            }
            Removal::AllBut(named) => {
                let kept = self.find_ids(named)?;
                let ids: Vec<u64> = self
                    .playlist
                    .entries()
                    .iter()
                    .map(crate::playlist::Entry::id)
                    .filter(|id| !kept.contains(id))
                    .collect();
                let mut removed = 0;
                self.edit_list(cx, |list| removed = list.remove_ids(&ids));
                removed
            }
            Removal::Missing => {
                let mut removed = 0;
                self.edit_list(cx, |list| {
                    removed = list.remove_missing(|path| path.exists())
                });
                removed
            }
        };
        cx.notify();
        Ok(Reply::Now(
            json!({ "removed": removed, "tracks": self.playlist.len() }),
        ))
    }

    pub(super) fn move_as_told(
        &mut self,
        named: &[Which],
        before: Option<Track>,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let ids = self.find_ids(named)?;
        let before = match before {
            Some(track) => self.find(track)?,
            None => self.playlist.len(),
        };
        self.edit_list(cx, |list| list.move_ids(&ids, before));
        cx.notify();
        let places: Vec<usize> = ids
            .iter()
            .filter_map(|&id| self.playlist.index_of(id))
            .map(|index| index + 1)
            .collect();
        Ok(Reply::Now(json!({ "now-at": places })))
    }

    pub(super) fn sort_as_told(&mut self, by: SortBy, cx: &mut Context<Self>) -> Reply {
        let key = match by {
            SortBy::Title => SortKey::Title,
            SortBy::FileName => SortKey::FileName,
            SortBy::Path => SortKey::Path,
        };
        self.edit_list(cx, |list| list.sort(key));
        self.order_changed(cx)
    }

    pub(super) fn mix(&mut self, cx: &mut Context<Self>) -> Reply {
        self.edit_list(cx, |list| {
            list.shuffle_list(&mut |n| fastrand::usize(..n));
        });
        self.order_changed(cx)
    }

    pub(super) fn reverse(&mut self, cx: &mut Context<Self>) -> Reply {
        self.edit_list(cx, crate::playlist::Playlist::reverse);
        self.order_changed(cx)
    }

    fn order_changed(&self, cx: &mut Context<Self>) -> Reply {
        cx.notify();
        let first: Vec<String> = self
            .playlist
            .entries()
            .iter()
            .take(3)
            .map(crate::playlist::Entry::name)
            .collect();
        Reply::Now(json!({ "tracks": self.playlist.len(), "first": first }))
    }

    pub(super) fn select_as_told(
        &mut self,
        selection: &Selection,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let all: Vec<usize> = (0..self.playlist.len()).collect();
        match selection {
            Selection::Tracks(named) => {
                let indices = self.find_all(named)?;
                self.playlist.select_only(&indices);
            }
            Selection::None => self.playlist.select_none(),
            Selection::Invert => self.playlist.invert_selection(&all),
        }
        cx.notify();
        Ok(Reply::Now(
            json!({ "selected": self.playlist.selected_count() }),
        ))
    }

    pub(super) fn queue_as_told(
        &mut self,
        named: &[Which],
        on: bool,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let ids = self.find_ids(named)?;
        self.playlist.set_queued(&ids, on);
        cx.notify();
        let mut queue: Vec<(usize, Value)> = self
            .playlist
            .entries()
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let number = self.playlist.queue_number(entry.id())?;
                Some((
                    number,
                    json!({ "place": index + 1, "id": format!("t{}", entry.id()), "name": entry.name() }),
                ))
            })
            .collect();
        queue.sort_by_key(|(number, _)| *number);
        let queue: Vec<Value> = queue.into_iter().map(|(_, track)| track).collect();
        Ok(Reply::Now(json!({ "queue": queue })))
    }

    pub(super) fn open_list_as_told(
        &mut self,
        file: &Path,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        if !file.is_file() {
            return Err(format!("{} isn't there.", file.display()));
        }
        if !matches!(extension(file).as_deref(), Some("m3u" | "m3u8" | "pls")) {
            return Err("Only M3U, M3U8 and PLS playlists open.".into());
        }
        let (report, reports) = std::sync::mpsc::channel();
        self.add_paths_telling(
            vec![file.to_path_buf()],
            Insert::Replace,
            Some(report),
            false,
            cx,
        );
        Ok(later(|told| {
            cx.spawn(async move |_, cx: &mut AsyncApp| {
                let answer = match arrival(&reports, cx).await {
                    Some(AddReport { added, .. }) if added > 0 => {
                        Answer::Done(json!({ "tracks": added }))
                    }
                    _ => Answer::Failed(
                        "There is no track in it that plays: the playlist stays as it was.".into(),
                    ),
                };
                let _ = told.send(answer);
            })
            .detach();
        }))
    }

    pub(super) fn save_list_as_told(
        &mut self,
        file: &Path,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        if !matches!(extension(file).as_deref(), Some("m3u" | "m3u8" | "pls")) {
            return Err("A playlist is saved as .m3u8, .m3u or .pls.".into());
        }
        let there = file.exists();
        if there && !crate::trash::recyclable(file) {
            return Err(format!(
                "{} is there already and can't go to the Recycle Bin. Name another file.",
                file.display()
            ));
        }
        let items = listfile::items(self.playlist.entries());
        let count = self.playlist.len();
        let (path, to_bin) = (file.to_path_buf(), self.to_bin);
        Ok(later(|told| {
            cx.background_spawn(async move {
                let answer = (|| {
                    if there {
                        to_bin(std::slice::from_ref(&path)).map_err(|e| {
                            format!("{} couldn't go to the Recycle Bin: {e:#}", path.display())
                        })?;
                    }
                    listfile::save(&path, &items)
                        .map_err(|e| format!("Couldn't save {}: {e:#}", path.display()))?;
                    let mut saved = json!({ "saved": path, "tracks": count });
                    if there {
                        saved["old-file"] = "in the Recycle Bin".into();
                    }
                    Ok(saved)
                })();
                let _ = told.send(answer.map_or_else(Answer::Failed, Answer::Done));
            })
            .detach();
        }))
    }

    pub(super) fn delete_as_told(
        &mut self,
        named: &[Which],
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let ids = self.find_ids(named)?;
        let mut deletion = self.playlist.deletion_of(&ids);
        let mut kept: Vec<String> = ids
            .iter()
            .filter(|id| !deletion.ids.contains(id))
            .filter_map(|&id| self.playlist.get(self.playlist.index_of(id)?))
            .map(|entry| {
                format!(
                    "{}: a CUE track or a station has no file of its own",
                    entry.name()
                )
            })
            .collect();
        let (bin, stays): (Vec<PathBuf>, Vec<PathBuf>) = std::mem::take(&mut deletion.files)
            .into_iter()
            .partition(|file| crate::trash::recyclable(file));
        deletion.ids.retain(|&id| {
            let entry = self
                .playlist
                .index_of(id)
                .and_then(|index| self.playlist.get(index));
            entry
                .and_then(|entry| entry.location.file())
                .is_none_or(|file| !stays.iter().any(|staying| staying == file))
        });
        kept.extend(stays.iter().map(|file| {
            format!(
                "{}: the drive has no Recycle Bin, so it stays",
                file.display()
            )
        }));
        deletion.files = bin;
        if deletion.ids.is_empty() {
            return Err(format!("Nothing was deleted. {}", kept.join("; ")));
        }
        let (report, reports) = std::sync::mpsc::channel();
        self.delete_from_disk(deletion, Some(report), cx);
        Ok(later(|told| {
            cx.spawn(async move |_, cx: &mut AsyncApp| {
                let answer = match arrival(&reports, cx).await {
                    Some(Ok(deleted)) => {
                        let mut done = json!({ "deleted": deleted, "where": "the Recycle Bin" });
                        if !kept.is_empty() {
                            done["kept"] = kept.into();
                        }
                        Answer::Done(done)
                    }
                    Some(Err(why)) => Answer::Failed(why),
                    None => Answer::Failed("The player closed.".into()),
                };
                let _ = told.send(answer);
            })
            .detach();
        }))
    }

    pub(super) fn reveal_as_told(&mut self, named: &[Which]) -> Result<Reply, String> {
        let ids = self.find_ids(named)?;
        let plan = self.playlist.reveal_plan_of(&ids, |path| path.exists());
        if !plan.folders.is_empty() {
            (self.reveal)(&plan.folders);
        }
        let folders: Vec<String> = plan
            .folders
            .iter()
            .take(NAMED)
            .map(|reveal| reveal.folder.to_string_lossy().into_owned())
            .collect();
        Ok(Reply::Now(json!({ "opened": folders, "gone": plan.gone })))
    }
}

fn extension(file: &Path) -> Option<String> {
    file.extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
}
