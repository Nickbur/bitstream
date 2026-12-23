//! What the playlist section does (spec 6): adding files, folders, streams
//! and playlist files; the commands of its buttons' and rows' menus; the
//! search, address and preset-name rows; the queue; dragging rows; and
//! saving the list between launches.

use super::confirm;
use super::tag_window::Field;
use super::theme::{ACCENT, ACCENT_FG, hsla};
use super::{Adding, Bar, PendingTags, Player};
use crate::playlist::scan::{self, Progress};
use crate::playlist::{
    Added, Advance, CopyText, Deletion, Entry, Location, Playlist, RevealPlan, SortKey, listfile,
    plan_reveal, store,
};
use crate::window_frame::Opening;
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// How long the playlist waits after a change before it is written.
const SAVE_DELAY: Duration = Duration::from_secs(1);
/// How many files `fill_about` reads before it puts what they say into the
/// list.
const ABOUT_AT_ONCE: usize = 100;
/// How often a waiting tag edit is tried on a file in use before it is given
/// up: the pauses double, half a minute in all.
const TAG_TRIES: u32 = 6;

/// `later` goes over `earlier`: what it sets or clears wins.
fn overlay(earlier: &mut crate::tags::Edit, later: &crate::tags::Edit) {
    for field in Field::ALL
        .into_iter()
        .filter(|field| field.is_changed_by(later))
    {
        field.copy_change(later, earlier);
    }
    if later.cover != crate::tags::CoverChange::Keep {
        earlier.cover = later.cover.clone();
    }
}

/// Where added tracks go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Insert {
    /// To the end, the first of them playing at once (BS25).
    EndAndPlay,
    End,
    /// Before the entry at this index: files dropped on a row.
    Before(usize),
    /// In place of the whole list: an opened playlist file (spec 6).
    Replace,
}

/// A command of the playlist's menus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ListCommand {
    AddFiles,
    AddFolder,
    AddUrl,
    RemoveSelected,
    RemoveUnselected,
    RemoveMissing,
    Clear,
    SelectAll,
    SelectNone,
    InvertSelection,
    Sort(SortKey),
    ShuffleList,
    Reverse,
    OpenList,
    SaveList,
    Play,
    Queue,
    FileInfo,
    Copy(CopyText),
    ShowInFiles,
    DeleteFromDisk,
}

/// Run a playlist command.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = bitstream, no_json)]
pub struct ListAction(pub ListCommand);

/// Rows being dragged to a new place in the list: how many, for the label
/// under the pointer.
#[derive(Clone)]
pub(crate) struct DraggedRows {
    pub count: usize,
    pub scale: f32,
}

/// The label that follows the pointer while rows are dragged. GPUI draws it
/// where the row was grabbed, so it moves by `offset` to sit by the pointer.
pub(crate) struct RowsLabel {
    rows: DraggedRows,
    offset: Point<Pixels>,
}

impl RowsLabel {
    pub(crate) fn new(rows: &DraggedRows, offset: Point<Pixels>) -> RowsLabel {
        RowsLabel {
            rows: rows.clone(),
            offset,
        }
    }
}

impl Render for RowsLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let unit = |units: f32| px(units * self.rows.scale);
        let label = if self.rows.count == 1 {
            "1 track".to_string()
        } else {
            format!("{} tracks", self.rows.count)
        };
        div()
            .ml(self.offset.x + unit(12.))
            .mt(self.offset.y + unit(4.))
            .px(unit(6.))
            .py(unit(2.))
            .bg(hsla(ACCENT))
            .text_color(hsla(ACCENT_FG))
            .text_size(unit(11.))
            .child(label)
    }
}

/// The file dialog for audio: every format the player knows, CUE sheets
/// and playlist files.
pub(crate) fn audio_dialog(title: &str) -> rfd::AsyncFileDialog {
    let mut extensions: Vec<&str> = crate::audio::extensions().collect();
    extensions.extend(["cue", "m3u", "m3u8", "pls"]);
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter("Audio, CUE sheets and playlists", &extensions)
        .add_filter("All files", &["*"])
}

/// Why the address row can't take `text`, checked on Enter only: text that
/// is neither an address ("http://...") nor a file or folder on the disk.
/// Empty text just closes the row.
fn address_refusal(text: &str, exists: impl Fn(&Path) -> bool) -> Option<String> {
    match Location::parse(text) {
        Location::File(path) if !text.is_empty() && !exists(&path) => Some(format!(
            "{text}: not an address or a file. Type an address like http://radio.example.com/live"
        )),
        _ => None,
    }
}

/// The Search button's place among the playlist's text buttons
/// (`layout::PL_BUTTONS`): the last, after List (spec 6, BS37).
pub(crate) const SEARCH_BUTTON: usize = 5;

/// What a press on one of the playlist's text buttons does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ButtonPress {
    /// Open the button's menu (`Player::button_menu`).
    Menu(usize),
    /// Open the search row, as J and Ctrl+F do.
    Search,
}

pub(crate) fn button_press(button: usize) -> ButtonPress {
    if button == SEARCH_BUTTON {
        ButtonPress::Search
    } else {
        ButtonPress::Menu(button)
    }
}

/// Whether opening `asked` keeps the text of its field: the same row is
/// open already, so the cursor only goes back into it (spec 6, BS37).
fn keeps_text(open: Option<&Bar>, asked: &Bar) -> bool {
    open == Some(asked)
}

fn item(menu: NativeMenu, label: &str, command: ListCommand, enabled: bool) -> NativeMenu {
    menu.menu_with_disabled(label.to_string(), !enabled, Box::new(ListAction(command)))
}

impl Player {
    /// The menu of the playlist's text button `button` (layout::PL_BUTTONS),
    /// one of those before Search.
    pub(crate) fn button_menu(&self, button: usize) -> NativeMenu {
        use ListCommand::*;
        let any = !self.playlist.is_empty();
        let selected = self.playlist.selected_count() > 0;
        let menu = NativeMenu::new();
        match button {
            0 => {
                let menu = item(menu, "Files...", AddFiles, true);
                let menu = item(menu, "Folder...", AddFolder, true);
                item(menu, "Internet radio address...", AddUrl, true)
            }
            1 => {
                let menu = item(menu, "Selected", RemoveSelected, selected);
                let menu = item(menu, "All but selected", RemoveUnselected, selected);
                let menu = item(menu, "Missing files", RemoveMissing, any);
                item(menu.separator(), "Clear playlist", Clear, any)
            }
            2 => {
                let menu = item(menu, "All", SelectAll, any);
                let menu = item(menu, "None", SelectNone, selected);
                item(menu, "Invert", InvertSelection, any)
            }
            3 => {
                let menu = item(menu, "By title", Sort(SortKey::Title), any);
                let menu = item(menu, "By file name", Sort(SortKey::FileName), any);
                let menu = item(menu, "By path", Sort(SortKey::Path), any);
                let menu = item(menu.separator(), "Shuffle list", ShuffleList, any);
                item(menu, "Reverse list", Reverse, any)
            }
            _ => {
                let menu = item(menu, "Open playlist...", OpenList, true);
                item(menu, "Save playlist...", SaveList, any)
            }
        }
    }

