//! Reading the tags of the tracks added to the playlist, in the background
//! (spec 6, BS49): rows show at once with the file's name, and the title,
//! artist, length and the rest fill in as this reads them. The rows on
//! screen are read first, then the rest in list order, and what is read goes
//! to the window in batches, not row by row.
//!
//! The scheduling and the batching are pure and tested on their own; the
//! reader itself is a few threads taking jobs from a queue the window
//! reorders when the list scrolls.

use crate::media::TrackMeta;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The tags of one file as `media::read_songs` gives them.
pub type Songs = Vec<(Option<u32>, TrackMeta)>;

/// How often what was read goes to the rows: ten times a second at most, so
/// the list doesn't flicker.
pub const BATCH_EVERY: Duration = Duration::from_millis(100);

/// The rows to read, by position: the unread ones among `visible` first
/// (in the order given), then every other unread row in list order.
/// `unread[i]` says whether row `i` still has to be read.
pub fn schedule(unread: &[bool], visible: &[usize]) -> Vec<usize> {
    let mut order: Vec<usize> = visible
        .iter()
        .copied()
        .filter(|&row| unread.get(row).copied().unwrap_or(false))
        .collect();
    let first = order.len();
    for (row, &wanted) in unread.iter().enumerate() {
        if wanted && !order[..first].contains(&row) {
            order.push(row);
        }
    }
    order
}

/// Lets a batch through at most every [`BATCH_EVERY`].
#[derive(Default)]
pub struct Throttle {
    last: Option<Instant>,
}

impl Throttle {
    /// Whether a batch may go now; if so, the time is taken.
    pub fn due(&mut self, now: Instant) -> bool {
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < BATCH_EVERY)
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// A file to read, for the row with this id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub path: PathBuf,
}

/// One file read.
pub struct Done {
    pub id: u64,
    pub songs: Songs,
}

struct Queue {
    jobs: VecDeque<Job>,
    closed: bool,
}

/// The threads that read, and the queue they take from.
pub struct Reader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    results: Receiver<Done>,
}

/// How many files are read at the same time.
const THREADS: usize = 2;

impl Reader {
    pub fn new() -> Reader {
        Reader::with(crate::media::read_songs)
    }

    /// A reader that reads with `read`: the real one, or a stand-in.
    pub fn with(read: fn(&std::path::Path) -> Songs) -> Reader {
        let queue = Arc::new((
            Mutex::new(Queue {
                jobs: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        let (sender, results) = channel();
        for number in 0..THREADS {
            let queue = queue.clone();
            let sender: Sender<Done> = sender.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("bitstream-tags-{number}"))
                .spawn(move || work(&queue, &sender, read));
            if let Err(e) = spawned {
                log::error!("cannot start a tag reader: {e}");
            }
        }
        Reader { queue, results }
    }

    /// Read these files next, in this order, in place of whatever waited.
    pub fn set_queue(&self, jobs: Vec<Job>) {
        let (lock, wake) = &*self.queue;
        lock.lock().unwrap_or_else(PoisonError::into_inner).jobs = jobs.into();
        wake.notify_all();
    }

    /// Read this one before everything else: a row that starts playing.
    pub fn read_first(&self, job: Job) {
        let (lock, wake) = &*self.queue;
        let mut queue = lock.lock().unwrap_or_else(PoisonError::into_inner);
        queue.jobs.retain(|waiting| waiting.id != job.id);
        queue.jobs.push_front(job);
        wake.notify_all();
    }

    /// What has been read since the last call.
    pub fn take(&self) -> Vec<Done> {
        self.results.try_iter().collect()
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let (lock, wake) = &*self.queue;
        lock.lock().unwrap_or_else(PoisonError::into_inner).closed = true;
        wake.notify_all();
    }
}

fn work(
    queue: &(Mutex<Queue>, Condvar),
    sender: &Sender<Done>,
    read: fn(&std::path::Path) -> Songs,
) {
    let (lock, wake) = queue;
    loop {
        let job = {
            let mut waiting = lock.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if waiting.closed {
                    return;
                }
                if let Some(job) = waiting.jobs.pop_front() {
                    break job;
                }
                waiting = wake.wait(waiting).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let songs = read(&job.path);
        if sender.send(Done { id: job.id, songs }).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_on_screen_are_read_first_then_the_rest_in_list_order() {
        let unread = [true; 10];
        assert_eq!(
            schedule(&unread, &[4, 5, 6]),
            [4, 5, 6, 0, 1, 2, 3, 7, 8, 9]
        );
        // Scrolled to the end: the new view goes first.
        assert_eq!(schedule(&unread, &[8, 9]), [8, 9, 0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn rows_already_read_are_left_out() {
        let unread = [false, true, false, true, true];
        assert_eq!(schedule(&unread, &[0, 1, 2]), [1, 3, 4]);
        assert_eq!(schedule(&[false, false], &[0, 1]), Vec::<usize>::new());
        assert_eq!(schedule(&unread, &[]), [1, 3, 4]);
        assert_eq!(schedule(&unread, &[99]), [1, 3, 4], "past the list's end");
    }

    #[test]
    fn what_is_read_goes_to_the_rows_at_most_every_tenth_of_a_second() {
        let start = Instant::now();
        let mut throttle = Throttle::default();
        assert!(throttle.due(start), "the first goes at once");
        assert!(!throttle.due(start + Duration::from_millis(30)));
        assert!(!throttle.due(start + Duration::from_millis(99)));
        assert!(throttle.due(start + BATCH_EVERY));
        assert!(!throttle.due(start + BATCH_EVERY + Duration::from_millis(50)));
        assert!(throttle.due(start + BATCH_EVERY * 2));
    }

    fn read_by_name(path: &std::path::Path) -> Songs {
        let meta = TrackMeta {
            title: path.file_stem().map(|s| s.to_string_lossy().into_owned()),
            ..TrackMeta::default()
        };
        vec![(None, meta)]
    }

    fn wait_for(reader: &Reader, count: usize) -> Vec<Done> {
        let mut done = Vec::new();
        for _ in 0..200 {
            done.extend(reader.take());
            if done.len() >= count {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        done
    }

    #[test]
    fn the_reader_reads_the_queue_and_a_row_can_jump_it() {
        let reader = Reader::with(read_by_name);
        let job = |id: u64| Job {
            id,
            path: PathBuf::from(format!("D:/Music/track {id}.mp3")),
        };
        reader.set_queue((1..=20).map(job).collect());
        reader.read_first(job(99));
        let done = wait_for(&reader, 21);
        assert_eq!(done.len(), 21);
        let mut ids: Vec<u64> = done.iter().map(|d| d.id).collect();
        ids.sort_unstable();
        assert_eq!(ids.last(), Some(&99));
        let first = done.iter().find(|d| d.id == 5).unwrap();
        assert_eq!(first.songs[0].1.title.as_deref(), Some("track 5"));
    }
}
