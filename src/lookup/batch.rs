//! Looking up many tracks in a row (spec 6.1, BS45): each track is searched
//! on its own, one request after another at the pace MusicBrainz allows, and
//! each answer goes to the window as it comes, so the table fills up and a
//! Cancel keeps what was found.

use super::musicbrainz::{self, Candidate, Client, Query};
use super::{Hooks, Note, Sound, Stage, TextSearch, find};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How many candidates a row keeps.
pub const CANDIDATES: usize = 6;

/// One track to look up.
#[derive(Clone, Debug)]
pub struct Job {
    pub path: PathBuf,
    /// What the track is searched by by name; none when it says nothing to
    /// look for.
    pub query: Option<Query>,
}

/// What the search for one track came to.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// The candidates, the best first.
    Found(Vec<Candidate>),
    NothingFound,
    /// The track says nothing to look for: no title and no file name.
    NothingToAsk,
    /// MusicBrainz is busy and the search is waiting to try again: not the
    /// end of this track's search.
    Busy,
    /// The track's sound is being fingerprinted: not the end either.
    Listening,
    /// The requests for the track go out.
    Searching,
    /// Recognising by sound has a problem the table says once.
    Noted(Note),
    /// The request failed: why, in words for the table.
    Failed(String),
}

/// How many requests after a busy answer keep the slower pace.
pub const SLOW_FOR: usize = 10;

