//! Find info for many tracks as one table (spec 6.1, BS45): each track is
//! searched on MusicBrainz in turn, its best match shown in a row with
//! its release's cover and whether it is sure, and what is ticked is written
//! by Save ticked.
//!
//! A ticked row always fills the fields its track has empty, and its cover
//! when it has none. A different value or cover is replaced only when the
//! switch over the table is on, which is BS45's rule for one track (found
//! value offered, taken when ticked) turned into one switch for many.

use super::found_cover::FoundCover;
use super::{PathBuf, TagWindow, Target, found_fields, same_value};
use crate::lookup::batch::{self, Job, Outcome};
use crate::lookup::musicbrainz::{self, Candidate};
use crate::lookup::{self, Note};
use crate::tags::{self, Edit, Fields};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::super::theme::{DANGER, HOVER, MUTED, SELECTED, hsla};
use super::super::widgets::{button, button_when, checkbox};

/// The cancel flag of the last batch started, for a test to set from the
/// request it wants to stop at.
#[cfg(test)]
pub(in crate::ui) static LAST_CANCEL: std::sync::Mutex<Option<Arc<AtomicBool>>> =
    std::sync::Mutex::new(None);

/// One file written for a row: its id, path and name, what was written, and
/// how it went.
type Written = (u64, PathBuf, String, Edit, Result<(), tags::Error>);

/// The side of a row's cover.
const COVER_CELL: f32 = 24.;

/// How a track's search came out.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum RowState {
    /// Not searched yet (or not at all, after Cancel).
    Waiting,
    Found,
    NothingFound,
    NothingToAsk,
    Failed(String),
}

pub(super) struct TableRow {
    pub id: u64,
    pub path: PathBuf,
    /// The track as the playlist names it.
    pub name: String,
    pub state: RowState,
    pub candidates: Vec<Candidate>,
    pub chosen: usize,
    /// The cover of the chosen match's release.
    pub cover: FoundCover,
    pub ticked: bool,
    /// The other candidates are shown under the row.
    pub open: bool,
    /// What the track is searched by; none when it says nothing to look for.
    pub query: Option<musicbrainz::Query>,
}

pub(super) struct Batch {
    pub rows: Vec<TableRow>,
    /// How many rows this run searches, and how many it has answered.
    pub todo: usize,
    pub done: usize,
    /// MusicBrainz is busy and the search is waiting to try again.
    pub busy: bool,
    /// The sound of the track being looked up is being fingerprinted.
    pub listening: bool,
    /// What went wrong with recognising by sound, told once under the table.
    pub note: Option<Note>,
    pub running: bool,
    cancel: Arc<AtomicBool>,
    /// Also replace values and covers that differ from the found ones.
    pub replace_existing: bool,
}

impl Batch {
    fn total(&self) -> usize {
        self.todo
    }

    /// The line over the table: how far the search is, or how it ended.
    pub fn status(&self) -> String {
        if self.running && self.busy {
            return "MusicBrainz is busy, trying again...".to_string();
        }
        if self.running && self.listening {
            return format!("Listening to {} of {}...", self.done + 1, self.total());
        }
        if self.running {
            return format!("Searching {} of {}...", self.done + 1, self.total());
        }
        let found = self
            .rows
            .iter()
            .filter(|row| row.state == RowState::Found)
            .count();
        let sure = self
            .rows
            .iter()
            .filter(|row| row.state == RowState::Found && row.candidates[row.chosen].sure)
            .count();
        let line = format!(
            "Found {found} of {} tracks, {sure} of them sure",
            self.rows.len()
        );
        let covers =
            |told: fn(&FoundCover) -> bool| self.rows.iter().filter(|row| told(&row.cover)).count();
        let loading = match covers(FoundCover::is_wanted) {
            0 => None,
            left => Some(format!("Loading covers, {left} left")),
        };
        let failed = match covers(FoundCover::is_failed) {
            0 => None,
            1 => Some("1 cover couldn't be loaded".to_string()),
            many => Some(format!("{many} covers couldn't be loaded")),
        };
        let note = self.note.map(|note| note.text().to_string());
        std::iter::once(line)
            .chain(loading)
            .chain(failed)
            .chain(note)
            .collect::<Vec<_>>()
            .join(". ")
    }