    /// The right-click menu of a row; the row is selected by then.
    fn row_menu(&self, index: usize) -> NativeMenu {
        use ListCommand::*;
        let queued = self
            .playlist
            .get(index)
            .and_then(|entry| self.playlist.queue_number(entry.id()))
            .is_some();
        let menu = item(NativeMenu::new(), "Play", Play, true);
        let menu = menu.menu_with_check("Queue", queued, Box::new(ListAction(Queue)));
        let menu = item(menu, "File info...", FileInfo, true);
        let menu = item(
            menu.separator(),
            "Copy file path",
            Copy(CopyText::Path),
            true,
        );
        let menu = item(menu, "Copy file name", Copy(CopyText::Name), true);
        let menu = item(
            menu,
            crate::reveal::LABEL,
            ShowInFiles,
            self.playlist.has_revealable(),
        );
        let menu = item(
            menu.separator(),
            "Remove from playlist",
            RemoveSelected,
            true,
        );
        // Greyed for CUE tracks and stations (spec 6, BS32).
        let deletable = !self.playlist.deletion().ids.is_empty();
        item(menu, "Delete from disk", DeleteFromDisk, deletable)
    }

    /// Run a command of the playlist's menus.
    pub(crate) fn list_command(
        &mut self,
        command: ListCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use ListCommand::*;
        let view = self.view.clone();
        match command {
            AddFiles => self.pick_files(window, cx),
            AddFolder => self.pick_folder(window, cx),
            AddUrl => self.open_bar(Bar::Url, window, cx),
            RemoveSelected => self.edit_list(cx, |list| {
                list.remove_selected();
            }),
            RemoveUnselected => self.edit_list(cx, |list| {
                list.remove_unselected();
            }),
            RemoveMissing => self.remove_missing(None, cx),
            Clear => self.edit_list(cx, |list| {
                list.clear();
            }),
            SelectAll => self.playlist.select_all(&view),
            SelectNone => self.playlist.select_none(),
            InvertSelection => self.playlist.invert_selection(&view),
            Sort(key) => self.edit_list(cx, |list| list.sort(key)),
            ShuffleList => self.edit_list(cx, |list| {
                list.shuffle_list(&mut |n| fastrand::usize(..n));
            }),
            Reverse => self.edit_list(cx, Playlist::reverse),
            OpenList => self.open_list(window, cx),
            SaveList => self.save_list(window, cx),
            Play => {
                self.hand_pick = true;
                self.play_selected();
                self.hand_pick = false;
            }
            Queue => self.playlist.toggle_queue(),
            FileInfo => self.open_tag_window(window, cx),
            Copy(what) => {
                let text = self.playlist.copy_text(what);
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            ShowInFiles => self.show_in_files(cx),
            DeleteFromDisk => self.confirm_delete(window, cx),
        }
        cx.notify();
    }

    /// Take the tracks whose file is gone out of the list; `told` hears how
    /// many went. The disk is asked off the window's thread: a drive that
    /// sleeps or a network share that is down can take seconds to answer.
    pub(crate) fn remove_missing(&mut self, told: Option<Sender<usize>>, cx: &mut Context<Self>) {
        let every: Vec<PathBuf> = self
            .playlist
            .entries()
            .iter()
            .filter_map(|entry| entry.location.file().map(Path::to_path_buf))
            .collect();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let gone = cx
                .background_spawn(async move {
                    every
                        .into_iter()
                        .filter(|file| !file.exists())
                        .collect::<HashSet<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut removed = 0;
                this.edit_list(cx, |list| {
                    removed = list.remove_missing(|path| !gone.contains(path));
                });
                cx.notify();
                if let Some(told) = told {
                    let _ = told.send(removed);
                }
            });
        })
        .detach();
    }

    /// Show in Explorer: each folder of the selected tracks opens once with
    /// its files selected; tracks whose file and folder are gone are named
    /// (spec 6, Row menu).
    fn show_in_files(&mut self, cx: &mut Context<Self>) {
        let files = self.playlist.selected_files();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let plan = cx
                .background_spawn(async move { plan_reveal(&files, Path::exists) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.open_revealed(&plan);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_revealed(&mut self, plan: &RevealPlan) {
        if !plan.folders.is_empty() {
            (self.reveal)(&plan.folders);
        }
        if let Some(first) = plan.gone.first() {
            let more = plan.gone.len() - 1;
            let mut line = format!("{first}: the file and its folder are gone");
            if more > 0 {
                line.push_str(&format!(" (and {more} more)"));
            }
            self.show_notice(line);
        }
    }

    /// Delete from disk, once the user agrees to the question that names how
    /// many files go (spec 6, BS32). It is asked over the playlist.
    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let deletion = self.playlist.deletion();
        if deletion.ids.is_empty() || self.question.is_some() {
            return;
        }
        self.show_playlist(window, cx);
        let (question, go) = crate::trash::question(deletion.files.len());
        self.question = Some(confirm::ask(
            self.scale(),
            question,
            crate::trash::detail(deletion.files.len()),
            &[go, "Cancel"],
            window,
            cx,
            move |this: &mut Player, answer, _, cx| {
                this.question = None;
                if answer == 0 {
                    this.delete_from_disk(deletion, None, cx);
                }
                cx.notify();
            },
        ));
    }

    /// Move the files to the bin and take their rows out of the list. A
    /// playing track among them stops first: its file is open. A file that is
    /// gone already just leaves the list.
    pub(crate) fn delete_from_disk(
        &mut self,
        deletion: Deletion,
        told: Option<Sender<Result<usize, String>>>,
        cx: &mut Context<Self>,
    ) {
        let playing = self
            .track
            .as_ref()
            .is_some_and(|track| deletion.ids.contains(&track.id));
        if playing {
            self.stop(cx);
            // A stopped track keeps its file open to play again, and Windows
            // doesn't move an open file.
            self.engine.release();
        }
        // A folder a row happens to name is never moved, only the row.
        let files: Vec<PathBuf> = deletion
            .files
            .into_iter()
            .filter(|file| file.is_file())
            .collect();
        self.binning.extend(files.iter().cloned());
        // The same for one opened ahead of its turn.
        let ahead = self.next_sent.clone();
        if !playing {
            self.sync_next();
        }
        let let_go = playing || ahead != self.next_sent;
        let ids = deletion.ids;
        let binned = files.clone();
        let to_bin = self.to_bin;
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (moved, gone) = cx
                .background_spawn(async move {
                    // The engine lets a file go after the fade.
                    if let_go {
                        std::thread::sleep(Duration::from_millis(400));
                    }
                    let moved = to_bin(&files);
                    // A failure part way leaves some of the files moved.
                    let gone: HashSet<PathBuf> = match &moved {
                        Ok(()) => HashSet::new(),
                        Err(_) => files
                            .into_iter()
                            .filter(|file| matches!(file.try_exists(), Ok(false)))
                            .collect(),
                    };
                    (moved, gone)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.binning.retain(|file| !binned.contains(file));
                let outcome = match moved {
                    Ok(()) => {
                        let mut removed = 0;
                        this.edit_list(cx, |list| removed = list.remove_ids(&ids));
                        Ok(removed)
                    }
                    Err(error) => {
                        log::warn!("cannot move files to the bin: {error:#}");
                        let left: Vec<u64> = this
                            .playlist
                            .entries()
                            .iter()
                            .filter(|entry| ids.contains(&entry.id()))
                            .filter(|entry| {
                                entry
                                    .location
                                    .file()
                                    .is_some_and(|file| gone.contains(file))
                            })
                            .map(Entry::id)
                            .collect();
                        if !left.is_empty() {
                            this.edit_list(cx, |list| {
                                list.remove_ids(&left);
                            });
                        }
                        let line = crate::trash::failed(&error, gone.len());
                        this.show_notice(line.clone());
                        cx.notify();
                        Err(line)
                    }
                };
                if let Some(told) = told {
                    let _ = told.send(outcome);
                }
            });
        })
        .detach();
    }

    /// Change the list, then show and save the result.
    pub(crate) fn edit_list(&mut self, cx: &App, edit: impl FnOnce(&mut Playlist)) {
        edit(&mut self.playlist);
        self.refresh_view(cx);
        self.playlist_changed();
    }

    /// The rows shown: all, or the search's matches.
    pub(crate) fn refresh_view(&mut self, cx: &App) {
        let query = match self.bar {
            Some(Bar::Search) => self.search_input.read(cx).value().to_string(),
            _ => String::new(),
        };
        self.view = self.playlist.view(&query);
        self.playlist.keep_selection_in(&self.view);
    }

    pub(crate) fn playlist_changed(&mut self) {
        self.playlist_changed = Some(Instant::now());
    }

    /// Write the playlist a moment after its last change, off the window's
    /// thread.
    pub(crate) fn save_playlist_if_due(&mut self, cx: &mut Context<Self>) {
        if self
            .playlist_changed
            .is_some_and(|changed| changed.elapsed() >= SAVE_DELAY)
        {
            self.save_playlist(cx);
        }
    }

    fn save_playlist(&mut self, cx: &mut Context<Self>) {
        self.playlist_changed = None;
        let json = match store::to_json(self.playlist.entries(), &self.playlist.round()) {
            Ok(json) => json,
            Err(e) => {
                log::warn!("cannot save the playlist: {e:#}");
                return;
            }
        };
        let writer = self.playlist_writer.clone();
        let number = writer.number();
        let path = self.playlist_path.clone();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let written = cx
                .background_spawn(async move { writer.write(number, &path, &json) })
                .await;
            if let Err(e) = written {
                log::warn!("cannot save the playlist: {e:#}");
                // Tried again after the usual delay.
                let _ = this.update(cx, |this, _| this.playlist_changed());
            }
        })
        .detach();
    }

    /// Write the playlist now, as the player quits, unless the newest list is
    /// on the disk already.
    pub(crate) fn save_playlist_now(&mut self) {
        let changed = self.playlist_changed.take().is_some() | self.playlist.take_round_change();
        if !changed && !self.playlist_writer.behind() {
            return;
        }
        let number = self.playlist_writer.number();
        let result =
            store::to_json(self.playlist.entries(), &self.playlist.round()).and_then(|json| {
                self.playlist_writer
                    .write(number, &self.playlist_path, &json)
            });
        if let Err(e) = result {
            log::warn!("cannot save the playlist: {e:#}");
        }
    }

    /// Add what was chosen (spec 6, BS49): the files are found off the
    /// window's thread and their rows appear as they are found, in portions,
    /// with the file's name until the tags are read in the background.
    pub(crate) fn add_paths(
        &mut self,
        paths: Vec<PathBuf>,
        insert: Insert,
        cx: &mut Context<Self>,
    ) {
        self.add_paths_telling(paths, insert, None, false, cx);
    }

    /// The same, and `told` hears what the add came to once it is over
    /// (spec 8.1). A `slow` add, told with `--slow`, puts the tracks in one
    /// by one, so the eye follows them into the list.
    pub(crate) fn add_paths_telling(
        &mut self,
        paths: Vec<PathBuf>,
        insert: Insert,
        told: Option<Sender<AddReport>>,
        slow: bool,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            if let Some(told) = told {
                let _ = told.send(AddReport::default());
            }
            return;
        }
        let progress = Arc::new(Progress::default());
        self.adding = Some(Adding {
            progress,
            since: Instant::now(),
        });
        let chosen = paths.clone();
        let (sender, receiver) = std::sync::mpsc::channel::<Option<Vec<Entry>>>();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            // Asked off the window's thread, as the walk is.
            let one = chosen.clone();
            let folder = cx
                .background_spawn(async move { matches!(one.as_slice(), [path] if path.is_dir()) })
                .await;
            let chosen = (chosen, folder);
            let walker = cx.background_spawn(async move {
                scan::walk(paths, &mut |portion| {
                    let _ = sender.send(Some(portion));
                });
                let _ = sender.send(None);
            });
            let mut job = AddJob::new(insert);
            job.told = told;
            let mut walked = false;
            // Slow: the tracks found so far, and when the next goes in.
            let mut waiting = std::collections::VecDeque::new();
            let mut found = 0;
            let mut next = Instant::now();
            loop {
                let mut portions = Vec::new();
                for message in receiver.try_iter() {
                    match message {
                        Some(portion) if slow => {
                            found += portion.len();
                            waiting.extend(portion);
                        }
                        Some(portion) => portions.push(portion),
                        None => walked = true,
                    }
                }
                if Instant::now() >= next
                    && let Some(entry) = waiting.pop_front()
                {
                    portions.push(vec![entry]);
                    next = Instant::now() + slow_step(found);
                }
                let done = walked && waiting.is_empty();
                if !portions.is_empty() || done {
                    let _ = this.update(cx, |this, cx| {
                        for portion in portions {
                            this.add_portion(portion, &mut job, cx);
                        }
                        if done {
                            this.add_finished(&job, chosen.clone(), cx);
                        }
                    });
                }
                if done {
                    break;
                }
                // A wait on a thread of its own, not a timer: the walk's
                // portions come at the pace of the disk.
                cx.background_spawn(async {
                    std::thread::sleep(Duration::from_millis(10));
                })
                .await;
            }
            walker.await;
        })
        .detach();
    }

    /// The tracks found for what was chosen, all at once (`chosen`: the
    /// paths, and whether the one path is a folder). Nothing found leaves
    /// the list as it was and says why.
    #[cfg(debug_assertions)]
    pub(crate) fn added(
        &mut self,
        entries: Vec<Entry>,
        insert: Insert,
        chosen: (Vec<PathBuf>, bool),
        cx: &mut Context<Self>,
    ) {
        let mut job = AddJob::new(insert);
        if !entries.is_empty() {
            self.add_portion(entries, &mut job, cx);
        }
        self.add_finished(&job, chosen, cx);
    }

    /// A portion of the tracks found: its rows go where the add says, after
    /// the rows of the portions before it (BS49). The track asked to play
    /// plays with the first portion.
    fn add_portion(&mut self, entries: Vec<Entry>, job: &mut AddJob, cx: &mut Context<Self>) {
        let here = job.insert_for_next();
        let play = match here {
            Insert::Replace => {
                self.playlist.replace(entries);
                None
            }
            Insert::EndAndPlay | Insert::End | Insert::Before(_) => {
                let at = match here {
                    Insert::Before(at) => Some(at),
                    _ => None,
                };
                let added = self.playlist.add(entries, at);
                if job.first {
                    job.first_id = added
                        .first
                        .and_then(|index| self.playlist.get(index))
                        .map(Entry::id);
                }
                job.inserted += added.added;
                job.old.extend(
                    added
                        .old
                        .iter()
                        .filter_map(|&index| self.playlist.get(index).map(Entry::id)),
                );
                after_add(here, &added).0
            }
        };
        job.first = false;
        job.any = true;
        self.reader_dirty = true;
        self.show_added(play, &[], cx);
    }

    /// The walk is over: nothing found says why; tracks the list had
    /// already are selected and brought into sight (spec 6, BS32).
    fn add_finished(&mut self, job: &AddJob, chosen: (Vec<PathBuf>, bool), cx: &mut Context<Self>) {
        self.adding = None;
        if let Some(told) = &job.told {
            let _ = told.send(AddReport {
                added: if matches!(job.insert, Insert::Replace) && job.any {
                    self.playlist.len()
                } else if matches!(job.insert, Insert::Replace) {
                    0
                } else {
                    job.inserted
                },
                already: job.old.len(),
                first: job.first_id,
            });
        }
        if !job.any {
            let (paths, folder) = chosen;
            let replacing = matches!(job.insert, Insert::Replace);
            self.show_notice(crate::format::nothing_added(&paths, folder, replacing));
            cx.notify();
            return;
        }
        let selected: Vec<usize> = job
            .old
            .iter()
            .filter_map(|&id| self.playlist.index_of(id))
            .collect();
        if !selected.is_empty() && !matches!(job.insert, Insert::EndAndPlay | Insert::Replace) {
            self.show_added(None, &selected, cx);
        } else {
            cx.notify();
        }
    }

    /// A playlist saved before the player kept genre, year and BPM (spec 8.1):
    /// they are read for its tracks in the background, with nothing said in
    /// the window, and kept with the list. A file that is gone is asked again
    /// at the next start.
    pub(crate) fn fill_about(&mut self, cx: &mut Context<Self>) {
        let files: Vec<(u64, PathBuf)> = self
            .playlist
            .entries()
            .iter()
            .filter(|entry| entry.meta.about.is_none() && !entry.unread)
            .filter(|entry| entry.span.is_none() && entry.song.is_none())
            .filter_map(|entry| Some((entry.id(), entry.location.file()?.to_path_buf())))
            .collect();
        if files.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            for some in files.chunks(ABOUT_AT_ONCE) {
                let some = some.to_vec();
                let read = cx
                    .background_spawn(async move {
                        some.into_iter()
                            .filter_map(|(id, path)| Some((id, crate::media::about(&path)?)))
                            .collect::<Vec<_>>()
                    })
                    .await;
                let kept = this.update(cx, |this, _| {
                    for (id, about) in read {
                        this.playlist.update_meta(id, |meta| {
                            meta.about = Some(about);
                            true
                        });
                    }
                    this.playlist_changed();
                });
                if kept.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Count what is heard of the playing track, and keep the play once it is
    /// one (spec 9, BS61).
    pub(crate) fn keep_plays(&mut self, cx: &mut Context<Self>) {
        let playing =
            self.engine.status() == crate::audio::Status::Playing && self.loading.is_none();
        let length = self.current_duration();
        let Some(listening) = &mut self.listening else {
            return;
        };
        if !listening.hear(playing, length, Instant::now()) {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.plays.add(&listening.key, now);
        let path = self.plays_path.clone();
        match self.plays.to_json() {
            Ok(json) => cx
                .background_spawn(async move {
                    if let Err(e) = crate::config::write_atomic(&path, &json) {
                        log::warn!("cannot save the plays: {e:#}");
                    }
                })
                .detach(),
            Err(e) => log::warn!("cannot save the plays: {e:#}"),
        }
    }

    /// Put what the reader read into the rows, at most ten times a second,
    /// and keep its queue in the order the rows are wanted: those in sight
    /// first (BS49). Called each tick.
    pub(crate) fn drive_reader(&mut self, cx: &mut Context<Self>) {
        for done in self.reader.take() {
            self.read_buffer.push((done.id, done.songs));
        }
        if !self.read_buffer.is_empty() && self.read_throttle.due(Instant::now()) {
            let batch = std::mem::take(&mut self.read_buffer);
            if self.playlist.apply_reads(batch) > 0 {
                self.reads_applied(cx);
            }
        }
        let visible = self.visible_rows();
        if self.reader_dirty || visible != self.reader_view {
            self.reader_dirty = false;
            let order = crate::playlist::reader::schedule(&self.playlist.unread_flags(), &visible);
            self.reader_view = visible;
            self.reader.set_queue(
                order
                    .into_iter()
                    .filter_map(|row| self.playlist.read_job(row))
                    .collect(),
            );
        }
        let unread = self.playlist.unread_count();
        self.read_total = if unread == 0 {
            0
        } else {
            self.read_total.max(unread)
        };
        let reading = (unread > 0).then(|| (self.read_total - unread, self.read_total));
        if reading != self.reading {
            self.reading = reading;
            cx.notify();
        }
    }

    /// Rows were filled in: the current track shows its tags, the list its
    /// rows and lengths, and the list is saved.
    fn reads_applied(&mut self, cx: &mut Context<Self>) {
        if let Some(track) = self.track.as_mut()
            && let Some(entry) = self
                .playlist
                .index_of(track.id)
                .and_then(|index| self.playlist.get(index))
            && !entry.unread
        {
            // A file of several songs that started unread is its first song
            // now: resume and the play count go by the row's key.
            if track.song != entry.song {
                track.song = entry.song;
                if let Some(listening) = &mut self.listening {
                    listening.key = entry.key();
                }
            }
            track.meta.title = entry.meta.title.clone();
            track.meta.artist = entry.meta.artist.clone();
            track.meta.album = entry.meta.album.clone();
            track.meta.track = entry.meta.track;
            track.meta.duration = track.meta.duration.or(entry.meta.duration);
            // What the decoder has not told yet comes from the tags.
            track.meta.kbps = track.meta.kbps.or(entry.meta.kbps);
            track.meta.sample_rate = track.meta.sample_rate.or(entry.meta.sample_rate);
            track.meta.bit_depth = track.meta.bit_depth.or(entry.meta.bit_depth);
            track.meta.channels = track.meta.channels.or(entry.meta.channels);
            track.meta.format = track.meta.format.or(entry.meta.format);
        }
        self.refresh_view(cx);
        self.playlist_changed();
        cx.notify();
    }

    /// After an add: play the track asked for, or select the tracks the list
    /// had already and bring the first into sight (spec 6, BS32).
    fn show_added(&mut self, play: Option<usize>, select: &[usize], cx: &mut Context<Self>) {
        if !select.is_empty() {
            self.playlist.select_only(select);
        }
        self.refresh_view(cx);
        self.playlist_changed();
        if let Some(index) = play {
            self.start(index, Advance::User);
        }
        if let Some(&first) = select.first() {
            self.reveal(first);
        }
        cx.notify();
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = audio_dialog("Add files").set_parent(&*window);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let Some(files) = dialog.pick_files().await else {
                return;
            };
            let paths = files.iter().map(|f| f.path().to_path_buf()).collect();
            let _ = this.update(cx, |this, cx| this.add_paths(paths, Insert::End, cx));
        })
        .detach();
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Add folder")
            .set_parent(&*window);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let Some(folder) = dialog.pick_folder().await else {
                return;
            };
            let paths = vec![folder.path().to_path_buf()];
            let _ = this.update(cx, |this, cx| this.add_paths(paths, Insert::End, cx));
        })
        .detach();
    }

    /// Open a playlist file in place of the list (spec 6).
    fn open_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Open playlist")
            .add_filter("Playlists", &["m3u", "m3u8", "pls"])
            .set_parent(&*window);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let Some(file) = dialog.pick_file().await else {
                return;
            };
            let paths = vec![file.path().to_path_buf()];
            let _ = this.update(cx, |this, cx| this.add_paths(paths, Insert::Replace, cx));
        })
        .detach();
    }

    fn save_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = listfile::items(self.playlist.entries());
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Save playlist")
            .set_file_name("Playlist.m3u8")
            .add_filter("M3U8 playlist", &["m3u8"])
            .add_filter("M3U playlist", &["m3u"])
            .add_filter("PLS playlist", &["pls"])
            .set_parent(&*window);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let Some(file) = dialog.save_file().await else {
                return;
            };
            let path = file.path().to_path_buf();
            let target = path.clone();
            let saved = cx
                .background_spawn(async move { listfile::save(&target, &items) })
                .await;
            if let Err(e) = saved {
                let _ = this.update(cx, |this, cx| this.save_failed(&path, &e, cx));
            }
        })
        .detach();
    }

    /// A playlist file couldn't be written: the title says why and where to
    /// go instead (unslop 5.8).
    pub(crate) fn save_failed(
        &mut self,
        path: &Path,
        error: &anyhow::Error,
        cx: &mut Context<Self>,
    ) {
        log::warn!("{error:#}");
        let kind = error
            .chain()
            .find_map(|cause| cause.downcast_ref::<std::io::Error>())
            .map(std::io::Error::kind);
        let other = error.root_cause().to_string();
        self.show_notice(crate::format::save_failed(path, kind, &other));
        cx.notify();
    }

    /// Play the first selected row in sight, or the first row.
    fn play_selected(&mut self) {
        let row = self
            .view
            .iter()
            .position(|&i| self.playlist.entries()[i].selected)
            .unwrap_or(0);
        if let Some(&index) = self.view.get(row) {
            self.start(index, Advance::User);
        }
    }

    /// Open the File info window for the selected tracks, or for the current
    /// track when none is selected (spec 6.1, Alt+3). One window shows at a
    /// time: an open one with typed changes is brought up instead of being
    /// replaced.
    pub(crate) fn open_tag_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let specs = self.selected_specs();
        self.open_tag_window_for(specs, window, cx);
    }

    /// File info for the playing track, whatever is selected (a double click
    /// on the title glass, BS52).
    pub(crate) fn open_tag_window_for_playing(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let specs: Vec<super::tag_window::Spec> = self
            .playlist
            .current()
            .map(|(_, entry)| super::tag_window::Spec::of(entry))
            .into_iter()
            .collect();
        self.open_tag_window_for(specs, window, cx);
    }

    /// The selected tracks, or the current track when none is selected.
    fn selected_specs(&self) -> Vec<super::tag_window::Spec> {
        let mut specs: Vec<super::tag_window::Spec> = self
            .view
            .iter()
            .map(|&i| &self.playlist.entries()[i])
            .filter(|entry| entry.selected)
            .map(super::tag_window::Spec::of)
            .collect();
        if specs.is_empty()
            && let Some((_, entry)) = self.playlist.current()
        {
            specs.push(super::tag_window::Spec::of(entry));
        }
        specs
    }

    pub(super) fn open_tag_window_for(
        &mut self,
        specs: Vec<super::tag_window::Spec>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if specs.is_empty() {
            return;
        }
        if let Some((handle, view)) = self.tag_window.take()
            && let Some(view) = view.upgrade()
        {
            let open = handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok();
            if open && view.read(cx).is_dirty() {
                self.tag_window = Some((handle, view.downgrade()));
                return;
            }
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        let player = cx.entity();
        let display = window.display(cx).map(|display| display.id());
        let room = super::settings_window::work_area(window, cx);
        let size = super::tag_window::window_size(self.settings.scale, room);
        let opening = Opening::centered(display, size, cx);
        let options = WindowOptions {
            window_bounds: Some(opening.bounds),
            display_id: opening.display,
            titlebar: Some(TitlebarOptions {
                title: Some(format!("{} File info", crate::config::PRODUCT_NAME).into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            app_owns_titlebar_drag: true,
            is_resizable: false,
            ..Default::default()
        };
        let task = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| super::tag_window::TagWindow::new(player, specs, window, cx))
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| match task.await {
            Ok((handle, view)) => {
                let _ = this.update(cx, |this, _| {
                    this.tag_window = Some((handle, view.downgrade()));
                });
            }
            Err(e) => log::error!("cannot open the File info window: {e}"),
        })
        .detach();
    }

    /// Edits of files the player holds open: kept to be written when it lets
    /// them go (spec 6.1, BS45). One waits for each file: a later edit goes
    /// over the earlier one.
    pub(crate) fn queue_tags(&mut self, items: Vec<(u64, PathBuf, crate::tags::Edit)>) {
        for (id, path, edit) in items {
            match self.pending_tags.iter_mut().find(|one| one.path == path) {
                Some(waiting) => {
                    overlay(&mut waiting.edit, &edit);
                    waiting.id = id;
                    waiting.tries = 0;
                    waiting.not_before = None;
                }
                None => self.pending_tags.push(PendingTags {
                    id,
                    path,
                    edit,
                    tries: 0,
                    not_before: None,
                }),
            }
        }
        self.tags_retry_at = None;
    }

    /// Whether the engine has the file open: the track it is on, or the one
    /// it opened ahead.
    fn holds_file(&self, path: &Path) -> bool {
        use crate::audio::Input;
        let current = self
            .track
            .as_ref()
            .is_some_and(|track| track.location.file() == Some(path));
        let next = self.next_sent.as_ref().and_then(Option::as_ref);
        current
            || next.is_some_and(|track| {
                matches!(&track.input, Input::File(file) | Input::Song(file, _) if file == path)
            })
    }

    /// A write refused because the file is in use waits, when it is the
    /// player that uses it.
    pub(crate) fn wait_if_held(&self, path: &Path, result: &mut Result<(), crate::tags::Error>) {
        if matches!(result, Err(crate::tags::Error::InUse)) && self.holds_file(path) {
            *result = Err(crate::tags::Error::Busy);
        }
    }

    /// Write the waiting edits of files that are no longer playing: after a
    /// track change, Stop or the end of the list. A file still in use is
    /// tried again after longer and longer pauses, then given up.
    pub(crate) fn retry_pending_tags(&mut self, cx: &mut Context<Self>) {
        if self.pending_tags.is_empty() {
            return;
        }
        let now = Instant::now();
        if self.tags_retry_at.is_some_and(|at| now < at) {
            return;
        }
        self.tags_retry_at = Some(now + Duration::from_secs(1));
        let stopped = self.engine.status() == crate::audio::Status::Stopped;
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending_tags)
            .into_iter()
            .partition(|one| {
                (stopped || !self.holds_file(&one.path))
                    && one.not_before.is_none_or(|at| at <= now)
            });
        self.pending_tags = waiting;
        // A stopped track keeps its file open to play again: it is let go
        // for the write, and Play opens it afresh.
        if ready.iter().any(|one| self.holds_file(&one.path)) {
            self.engine.release();
        }
        if ready.is_empty() {
            return;
        }
        let writer = self.write_tags;
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let done = cx
                .background_spawn(async move {
                    ready
                        .into_iter()
                        .map(|one| {
                            let result = writer(&one.path, &one.edit);
                            (one, result)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| this.tags_retried(done, cx));
        })
        .detach();
    }

    fn tags_retried(
        &mut self,
        done: Vec<(PendingTags, Result<(), crate::tags::Error>)>,
        cx: &mut Context<Self>,
    ) {
        use crate::tags::Error;
        let mut written = Vec::new();
        for (mut one, result) in done {
            match result {
                Ok(()) => written.push(one.id),
                Err(Error::Busy | Error::InUse) => {
                    // Playing it again is no failed try: the edit waits.
                    let playing = self.engine.status() != crate::audio::Status::Stopped
                        && self.holds_file(&one.path);
                    if !playing {
                        one.tries += 1;
                        if one.tries >= TAG_TRIES {
                            self.tags_not_saved(&one.path, &Error::InUse);
                            continue;
                        }
                        let pause = Duration::from_secs(1 << (one.tries - 1));
                        one.not_before = Some(Instant::now() + pause);
                    }
                    self.wait_again(one);
                }
                Err(error) => self.tags_not_saved(&one.path, &error),
            }
        }
        self.tags_written(&written, cx);
    }

    /// Put an edit back to wait. One that came for the same file while this
    /// one was being written goes over it.
    fn wait_again(&mut self, mut earlier: PendingTags) {
        match self
            .pending_tags
            .iter_mut()
            .find(|one| one.path == earlier.path)
        {
            Some(later) => {
                overlay(&mut earlier.edit, &later.edit);
                later.edit = earlier.edit;
            }
            None => self.pending_tags.push(earlier),
        }
    }

    fn tags_not_saved(&mut self, path: &Path, error: &crate::tags::Error) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let line = error.line(&name);
        log::warn!("{line}");
        self.show_notice(line);
    }

    /// At Quit: the playing track is let go and the waiting edits are
    /// written, trying again for a moment while the engine closes the file.
    pub(crate) fn flush_pending_tags(&mut self) {
        if self.pending_tags.is_empty() {
            return;
        }
        self.engine.stop();
        for _ in 0..8 {
            let writer = self.write_tags;
            self.pending_tags
                .retain(|one| match writer(&one.path, &one.edit) {
                    Err(crate::tags::Error::Busy | crate::tags::Error::InUse) => true,
                    Ok(()) => false,
                    Err(error) => {
                        log::warn!("cannot save the tags of {}: {error}", one.path.display());
                        false
                    }
                });
            if self.pending_tags.is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        log::warn!(
            "{} files kept their old tags: still in use",
            self.pending_tags.len()
        );
    }

    /// The tags of these tracks were written: read them again for the rows,
    /// the title and the card (spec 6.1).
    pub(crate) fn tags_written(&mut self, ids: &[u64], cx: &mut Context<Self>) {
        // The playing track's cover may have changed: read it again (BS53).
        if self
            .track
            .as_ref()
            .is_some_and(|track| ids.contains(&track.id))
        {
            self.title_cover = None;
            self.right_view.update(cx, |_, cx| cx.notify());
        }
        let files: Vec<(u64, PathBuf)> = ids
            .iter()
            .filter_map(|&id| {
                let entry = self.playlist.get(self.playlist.index_of(id)?)?;
                Some((id, entry.location.file()?.to_path_buf()))
            })
            .collect();
        if files.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let fresh = cx
                .background_spawn(async move {
                    files
                        .into_iter()
                        .map(|(id, path)| (id, crate::media::read(&path)))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                for (id, meta) in fresh {
                    this.playlist.update_meta(id, |old| {
                        old.title = meta.title.clone();
                        old.artist = meta.artist.clone();
                        old.album = meta.album.clone();
                        old.track = meta.track;
                        old.about = meta.about.clone();
                        true
                    });
                    if let Some(track) = this.track.as_mut().filter(|track| track.id == id) {
                        track.meta.title = meta.title;
                        track.meta.artist = meta.artist;
                        track.meta.album = meta.album;
                        track.meta.track = meta.track;
                    }
                }
                this.refresh_view(cx);
                this.playlist_changed();
                cx.notify();
            });
        })
        .detach();
    }

    /// Show a typing row and put the cursor in it. A row already open keeps
    /// its text: J, Ctrl+F or the Search button again only bring the cursor
    /// back (spec 6, BS37).
    pub(crate) fn open_bar(&mut self, bar: Bar, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(bar, Bar::Search | Bar::Url) {
            self.show_playlist(window, cx);
        }
        if !self.settings.show_equalizer && matches!(bar, Bar::PresetName(_)) {
            self.toggle_section(true, window, cx);
        }
        let reopened = keeps_text(self.bar.as_ref(), &bar);
        let (input, text) = match &bar {
            Bar::Search => (self.search_input.clone(), String::new()),
            Bar::Url => (self.url_input.clone(), String::new()),
            Bar::PresetName(Some(old)) => (self.name_input.clone(), old.clone()),
            Bar::PresetName(None) => {
                let own = self
                    .eq
                    .active
                    .clone()
                    .filter(|name| !crate::eq::is_built_in(name));
                (self.name_input.clone(), own.unwrap_or_default())
            }
        };
        input.update(cx, |state, cx| {
            if !reopened {
                state.set_value(text, window, cx);
            }
            state.focus(window, cx);
        });
        self.bar = Some(bar);
        self.refresh_view(cx);
        cx.notify();
    }

    /// Esc: close the typing row.
    pub(crate) fn close_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bar.take().is_some() {
            self.refresh_view(cx);
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    /// Enter in the search: play the found track (spec 6, J).
    pub(crate) fn play_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view.is_empty() {
            return;
        }
        self.play_selected();
        self.close_bar(window, cx);
        self.reveal_current();
    }

    /// Enter in the address row: add the stream (or a typed path) to the end.
    /// Text that is neither an address nor a file on the disk is refused
    /// with why, and the row stays for another try.
    pub(crate) fn add_typed_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.url_input.read(cx).value().trim().to_string();
        if let Some(refusal) = address_refusal(&text, |path| path.exists()) {
            self.show_refusal(refusal);
            cx.notify();
            return;
        }
        if !text.is_empty() {
            match Location::parse(&text) {
                Location::Url(url) => {
                    let added = self.playlist.add(vec![scan::stream(url, None)], None);
                    let (play, select) = after_add(Insert::End, &added);
                    self.show_added(play, &select, cx);
                }
                Location::File(path) => self.add_paths(vec![path], Insert::End, cx),
            }
        }
        self.close_bar(window, cx);
    }

    /// Keep the current track in sight in the list: centred, but for a
    /// track picked by hand in the list, which only scrolls enough to show
    /// the row whole (spec 2, BS50).
    pub(crate) fn reveal_current(&mut self) {
        if let Some((index, _)) = self.playlist.current() {
            if self.hand_pick {
                self.reveal_nearest(index);
            } else {
                self.reveal(index);
            }
        }
    }

    /// Scroll the list just enough that the track at `index` shows whole,
    /// below the equalizer and the typing row; nothing moves for a row that
    /// shows already.
    pub(crate) fn reveal_nearest(&mut self, index: usize) {
        if let Some(row) = self.view.iter().position(|&i| i == index) {
            self.list_scroll.scroll_to_item_with_offset(
                row,
                ScrollStrategy::Nearest,
                self.rows_covered(),
            );
        }
    }

    /// Scroll the list so the track at `index` sits in the middle of the
    /// visible part of it, below the equalizer and the typing row that are
    /// drawn over its top (spec 2, BS40, BS43); near the ends of the list as
    /// close to the middle as scrolling goes, and a list shorter than the
    /// view stays put. The rows at the very top of the list stay under the
    /// equalizer while it is open, as the list may not move for it.
    pub(crate) fn reveal(&mut self, index: usize) {
        if let Some(row) = self.view.iter().position(|&i| i == index) {
            self.list_scroll.scroll_to_item_strict_with_offset(
                row,
                ScrollStrategy::Center,
                self.rows_covered(),
            );
        }
    }

    /// How many rows at the top of the list lie under the equalizer or the
    /// typing row drawn over it.
    pub(crate) fn rows_covered(&self) -> usize {
        use crate::ui::layout::{PL_BAR, PL_LIST_TOP, PL_ROW_HEIGHT};
        let bar = matches!(self.bar, Some(Bar::Search | Bar::Url));
        let covered = crate::ui::playlist_covered(&self.settings, bar);
        if covered == 0. {
            return 0;
        }
        let bar_bottom = if bar { PL_BAR.1 + PL_BAR.3 } else { 0. };
        ((covered + bar_bottom - PL_LIST_TOP) / PL_ROW_HEIGHT).ceil() as usize
    }

    /// Q: queue the selected tracks, or take them off the queue.
    pub(crate) fn queue_tracks(&mut self, cx: &mut Context<Self>) {
        self.playlist.toggle_queue();
        cx.notify();
    }

    /// Del: remove the selected tracks from the list (never from the disk).
    pub(crate) fn remove_tracks(&mut self, cx: &mut Context<Self>) {
        if self.playlist.selected_count() > 0 {
            self.edit_list(cx, |list| {
                list.remove_selected();
            });
            cx.notify();
        }
    }

    /// Ctrl+A: select every row in sight.
    pub(crate) fn select_all_tracks(&mut self, cx: &mut Context<Self>) {
        self.playlist.select_all(&self.view.clone());
        cx.notify();
    }

    /// The left button went down on a row. A press on an unselected row, or
    /// with Ctrl or Shift, selects at once, so a drag takes what it should;
    /// a plain press on a selected row waits for the click.
    pub(crate) fn row_pressed(
        &mut self,
        row: usize,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(&index) = self.view.get(row) else {
            return;
        };
        let ctrl = modifiers.secondary(cx);
        if ctrl || modifiers.shift || !self.playlist.entries()[index].selected {
            let view = self.view.clone();
            self.playlist.click(&view, row, ctrl, modifiers.shift);
        }
        cx.notify();
    }

    /// A click on a row: a double click plays it; a plain click leaves it
    /// the only one selected.
    pub(crate) fn row_clicked(&mut self, row: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        let Some(&index) = self.view.get(row) else {
            return;
        };
        if event.click_count() >= 2 {
            self.hand_pick = true;
            self.start(index, Advance::User);
            self.hand_pick = false;
        } else if !event.modifiers().secondary(cx) && !event.modifiers().shift {
            let view = self.view.clone();
            self.playlist.click(&view, row, false, false);
        }
        cx.notify();
    }

    /// A right click on a row: select it unless it is selected, then the
    /// row menu.
    pub(crate) fn row_menu_at(
        &mut self,
        row: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(&index) = self.view.get(row) else {
            return;
        };
        if !self.playlist.entries()[index].selected {
            let view = self.view.clone();
            self.playlist.click(&view, row, false, false);
        }
        self.row_menu(index).show(position, window, cx);
        cx.notify();
    }

    /// Dragged rows let go on row `row` (or below the last one): they move
    /// in front of it.
    pub(crate) fn drop_rows(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        let before = row
            .and_then(|row| self.view.get(row).copied())
            .unwrap_or(self.playlist.len());
        self.edit_list(cx, |list| list.move_selected(before));
        cx.notify();
    }

    /// Files dropped from Explorer or Finder on row `row` go in front of it;
    /// below the rows, to the end.
    pub(crate) fn drop_files(
        &mut self,
        row: Option<usize>,
        paths: &ExternalPaths,
        cx: &mut Context<Self>,
    ) {
        let insert = match row.and_then(|row| self.view.get(row).copied()) {
            Some(index) => Insert::Before(index),
            None => Insert::End,
        };
        self.add_paths(paths.paths().to_vec(), insert, cx);
    }
}