/// Look up each job in turn. A track found by its sound is not searched by
/// name too, to save requests (BS44). `pace` is called before every request
/// with the least gap since the one before (it waits for the rate limit;
/// after a busy answer the gap grows for the next [`SLOW_FOR`] requests);
/// `pause` waits when a service is busy; `emit` gets each answer as it
/// comes. A set `cancel` stops before the next request.
pub fn run(
    jobs: &[Job],
    client: &dyn Client,
    sound: Option<&Sound>,
    cancel: &AtomicBool,
    pace: &dyn Fn(Duration),
    pause: &dyn Fn(Duration),
    emit: &mut dyn FnMut(usize, Outcome),
) {
    let slow_left = Cell::new(0usize);
    let emit = RefCell::new(emit);
    for (index, job) in jobs.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        if job.query.is_none() && sound.is_none() {
            (emit.borrow_mut())(index, Outcome::NothingToAsk);
            continue;
        }
        let gap = if slow_left.get() > 0 {
            slow_left.set(slow_left.get() - 1);
            musicbrainz::SLOW_GAP
        } else {
            musicbrainz::GAP
        };
        pace(gap);
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let busy = || {
            slow_left.set(SLOW_FOR);
            (emit.borrow_mut())(index, Outcome::Busy);
        };
        let stage = |stage: Stage| {
            let outcome = match stage {
                Stage::Listening => Outcome::Listening,
                Stage::Searching => Outcome::Searching,
            };
            (emit.borrow_mut())(index, outcome);
        };
        let hooks = Hooks {
            pause,
            busy: &busy,
            stage: &stage,
            cancel,
        };
        let found = find(
            &job.path,
            job.query.as_ref(),
            client,
            sound,
            TextSearch::IfSoundFoundNothing,
            &hooks,
        );
        let outcome = match found {
            Ok(found) => {
                if let Some(note) = found.note {
                    (emit.borrow_mut())(index, Outcome::Noted(note));
                }
                let mut candidates = found.candidates;
                if candidates.is_empty() {
                    Outcome::NothingFound
                } else {
                    candidates.truncate(CANDIDATES);
                    Outcome::Found(candidates)
                }
            }
            // Called off on the way: the row stays as not searched.
            Err(musicbrainz::Error::Cancelled) => return,
            Err(error) => Outcome::Failed(error.to_string()),
        };
        (emit.borrow_mut())(index, outcome);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lookup::{acoustid, fingerprint};
    use std::cell::Cell;
    use std::sync::{Arc, Mutex};

    /// Answers by the title in the query, and a recording by its id.
    struct ByTitle(Mutex<Vec<String>>);

    impl Client for ByTitle {
        fn get(&self, url: &str) -> Result<String, musicbrainz::Error> {
            self.0.lock().unwrap().push(url.to_string());
            if url.contains("/recording/") {
                return Ok(RECORDING.into());
            }
            let query = reqwest::Url::parse(url)
                .unwrap()
                .query_pairs()
                .find(|(key, _)| key == "query")
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default();
            if query.contains("Gone") {
                return Err(musicbrainz::Error::Offline("no connection".into()));
            }
            if query.contains("Nowhere") {
                return Ok(r#"{"recordings": []}"#.into());
            }
            Ok(
                r#"{"recordings": [{"title": "Found", "artist-credit": [{"name": "Somebody"}]}]}"#
                    .into(),
            )
        }
    }

    impl ByTitle {
        fn requests(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    const RECORDING: &str = r#"{"id": "rec-1", "title": "Heard", "length": 200000,
        "artist-credit": [{"name": "Singer"}],
        "releases": [{"id": "rel-1", "title": "First", "date": "2001"}]}"#;

    fn job(title: &str) -> Job {
        Job {
            path: PathBuf::from(format!("{title}.mp3")),
            query: Some(Query {
                artist: None,
                title: title.into(),
                length: None,
            }),
        }
    }

    fn bare() -> Job {
        Job {
            path: PathBuf::from("bare.mp3"),
            query: None,
        }
    }

    /// The answers of a run, without the progress messages.
    fn answers(seen: Vec<(usize, Outcome)>) -> Vec<(usize, Outcome)> {
        seen.into_iter()
            .filter(|(_, outcome)| !matches!(outcome, Outcome::Searching | Outcome::Listening))
            .collect()
    }

    #[test]
    fn each_track_is_asked_for_in_turn_with_the_rate_limit_before_every_request() {
        let client = ByTitle(Mutex::new(Vec::new()));
        let paced = Cell::new(0);
        let mut seen = Vec::new();
        run(
            &[job("One"), bare(), job("Nowhere"), job("Gone")],
            &client,
            None,
            &AtomicBool::new(false),
            &|_| paced.set(paced.get() + 1),
            &|_| {},
            &mut |index, outcome| seen.push((index, outcome)),
        );
        let seen = answers(seen);
        assert_eq!(
            paced.get(),
            3,
            "one wait per request, none for a track with nothing to ask"
        );
        assert_eq!(client.requests().len(), 3);
        assert!(matches!(&seen[0], (0, Outcome::Found(found)) if found[0].title == "Found"));
        assert_eq!(seen[1], (1, Outcome::NothingToAsk));
        assert_eq!(seen[2], (2, Outcome::NothingFound));
        assert_eq!(
            seen[3],
            (
                3,
                Outcome::Failed("Couldn't reach MusicBrainz: no connection".into())
            )
        );
    }

    #[test]
    fn cancel_stops_before_the_next_request_and_keeps_what_was_found() {
        let client = ByTitle(Mutex::new(Vec::new()));
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        run(
            &[job("One"), job("Two"), job("Three"), job("Four")],
            &client,
            None,
            &cancel,
            &|_| {},
            &|_| {},
            &mut |index, outcome| {
                // Pressed as the second track's answer comes in.
                if index == 1 && !matches!(outcome, Outcome::Searching) {
                    cancel.store(true, Ordering::Release);
                }
                seen.push((index, outcome));
            },
        );
        assert_eq!(
            answers(seen).len(),
            2,
            "the third and fourth were not asked"
        );
        assert_eq!(client.requests().len(), 2);
    }

    /// Busy for the first request, then fine.
    struct BusyOnce(std::sync::atomic::AtomicBool);

    impl Client for BusyOnce {
        fn get(&self, _: &str) -> Result<String, musicbrainz::Error> {
            if self.0.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return Err(musicbrainz::Error::Busy(None));
            }
            Ok(r#"{"recordings": []}"#.into())
        }
    }

    #[test]
    fn cancel_while_a_service_is_busy_asks_no_more_and_says_nothing_of_the_row() {
        let client = BusyOnce(std::sync::atomic::AtomicBool::new(true));
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        run(
            &[job("One"), job("Two")],
            &client,
            None,
            &cancel,
            &|_| {},
            &|_| cancel.store(true, Ordering::Release),
            &mut |index, outcome| seen.push((index, outcome)),
        );
        assert_eq!(
            answers(seen),
            [(0, Outcome::Busy)],
            "no retry went out and the row was left as it was"
        );
    }

    #[test]
    fn a_busy_answer_slows_the_pace_for_the_next_ten_requests() {
        let client = BusyOnce(std::sync::atomic::AtomicBool::new(true));
        let gaps = std::cell::RefCell::new(Vec::new());
        let mut seen = Vec::new();
        let jobs: Vec<Job> = (0..13).map(|n| job(&format!("T{n}"))).collect();
        run(
            &jobs,
            &client,
            None,
            &AtomicBool::new(false),
            &|gap| gaps.borrow_mut().push(gap),
            &|_| {},
            &mut |index, outcome| seen.push((index, outcome)),
        );
        let gaps = gaps.into_inner();
        assert_eq!(
            gaps[0],
            musicbrainz::GAP,
            "the first request was before the busy answer"
        );
        assert!(
            gaps[1..=SLOW_FOR]
                .iter()
                .all(|&gap| gap == musicbrainz::SLOW_GAP)
        );
        assert!(
            gaps[SLOW_FOR + 1..]
                .iter()
                .all(|&gap| gap == musicbrainz::GAP),
            "then back"
        );
        let seen = answers(seen);
        assert_eq!(seen[0], (0, Outcome::Busy), "the table is told it waits");
        assert_eq!(
            seen[1],
            (0, Outcome::NothingFound),
            "and then the answer comes"
        );
    }

    /// A stand-in for AcoustID that answers with one recording, and a
    /// listener that hears every file, but not the one named "mute".
    fn heard() -> Sound {
        struct Knows;
        impl acoustid::Client for Knows {
            fn lookup(&self, _: &fingerprint::Fingerprint) -> Result<String, acoustid::Error> {
                Ok(r#"{"status": "ok", "results": [{"score": 0.95, "recordings": [{"id": "rec-1"}]}]}"#.into())
            }
        }
        Sound {
            listen: Arc::new(|path| {
                if path.to_string_lossy().contains("mute") {
                    return Err(fingerprint::Error::TooShort);
                }
                Ok(fingerprint::Fingerprint {
                    encoded: "AQAA".into(),
                    seconds: 200,
                })
            }),
            client: Arc::new(Knows),
        }
    }

    #[test]
    fn a_row_found_by_sound_makes_no_text_request() {
        let client = ByTitle(Mutex::new(Vec::new()));
        let sound = heard();
        let mut seen = Vec::new();
        run(
            &[job("Anything")],
            &client,
            Some(&sound),
            &AtomicBool::new(false),
            &|_| {},
            &|_| {},
            &mut |index, outcome| seen.push((index, outcome)),
        );
        let requests = client.requests();
        assert_eq!(requests.len(), 1, "only the recording was fetched");
        assert!(requests[0].contains("/recording/rec-1"));
        let seen = answers(seen);
        let (_, Outcome::Found(found)) = &seen[0] else {
            panic!("{seen:?}");
        };
        assert_eq!(found[0].title, "Heard");
        assert_eq!(found[0].source, musicbrainz::Source::Sound);
        assert!(found[0].sure, "0.95 and a length within two seconds");
    }

    #[test]
    fn a_row_sound_cannot_hear_is_searched_by_name() {
        let client = ByTitle(Mutex::new(Vec::new()));
        let sound = heard();
        let mut seen = Vec::new();
        run(
            &[job("mute")],
            &client,
            Some(&sound),
            &AtomicBool::new(false),
            &|_| {},
            &|_| {},
            &mut |index, outcome| seen.push((index, outcome)),
        );
        assert_eq!(client.requests().len(), 1);
        assert!(client.requests()[0].contains("query="), "the text search");
        assert!(
            matches!(&answers(seen)[0], (0, Outcome::Found(found)) if found[0].title == "Found")
        );
    }

    #[test]
    fn a_row_with_no_title_is_still_listened_to() {
        let client = ByTitle(Mutex::new(Vec::new()));
        let sound = heard();
        let mut seen = Vec::new();
        run(
            &[bare()],
            &client,
            Some(&sound),
            &AtomicBool::new(false),
            &|_| {},
            &|_| {},
            &mut |index, outcome| seen.push((index, outcome)),
        );
        assert!(
            matches!(&answers(seen)[0], (0, Outcome::Found(found)) if found[0].title == "Heard")
        );
    }

    #[test]
    fn the_table_is_told_when_each_track_is_listened_to() {
        let client = ByTitle(Mutex::new(Vec::new()));
        let sound = heard();
        let mut seen = Vec::new();
        run(
            &[job("One")],
            &client,
            Some(&sound),
            &AtomicBool::new(false),
            &|_| {},
            &|_| {},
            &mut |index, outcome| seen.push((index, outcome)),
        );
        assert_eq!(seen[0], (0, Outcome::Listening));
        assert_eq!(seen[1], (0, Outcome::Searching));
    }
}