    /// The window is closing: the search stops before its next request.
    pub(super) fn stop(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// The search or the covers are still on their way.
    fn is_busy(&self) -> bool {
        self.running || self.rows.iter().any(|row| row.cover.is_wanted())
    }
}

/// What writing a found candidate does to one track: it fills the fields the
/// track has empty, and replaces the ones that differ only when `replace`.
pub(crate) fn edit_for(candidate: &Candidate, fields: &Fields, replace: bool) -> Edit {
    let mut edit = Edit::default();
    for (field, found) in found_fields(candidate) {
        let have = field.of(fields).unwrap_or_default();
        let empty = have.trim().is_empty();
        let differs = !same_value(field, &have, &found);
        if empty || (replace && differs) {
            // A number that doesn't parse is left out: it can't have come
            // from the search.
            let _ = field.put(&mut edit, &found);
        }
    }
    edit
}

/// What a candidate says, for a row: "Okean Elzy - Obijmy, Gloria (2005), 3/12".
fn found_line(candidate: &Candidate) -> String {
    let mut line = format!("{} - {}", candidate.artist, candidate.title);
    if let Some(release) = &candidate.release {
        line.push_str(&format!(", {}", release.title));
        if let Some(year) = &release.year {
            line.push_str(&format!(" ({year})"));
        }
        if let (Some(n), Some(total)) = (release.track, release.tracks) {
            line.push_str(&format!(", {n}/{total}"));
        }
    }
    line
}

impl TagWindow {
    /// Find info for the tracks: one at a time through the table.
    pub(super) fn start_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<TableRow> = self
            .editable()
            .filter_map(|target| {
                Some(TableRow {
                    id: target.id,
                    path: target.path()?.to_path_buf(),
                    name: crate::format::track_name(&target.meta, &target.location.fallback_name()),
                    state: RowState::Waiting,
                    candidates: Vec::new(),
                    chosen: 0,
                    cover: FoundCover::Unasked,
                    ticked: false,
                    open: false,
                    query: musicbrainz::query_from(
                        target.fields.artist.as_deref(),
                        target.fields.title.as_deref(),
                        &target.file_name(),
                        target.meta.duration,
                    ),
                })
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        self.notice = None;
        let todo = rows.len();
        self.batch = Some(Batch {
            rows,
            todo,
            done: 0,
            busy: false,
            listening: false,
            note: None,
            running: false,
            cancel: Arc::new(AtomicBool::new(false)),
            replace_existing: false,
        });
        self.run_rows((0..todo).collect(), window, cx);
    }

    /// Search again the rows that failed to reach MusicBrainz, load again the
    /// covers that failed, and only them.
    pub(super) fn retry_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = &mut self.batch else {
            return;
        };
        if batch.is_busy() {
            return;
        }
        for row in &mut batch.rows {
            row.cover.retry();
        }
        let failed: Vec<usize> = batch
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row.state, RowState::Failed(_)))
            .map(|(index, _)| index)
            .collect();
        self.load_covers(cx);
        if !failed.is_empty() {
            self.run_rows(failed, window, cx);
        }
        cx.notify();
    }

    /// Search the rows at `indices`, one after another: each answer fills its
    /// row as it comes.
    fn run_rows(&mut self, indices: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = self.batch.as_mut() else {
            return;
        };
        let jobs: Vec<Job> = indices
            .iter()
            .map(|&index| Job {
                path: batch.rows[index].path.clone(),
                query: batch.rows[index].query.clone(),
            })
            .collect();
        for &index in &indices {
            let row = &mut batch.rows[index];
            row.state = RowState::Waiting;
            row.ticked = false;
            row.cover = FoundCover::Unasked;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        #[cfg(test)]
        {
            *LAST_CANCEL.lock().unwrap() = Some(cancel.clone());
        }
        batch.cancel = cancel.clone();
        batch.todo = indices.len();
        batch.done = 0;
        batch.busy = false;
        batch.listening = false;
        batch.running = true;
        let (client, pacing, sound) =
            (self.client.clone(), self.pacing.clone(), self.sound.clone());
        let run = cancel.clone();
        let (sender, receiver) = std::sync::mpsc::channel::<Option<(usize, Outcome)>>();
        cx.spawn_in(window, async move |this, cx| {
            let worker = cx.background_executor().spawn(async move {
                batch::run(
                    &jobs,
                    &*client,
                    sound.as_ref(),
                    &cancel,
                    &*pacing.pace,
                    &lookup::cancellable(&cancel, &*pacing.pause),
                    &mut |index, outcome| {
                        let _ = sender.send(Some((index, outcome)));
                    },
                );
                let _ = sender.send(None);
            });
            loop {
                let mut answers = Vec::new();
                let mut done = false;
                for message in receiver.try_iter() {
                    match message {
                        Some(answer) => answers.push(answer),
                        None => done = true,
                    }
                }
                if !answers.is_empty() || done {
                    let answers = answers
                        .into_iter()
                        .map(|(index, outcome)| (indices[index], outcome))
                        .collect();
                    let _ = this.update(cx, |this, cx| this.table_answers(&run, answers, done, cx));
                }
                if done {
                    break;
                }
                // A wait on a thread of its own: answers come at the
                // pace of the network.
                cx.background_executor()
                    .spawn(async { std::thread::sleep(Duration::from_millis(10)) })
                    .await;
            }
            worker.await;
        })
        .detach();
    }

    /// What a run heard, by row. An older run's answers are dropped: the
    /// rows and the count are another search's now.
    fn table_answers(
        &mut self,
        run: &Arc<AtomicBool>,
        answers: Vec<(usize, Outcome)>,
        done: bool,
        cx: &mut Context<Self>,
    ) {
        if !self
            .batch
            .as_ref()
            .is_some_and(|batch| Arc::ptr_eq(&batch.cancel, run))
        {
            return;
        }
        for (index, outcome) in answers {
            self.table_answer(index, outcome);
        }
        if done && let Some(batch) = self.batch.as_mut() {
            batch.running = false;
            batch.busy = false;
            batch.listening = false;
        }
        self.load_covers(cx);
        cx.notify();
    }

    fn table_answer(&mut self, index: usize, outcome: Outcome) {
        let cover = match &outcome {
            Outcome::Found(candidates) => self.cover_of(&candidates[0]),
            _ => FoundCover::Unasked,
        };
        let Some(batch) = self.batch.as_mut() else {
            return;
        };
        match outcome {
            Outcome::Busy => {
                batch.busy = true;
                return;
            }
            Outcome::Listening => {
                batch.listening = true;
                batch.busy = false;
                return;
            }
            Outcome::Searching => {
                batch.listening = false;
                batch.busy = false;
                return;
            }
            // The first problem stays: a refused key outlasts a hiccup.
            Outcome::Noted(note) => {
                batch.note.get_or_insert(note);
                return;
            }
            _ => {}
        }
        let Some(row) = batch.rows.get_mut(index) else {
            return;
        };
        batch.busy = false;
        batch.listening = false;
        batch.done += 1;
        let cancelled = batch.cancel.load(Ordering::Acquire);
        match outcome {
            Outcome::Found(candidates) => {
                // Sure matches come ticked; unsure ones wait for the user.
                row.ticked = candidates[0].sure;
                row.candidates = candidates;
                row.state = RowState::Found;
                if !(cancelled && cover.is_wanted()) {
                    row.cover = cover;
                }
            }
            Outcome::NothingFound => row.state = RowState::NothingFound,
            Outcome::NothingToAsk => row.state = RowState::NothingToAsk,
            Outcome::Failed(why) => row.state = RowState::Failed(why),
            _ => {}
        }
    }

    /// Cancel: what was found so far stays in the table.
    pub(in crate::ui) fn cancel_batch(&mut self, cx: &mut Context<Self>) {
        if let Some(batch) = &mut self.batch {
            batch.cancel.store(true, Ordering::Release);
            for row in batch.rows.iter_mut().filter(|row| row.cover.is_wanted()) {
                row.cover = FoundCover::Unasked;
            }
        }
        cx.notify();
    }

    /// Back to the fields, writing nothing.
    pub(super) fn leave_table(&mut self, cx: &mut Context<Self>) {
        self.cancel_batch(cx);
        self.batch = None;
        cx.notify();
    }

    pub(super) fn set_row_ticked(&mut self, row: usize, ticked: bool, cx: &mut Context<Self>) {
        if let Some(row) = self
            .batch
            .as_mut()
            .and_then(|batch| batch.rows.get_mut(row))
            .filter(|row| row.state == RowState::Found)
        {
            row.ticked = ticked;
        }
        cx.notify();
    }

    fn toggle_row_open(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(row) = self
            .batch
            .as_mut()
            .and_then(|batch| batch.rows.get_mut(row))
            .filter(|row| row.state == RowState::Found)
        {
            row.open = !row.open;
        }
        cx.notify();
    }

    /// Another candidate of a row becomes its match and is ticked.
    pub(super) fn pick_for_row(&mut self, row: usize, candidate: usize, cx: &mut Context<Self>) {
        let picked = self
            .batch
            .as_ref()
            .and_then(|batch| batch.rows.get(row)?.candidates.get(candidate));
        let Some(cover) = picked.map(|picked| self.cover_of(picked)) else {
            return;
        };
        if let Some(row) = self
            .batch
            .as_mut()
            .and_then(|batch| batch.rows.get_mut(row))
        {
            row.chosen = candidate;
            row.cover = cover;
            row.ticked = true;
            row.open = false;
        }
        self.load_covers(cx);
        cx.notify();
    }

    pub(super) fn set_replace_existing(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(batch) = self.batch.as_mut() {
            batch.replace_existing = on;
        }
        cx.notify();
    }

    /// How many rows Save ticked would write.
    fn ticked_rows(&self) -> usize {
        self.batch.as_ref().map_or(0, |batch| {
            batch
                .rows
                .iter()
                .filter(|row| row.ticked && row.state == RowState::Found)
                .count()
        })
    }

    /// Save ticked: each ticked row's match goes into its file, through the
    /// same safe write as any save (a file that plays waits, as there).
    pub(super) fn save_ticked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = self.batch.as_ref() else {
            return;
        };
        if self.saving || batch.is_busy() {
            return;
        }
        let jobs: Vec<(u64, PathBuf, String, Edit)> = batch
            .rows
            .iter()
            .filter(|row| row.ticked && row.state == RowState::Found)
            .filter_map(|row| {
                let target: &Target = self.targets.iter().find(|t| t.id == row.id)?;
                let edit = Edit {
                    cover: row
                        .cover
                        .change_for(target.cover.as_deref(), batch.replace_existing),
                    ..edit_for(
                        &row.candidates[row.chosen],
                        &target.fields,
                        batch.replace_existing,
                    )
                };
                (edit != Edit::default())
                    .then(|| (row.id, row.path.clone(), target.file_name(), edit))
            })
            .collect();
        if jobs.is_empty() {
            self.leave_table(cx);
            return;
        }
        self.saving = true;
        let writer = self.player.read(cx).write_tags;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    jobs.into_iter()
                        .map(|(id, path, name, edit)| {
                            let result = writer(&path, &edit);
                            (id, path, name, edit, result)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| this.table_saved(results, window, cx));
        })
        .detach();
    }

    fn table_saved(
        &mut self,
        mut results: Vec<Written>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saving = false;
        let player = self.player.read(cx);
        let quit = player.quit_app;
        for (_, path, _, _, result) in &mut results {
            player.wait_if_held(path, result);
        }
        let written: Vec<u64> = results
            .iter()
            .filter(|(_, _, _, _, result)| result.is_ok())
            .map(|(id, ..)| *id)
            .collect();
        let busy: Vec<(u64, PathBuf, Edit)> = results
            .iter()
            .filter(|(_, _, _, _, result)| matches!(result, Err(tags::Error::Busy)))
            .map(|(id, path, _, edit, _)| (*id, path.clone(), edit.clone()))
            .collect();
        let busy_names: Vec<&str> = results
            .iter()
            .filter(|(_, _, _, _, result)| matches!(result, Err(tags::Error::Busy)))
            .map(|(_, _, name, _, _)| name.as_str())
            .collect();
        let failures: Vec<String> = results
            .iter()
            .filter_map(|(_, _, name, _, result)| match result {
                Ok(()) | Err(tags::Error::Busy) => None,
                Err(error) => Some(error.line(name)),
            })
            .collect();
        let waiting = busy_names
            .first()
            .map(|name| format!("{name} is playing: its changes are written when it ends"));
        self.player.update(cx, |player, cx| {
            player.tags_written(&written, cx);
            player.queue_tags(busy);
        });
        self.notice = failures.first().cloned().or(waiting);
        self.batch = None;
        if std::mem::take(&mut self.quit_when_saved) && failures.is_empty() {
            window.remove_window();
            quit(cx);
            return;
        }
        self.reread(window, cx);
    }

    /// The table: the line over it, the switch, a row per track.
    pub(super) fn results_view(
        &self,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let u = move |units: f32| px(units * scale);
        let Some(batch) = &self.batch else {
            return div().into_any_element();
        };
        let view = cx.entity().downgrade();
        let switch = {
            let view = view.clone();
            checkbox("tags-replace-existing")
                .checked(batch.replace_existing)
                .label("Also replace values and covers the tracks already have")
                .on_click(move |on: &bool, _, app| {
                    let on = *on;
                    let _ = view.update(app, |this, cx| this.set_replace_existing(on, cx));
                })
        };
        let rows: Vec<AnyElement> = batch
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| self.table_row(index, row, scale, cx))
            .collect();
        div()
            .id("tags-table")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(u(4.))
            .p(u(10.))
            .child(
                div()
                    .text_size(u(11.))
                    .text_color(hsla(MUTED))
                    .child(batch.status()),
            )
            .child(div().text_size(u(11.)).child(switch))
            .child(
                div()
                    .id("tags-table-rows")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(u(1.))
                    .overflow_y_scroll()
                    .text_size(u(11.))
                    .children(rows),
            )
            .into_any_element()
    }

    fn table_row(
        &self,
        index: usize,
        row: &TableRow,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let u = move |units: f32| px(units * scale);
        let view = cx.entity().downgrade();
        let (found, verdict, color) = match (&row.state, row.candidates.get(row.chosen)) {
            (RowState::Found, Some(candidate)) => (
                found_line(candidate),
                format!(
                    "{}, {}",
                    if candidate.sure { "Sure" } else { "Unsure" },
                    candidate.source.label()
                ),
                MUTED,
            ),
            (RowState::Waiting, _) => (String::new(), "Waiting".to_string(), MUTED),
            (RowState::NothingFound, _) => ("Nothing found".to_string(), String::new(), MUTED),
            (RowState::NothingToAsk, _) => (
                "Nothing to look for: no title or file name".to_string(),
                String::new(),
                MUTED,
            ),
            (RowState::Failed(why), _) => (why.clone(), String::new(), DANGER),
            (RowState::Found, None) => (String::new(), String::new(), MUTED),
        };
        let tick: AnyElement = if row.state == RowState::Found {
            let view = view.clone();
            checkbox(("tags-row-tick", index))
                .checked(row.ticked)
                .on_click(move |on: &bool, _, app| {
                    let on = *on;
                    let _ = view.update(app, |this, cx| this.set_row_ticked(index, on, cx));
                })
                .into_any_element()
        } else {
            div().w(u(18.)).into_any_element()
        };
        let cell = div().flex_none().size(u(COVER_CELL));
        let cover = match &row.cover {
            FoundCover::Ready {
                small: Some(small), ..
            } => cell.child(
                img(small.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
            FoundCover::Wanted(_) => cell.bg(hsla(HOVER)),
            _ => cell,
        };
        let line = div()
            .id(("tags-row", index))
            .flex()
            .items_center()
            .gap(u(8.))
            .px(u(4.))
            .py(u(2.))
            .cursor_pointer()
            .hover(|style| style.bg(hsla(HOVER)))
            .child(div().flex_none().child(tick))
            .child(
                div()
                    .w(u(150.))
                    .flex_none()
                    .truncate()
                    .child(row.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(hsla(color))
                    .child(found),
            )
            .child(cover)
            .child(
                div()
                    .flex_none()
                    .w(u(100.))
                    .text_color(hsla(MUTED))
                    .child(verdict),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_row_open(index, cx)));
        let mut block = div().flex().flex_col().child(line);
        if row.open {
            let others = row.candidates.iter().enumerate().map(|(n, candidate)| {
                let item = div()
                    .id(("tags-row-candidate", index * 100 + n))
                    .pl(u(30.))
                    .py(u(1.))
                    .cursor_pointer()
                    .flex()
                    .gap(u(8.))
                    .child(div().flex_1().min_w_0().child(candidate.label()))
                    .child(
                        div()
                            .flex_none()
                            .text_color(hsla(MUTED))
                            .child(candidate.source.label()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_for_row(index, n, cx)));
                if n == row.chosen {
                    item.bg(hsla(SELECTED))
                } else {
                    item.hover(|style| style.bg(hsla(HOVER)))
                }
            });
            block = block.children(others);
        }
        block.into_any_element()
    }

    /// The buttons at the bottom while the table shows.
    pub(super) fn table_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let busy = self.batch.as_ref().is_some_and(Batch::is_busy);
        let mut buttons = Vec::new();
        if busy {
            buttons.push(
                button("tags-cancel")
                    .label("Cancel")
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_batch(cx)))
                    .into_any_element(),
            );
        }
        let any_failed = self.batch.as_ref().is_some_and(|batch| {
            batch
                .rows
                .iter()
                .any(|row| matches!(row.state, RowState::Failed(_)) || row.cover.is_failed())
        });
        if any_failed && !busy {
            buttons.push(
                button("tags-retry-failed")
                    .label("Search failed rows again")
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.retry_failed(window, cx)))
                    .into_any_element(),
            );
        }
        buttons.push(
            button("tags-back")
                .label("Back")
                .small()
                .on_click(cx.listener(|this, _, _, cx| this.leave_table(cx)))
                .into_any_element(),
        );
        let can_save = !busy && !self.saving && self.ticked_rows() > 0;
        buttons.push(
            button_when(can_save, "tags-save-ticked")
                .label("Save ticked")
                .small()
                .primary()
                .on_click(cx.listener(|this, _, window, cx| this.save_ticked(window, cx)))
                .into_any_element(),
        );
        buttons
    }
}

