//! What a scenario does once the player's window is up: select and queue
//! rows, load a preset, play a row, open file info or Settings, add a path,
//! save the list, or count up a slow add. Everything goes through the
//! player's own commands, so the states are the ones a person would reach.

use super::{Stage, Start, entries, library};
use crate::playlist::Advance;
use crate::playlist::listfile;
use crate::playlist::scan::Progress;
use crate::ui::playlist_ops::Insert;
use crate::ui::{Adding, Player};
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// The slow add: how long it looks for files, and how many tags it reads
/// how often (1195 files take about half a minute).
const FINDING_FOR: Duration = Duration::from_secs(2);
const READING_STEP: Duration = Duration::from_millis(250);
const READ_PER_STEP: usize = 9;

impl Player {
    /// Set the window up as `stage` says.
    pub(crate) fn begin_scenario(
        &mut self,
        stage: &Stage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = &stage.start;
        self.select_for_scenario(start);
        if let Some(preset) = start.preset {
            self.eq.apply_preset(preset, None);
        }
        if let Some(row) = start.play {
            self.start(row, Advance::User);
        }
        if start.file_info {
            self.open_tag_window(window, cx);
        }
        if start.settings {
            self.open_settings(window, cx);
        }
        if let Some((path, replace)) = &start.add {
            let insert = if *replace {
                Insert::Replace
            } else {
                Insert::End
            };
            self.add_paths(vec![path.clone()], insert, cx);
        }
        if let Some(path) = &start.save_to {
            let items = listfile::items(self.playlist.entries());
            if let Err(e) = listfile::save(path, &items) {
                self.save_failed(path, &e, cx);
            }
        }
        if let Some(count) = start.reading {
            self.read_slowly(count, stage.music.clone(), cx);
        }
        cx.notify();
    }

    /// Queue the rows `start` queues, in order, then select its range.
    fn select_for_scenario(&mut self, start: &Start) {
        let view = self.view.clone();
        for &row in &start.queue {
            self.playlist.click(&view, row, false, false);
            self.playlist.toggle_queue();
        }
        self.playlist.select_none();
        if let Some((first, last)) = start.select {
            self.playlist.click(&view, first, false, false);
            self.playlist.click(&view, last, false, true);
        }
    }

    /// An add of `count` files that takes its time, so its progress can be
    /// seen; the made-up files then join the list.
    fn read_slowly(&mut self, count: usize, music: std::path::PathBuf, cx: &mut Context<Self>) {
        let progress = Arc::new(Progress::default());
        self.adding = Some(Adding {
            progress: progress.clone(),
            since: Instant::now(),
        });
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            cx.background_executor().timer(FINDING_FOR).await;
            progress.total.store(count, Ordering::Relaxed);
            while progress.done.load(Ordering::Relaxed) < count {
                cx.background_executor().timer(READING_STEP).await;
                let done = (progress.done.load(Ordering::Relaxed) + READ_PER_STEP).min(count);
                progress.done.store(done, Ordering::Relaxed);
            }
            let rows = entries(&library::library(count), &music);
            let _ = this.update(cx, |this, cx| {
                this.added(rows, Insert::End, (vec![music], true), cx);
            });
        })
        .detach();
    }
}