/// An add in progress: where the next portion of tracks goes, and what the
/// add has done so far (BS49).
pub(crate) struct AddJob {
    insert: Insert,
    /// No portion has come yet.
    first: bool,
    /// How many rows the portions before added.
    inserted: usize,
    /// Some portion had tracks.
    any: bool,
    /// The tracks the list had already, to select at the end.
    old: Vec<u64>,
    /// The first track asked for, new or there already.
    first_id: Option<u64>,
    /// Who hears what the add came to.
    told: Option<Sender<AddReport>>,
}

/// How long a slow add waits between two tracks: a second, or less when
/// there are many, so a big folder is in within about ten seconds.
fn slow_step(found: usize) -> Duration {
    let found = u32::try_from(found.max(1)).unwrap_or(u32::MAX);
    (Duration::from_secs(10) / found).clamp(Duration::from_millis(100), Duration::from_secs(1))
}

/// What an add came to (spec 8.1): how many tracks went in (all of the list
/// for an opened playlist file), how many the list had already, and the
/// first track asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AddReport {
    pub added: usize,
    pub already: usize,
    pub first: Option<u64>,
}

impl AddJob {
    pub(crate) fn new(insert: Insert) -> AddJob {
        AddJob {
            insert,
            first: true,
            inserted: 0,
            any: false,
            old: Vec::new(),
            first_id: None,
            told: None,
        }
    }