/// What the table's rows are, for the tests: name, state, matched line,
/// ticked.
#[cfg(test)]
impl TagWindow {
    pub(in crate::ui) fn table_summary(&self) -> Vec<(String, String, bool)> {
        let Some(batch) = &self.batch else {
            return Vec::new();
        };
        batch
            .rows
            .iter()
            .map(|row| {
                let state = match (&row.state, row.candidates.get(row.chosen)) {
                    (RowState::Found, Some(candidate)) => found_line(candidate),
                    (RowState::Waiting, _) => "waiting".to_string(),
                    (RowState::NothingFound, _) => "nothing found".to_string(),
                    (RowState::NothingToAsk, _) => "nothing to ask".to_string(),
                    (RowState::Failed(why), _) => why.clone(),
                    (RowState::Found, None) => String::new(),
                };
                (row.name.clone(), state, row.ticked)
            })
            .collect()
    }

    /// Deliver a run's answers to the table, as its worker would.
    pub(in crate::ui) fn hear(
        &mut self,
        run: &Arc<AtomicBool>,
        answers: Vec<(usize, Outcome)>,
        cx: &mut Context<Self>,
    ) {
        self.table_answers(run, answers, true, cx);
    }

    /// The small pictures the table's rows draw.
    pub(in crate::ui) fn table_pictures(&self) -> Vec<crate::ui::picture::Picture> {
        let rows = self.batch.iter().flat_map(|batch| &batch.rows);
        rows.filter_map(|row| match &row.cover {
            FoundCover::Ready { small, .. } => small.clone(),
            _ => None,
        })
        .collect()
    }

    pub(in crate::ui) fn table_status(&self) -> Option<String> {
        self.batch.as_ref().map(Batch::status)
    }

    pub(in crate::ui) fn table_running(&self) -> bool {
        self.batch.as_ref().is_some_and(Batch::is_busy)
    }

    pub(in crate::ui) fn table_covers(&self) -> Vec<&'static str> {
        let rows = self.batch.iter().flat_map(|batch| &batch.rows);
        rows.map(|row| match row.cover {
            FoundCover::Unasked => "unasked",
            FoundCover::Wanted(_) => "loading",
            FoundCover::Ready { .. } => "ready",
            FoundCover::Missing => "missing",
            FoundCover::Failed { .. } => "failed",
        })
        .collect()
    }

    pub(in crate::ui) fn tick_row(&mut self, row: usize, on: bool, cx: &mut Context<Self>) {
        self.set_row_ticked(row, on, cx);
    }

    pub(in crate::ui) fn pick_row_candidate(
        &mut self,
        row: usize,
        candidate: usize,
        cx: &mut Context<Self>,
    ) {
        self.pick_for_row(row, candidate, cx);
    }

    pub(in crate::ui) fn replace_existing(&mut self, on: bool, cx: &mut Context<Self>) {
        self.set_replace_existing(on, cx);
    }

    pub(in crate::ui) fn retry_failed_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.retry_failed(window, cx);
    }

    /// How each row's chosen candidate was found and whether it is sure.
    pub(in crate::ui) fn table_sources(&self) -> Vec<Option<(&'static str, bool)>> {
        self.batch.as_ref().map_or_else(Vec::new, |batch| {
            batch
                .rows
                .iter()
                .map(|row| {
                    row.candidates
                        .get(row.chosen)
                        .filter(|_| row.state == RowState::Found)
                        .map(|candidate| (candidate.source.label(), candidate.sure))
                })
                .collect()
        })
    }

    pub(in crate::ui) fn in_table(&self) -> bool {
        self.batch.is_some()
    }

    pub(in crate::ui) fn back(&mut self, cx: &mut Context<Self>) {
        self.leave_table(cx);
    }

    pub(in crate::ui) fn save_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_ticked(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Batch, FoundCover, RowState, TableRow, edit_for};
    use crate::lookup::musicbrainz::{Candidate, Release};
    use crate::tags::{Change, Fields};

    fn candidate() -> Candidate {
        Candidate {
            title: "Obijmy".into(),
            artist: "Okean Elzy".into(),
            length: None,
            release: Some(Release {
                title: "Gloria".into(),
                year: Some("2005".into()),
                artist: None,
                track: Some(3),
                tracks: Some(12),
                disc: None,
                genre: None,
                ..Default::default()
            }),
            score: 0.9,
            ..Default::default()
        }
    }

    #[test]
    fn a_ticked_row_fills_empty_fields_and_replaces_only_when_the_switch_is_on() {
        let fields = Fields {
            title: Some("Obijmy".into()),
            artist: Some("Kalyna Drift".into()),
            ..Fields::default()
        };
        let off = edit_for(&candidate(), &fields, false);
        assert_eq!(off.artist, Change::Keep, "a different value stays");
        assert_eq!(off.title, Change::Keep, "the same value is not written");
        assert_eq!(
            off.album,
            Change::Set("Gloria".into()),
            "an empty one is filled"
        );
        assert_eq!(off.year, Change::Set("2005".into()));
        assert_eq!(off.track, Change::Set(3));
        let on = edit_for(&candidate(), &fields, true);
        assert_eq!(
            on.artist,
            Change::Set("Okean Elzy".into()),
            "replaced with the switch on"
        );
        assert_eq!(on.title, Change::Keep, "still the same");
        assert_eq!(on.album, Change::Set("Gloria".into()));
    }

    #[test]
    fn the_line_over_the_table_counts_the_search_and_then_the_finds() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;
        let row = |state: RowState, score: f64| TableRow {
            id: 1,
            path: "D:/a.flac".into(),
            name: "a".into(),
            state,
            candidates: vec![Candidate {
                score,
                sure: score >= 0.85,
                ..candidate()
            }],
            chosen: 0,
            cover: FoundCover::Unasked,
            ticked: false,
            open: false,
            query: None,
        };
        let mut rows: Vec<TableRow> = (0..200).map(|_| row(RowState::Waiting, 0.)).collect();
        let mut batch = Batch {
            rows: Vec::new(),
            todo: 200,
            busy: false,
            done: 11,
            running: true,
            cancel: Arc::new(AtomicBool::new(false)),
            replace_existing: false,
            listening: false,
            note: None,
        };
        batch.rows.append(&mut rows);
        assert_eq!(batch.status(), "Searching 12 of 200...");
        let mut small = Batch {
            rows: vec![
                row(RowState::Found, 0.95),
                row(RowState::Found, 0.5),
                row(RowState::NothingFound, 0.),
            ],
            todo: 3,
            busy: false,
            done: 3,
            running: false,
            cancel: Arc::new(AtomicBool::new(false)),
            replace_existing: false,
            listening: false,
            note: None,
        };
        assert_eq!(small.status(), "Found 2 of 3 tracks, 1 of them sure");
        small.running = true;
        small.done = 0;
        assert_eq!(small.status(), "Searching 1 of 3...");
        small.listening = true;
        assert_eq!(small.status(), "Listening to 1 of 3...");
        small.busy = true;
        assert_eq!(small.status(), "MusicBrainz is busy, trying again...");
        small.running = false;
        small.note = Some(crate::lookup::Note::ByNameOnly);
        assert_eq!(
            small.status(),
            "Found 2 of 3 tracks, 1 of them sure. AcoustID was unreachable, found by name only"
        );
    }
}