    /// Where the next portion goes: the first as asked; the later ones after
    /// it. Only the first plays, and an opened playlist file replaces the
    /// list once.
    fn insert_for_next(&self) -> Insert {
        match (self.insert, self.first) {
            (insert, true) => insert,
            (Insert::Before(at), false) => Insert::Before(at + self.inserted),
            (_, false) => Insert::End,
        }
    }
}

/// What an add does once the new tracks are in (spec 6, BS32): one that
/// plays plays the first track asked for, new or already in the list; one
/// that only adds selects the tracks the list had already, to show them.
/// The index to play, and the indices to select.
fn after_add(insert: Insert, added: &Added) -> (Option<usize>, Vec<usize>) {
    match insert {
        Insert::EndAndPlay => (added.first, Vec::new()),
        Insert::End | Insert::Before(_) => (None, added.old.clone()),
        Insert::Replace => (None, Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the window's glob import brings GPUI's own `test`
    // attribute along.
    use super::{
        Bar, ButtonPress, Insert, SEARCH_BUTTON, address_refusal, after_add, button_press,
        keeps_text,
    };
    use crate::playlist::Added;
    use crate::ui::layout::PL_BUTTONS;
    use std::path::Path;

    /// BS37: a sixth text button, Search, after List, opens the search row;
    /// the five before it open their menus.
    #[test]
    fn the_search_button_follows_list_and_opens_the_search_row() {
        let labels: Vec<&str> = PL_BUTTONS.iter().map(|(label, _)| *label).collect();
        assert_eq!(
            labels,
            ["Add", "Remove", "Select", "Sort", "List", "Search"]
        );
        assert_eq!(PL_BUTTONS[SEARCH_BUTTON].0, "Search");
        assert_eq!(button_press(SEARCH_BUTTON), ButtonPress::Search);
        for menu in 0..SEARCH_BUTTON {
            assert_eq!(button_press(menu), ButtonPress::Menu(menu));
        }
    }

    /// BS37: J, Ctrl+F or the button with the search already open put the
    /// cursor back in its field and keep what was typed; another row starts
    /// empty.
    #[test]
    fn an_open_row_keeps_its_text_when_asked_for_again() {
        assert!(keeps_text(Some(&Bar::Search), &Bar::Search));
        assert!(!keeps_text(None, &Bar::Search));
        assert!(!keeps_text(Some(&Bar::Url), &Bar::Search));
        assert!(keeps_text(Some(&Bar::Url), &Bar::Url));
        assert!(!keeps_text(
            Some(&Bar::PresetName(None)),
            &Bar::PresetName(Some("Rock".into()))
        ));
    }

    #[test]
    fn an_add_that_plays_plays_the_first_track_asked_for_and_one_that_adds_shows_the_old() {
        // Open, L, a double click, Play in Bitstream, the command line and a
        // drop on the main section play; Add, Add to Bitstream and a drop on
        // the list only add.
        let some_old = Added {
            added: 2,
            first: Some(4),
            old: vec![4, 9],
        };
        assert_eq!(after_add(Insert::EndAndPlay, &some_old), (Some(4), vec![]));
        assert_eq!(after_add(Insert::End, &some_old), (None, vec![4, 9]));
        assert_eq!(after_add(Insert::Before(2), &some_old), (None, vec![4, 9]));
        let all_new = Added {
            added: 3,
            first: Some(12),
            old: vec![],
        };
        assert_eq!(after_add(Insert::EndAndPlay, &all_new), (Some(12), vec![]));
        assert_eq!(after_add(Insert::End, &all_new), (None, vec![]));
        assert_eq!(after_add(Insert::Replace, &all_new), (None, vec![]));
    }

    #[test]
    fn the_address_row_takes_addresses_and_files_and_refuses_the_rest() {
        let nothing_there = |_: &Path| false;
        assert_eq!(
            address_refusal("http://radio.example.com:8000/night-jazz", nothing_there),
            None
        );
        assert_eq!(
            address_refusal("", nothing_there),
            None,
            "Enter on nothing closes it"
        );
        assert_eq!(
            address_refusal("night jazz", nothing_there).as_deref(),
            Some(
                "night jazz: not an address or a file. Type an address like http://radio.example.com/live"
            )
        );
        assert_eq!(
            address_refusal("D:/Music/a.mp3", |_| true),
            None,
            "a typed path"
        );
    }
}
