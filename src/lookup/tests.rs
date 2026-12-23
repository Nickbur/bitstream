//! The lookup flow of spec 6.1 (BS44): recognising by sound, searching by
//! name, and what the two make together. No network: stand-ins answer for
//! AcoustID and MusicBrainz.

use super::musicbrainz::{self, Client, Query, Source};
use super::{Found, Hooks, Note, Sound, Stage, TextSearch, acoustid, find, fingerprint};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A recording MusicBrainz knows by id, on two releases.
const RECORDING: &str = r#"{
    "id": "rec-1", "title": "Obijmy", "length": 252000,
    "artist-credit": [{"name": "Okean Elzy"}],
    "releases": [
        {"id": "rel-live", "title": "Live in Kyiv", "date": "2008-06-03", "status": "Official",
         "release-group": {"primary-type": "Album", "secondary-types": ["Live"]}},
        {"id": "rel-studio", "title": "Gloria", "date": "2005-09-20", "status": "Official",
         "release-group": {"primary-type": "Album", "secondary-types": []}}
    ]
}"#;

/// What a text search for the same track answers: the same recording on the
/// studio release again, and one more recording.
const SEARCH: &str = r#"{"recordings": [
    {"id": "rec-1", "title": "Obijmy", "length": 252000,
     "artist-credit": [{"name": "Okean Elzy"}],
     "releases": [{"id": "rel-studio", "title": "Gloria", "date": "2005-09-20", "status": "Official",
                   "release-group": {"primary-type": "Album", "secondary-types": []}}]},
    {"id": "rec-2", "title": "Obijmy", "length": 251000,
     "artist-credit": [{"name": "Okean Elzy"}],
     "releases": [{"id": "rel-single", "title": "Obijmy (single)", "date": "2005-01-01",
                   "status": "Official",
                   "release-group": {"primary-type": "Single", "secondary-types": []}}]}
]}"#;

/// MusicBrainz as a stand-in: counts what it is asked, and can fail.
struct Brainz {
    requests: Mutex<Vec<String>>,
    fail: Option<musicbrainz::Error>,
}

impl Brainz {
    fn new() -> Brainz {
        Brainz {
            requests: Mutex::new(Vec::new()),
            fail: None,
        }
    }

    fn texts(&self) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|url| url.contains("query="))
            .count()
    }

    fn recordings(&self) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|url| url.contains("/recording/"))
            .count()
    }
}

impl Client for Brainz {
    fn get(&self, url: &str) -> Result<String, musicbrainz::Error> {
        self.requests.lock().unwrap().push(url.to_string());
        match &self.fail {
            Some(musicbrainz::Error::Offline(why)) => {
                return Err(musicbrainz::Error::Offline(why.clone()));
            }
            Some(_) => return Err(musicbrainz::Error::Busy(None)),
            None => {}
        }
        if url.contains("/recording/rec-1") {
            Ok(RECORDING.into())
        } else if url.contains("/recording/") {
            Ok(r#"{"id": "other", "title": "Else", "artist-credit": [{"name": "Nobody"}]}"#.into())
        } else {
            Ok(SEARCH.into())
        }
    }
}

/// AcoustID as a stand-in: answers in turn with what it is given.
struct Acoustid(Mutex<Vec<Result<String, acoustid::Error>>>);

impl acoustid::Client for Acoustid {
    fn lookup(&self, _: &fingerprint::Fingerprint) -> Result<String, acoustid::Error> {
        let mut answers = self.0.lock().unwrap();
        if answers.len() > 1 {
            answers.remove(0)
        } else {
            match &answers[0] {
                Ok(body) => Ok(body.clone()),
                Err(acoustid::Error::Offline(why)) => Err(acoustid::Error::Offline(why.clone())),
                Err(acoustid::Error::InvalidKey) => Err(acoustid::Error::InvalidKey),
                Err(_) => Err(acoustid::Error::Busy(None)),
            }
        }
    }
}

fn sound(answers: Vec<Result<String, acoustid::Error>>) -> Sound {
    Sound {
        listen: Arc::new(|_| {
            Ok(fingerprint::Fingerprint {
                encoded: "AQAAfake".into(),
                seconds: 252,
            })
        }),
        client: Arc::new(Acoustid(Mutex::new(answers))),
    }
}

fn recognised(score: f64) -> Result<String, acoustid::Error> {
    Ok(format!(
        r#"{{"status": "ok", "results": [{{"score": {score}, "recordings": [{{"id": "rec-1"}}]}}]}}"#
    ))
}

fn nothing() -> Result<String, acoustid::Error> {
    Ok(r#"{"status": "ok", "results": []}"#.to_string())
}

fn query() -> Query {
    Query {
        artist: Some("Okean Elzy".into()),
        title: "Obijmy".into(),
        length: Some(252.),
    }
}

/// Run a lookup with no waiting, and record the stages it went through.
fn look(
    brainz: &Brainz,
    sound: Option<&Sound>,
    text: TextSearch,
) -> (Result<Found, musicbrainz::Error>, Vec<Stage>) {
    let stages = RefCell::new(Vec::new());
    let result = find(
        Path::new("Track 07.mp3"),
        Some(&query()),
        brainz,
        sound,
        text,
        &Hooks {
            pause: &|_| {},
            busy: &|| {},
            stage: &|stage| stages.borrow_mut().push(stage),
            cancel: &AtomicBool::new(false),
        },
    );
    (result, stages.into_inner())
}

#[test]
fn sound_finds_a_recording_and_its_candidates_come_first_marked_and_sure() {
    let brainz = Brainz::new();
    let heard = sound(vec![recognised(0.97)]);
    let (found, stages) = look(&brainz, Some(&heard), TextSearch::Always);
    let found = found.unwrap();
    assert_eq!(found.note, None);
    assert_eq!(
        stages[0],
        Stage::Listening,
        "the line says it listens first"
    );

    let by_sound: Vec<_> = found
        .candidates
        .iter()
        .take_while(|candidate| candidate.source == Source::Sound)
        .collect();
    assert_eq!(by_sound.len(), 2, "the recording is on two releases");
    assert_eq!(
        by_sound[0].release.as_ref().unwrap().title,
        "Gloria",
        "the studio album before the live one (BS56)"
    );
    assert!(
        by_sound.iter().all(|candidate| candidate.sure),
        "0.97 and 252 s against 252 s is sure"
    );
    assert!(
        found.candidates[by_sound.len()..]
            .iter()
            .all(|candidate| candidate.source == Source::Name),
        "the text search's follow"
    );
}

#[test]
fn a_sound_match_is_sure_only_with_a_high_score_and_a_length_within_two_seconds() {
    let brainz = Brainz::new();
    let low = sound(vec![recognised(0.79)]);
    let (found, _) = look(&brainz, Some(&low), TextSearch::Always);
    let found = found.unwrap();
    assert!(
        found.candidates[0].source == Source::Sound && !found.candidates[0].sure,
        "0.79 is under the line"
    );

    // The same recording, but the track is a minute shorter.
    let short = Sound {
        listen: Arc::new(|_| {
            Ok(fingerprint::Fingerprint {
                encoded: "AQAA".into(),
                seconds: 190,
            })
        }),
        client: Arc::new(Acoustid(Mutex::new(vec![recognised(0.99)]))),
    };
    let (found, _) = look(&Brainz::new(), Some(&short), TextSearch::Always);
    assert!(
        !found.unwrap().candidates[0].sure,
        "a length 62 s off is not sure whatever the score"
    );
}

#[test]
fn a_text_candidate_is_sure_by_the_old_rule() {
    let (found, _) = look(&Brainz::new(), None, TextSearch::Always);
    let found = found.unwrap();
    assert!(found.candidates.iter().all(|c| c.source == Source::Name));
    assert!(
        found.candidates[0].sure,
        "the same title, artist and length"
    );
}

#[test]
fn no_duplicate_of_a_recording_on_a_release() {
    let brainz = Brainz::new();
    let heard = sound(vec![recognised(0.97)]);
    let (found, _) = look(&brainz, Some(&heard), TextSearch::Always);
    let found = found.unwrap();
    let pairs: Vec<_> = found.candidates.iter().filter_map(|c| c.pair()).collect();
    let mut unique = pairs.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(pairs.len(), unique.len(), "{pairs:?}");
    assert_eq!(
        pairs.len(),
        3,
        "two by sound, and the other recording by name"
    );
    let studio = found
        .candidates
        .iter()
        .find(|c| c.pair() == Some(("rec-1", "rel-studio")))
        .unwrap();
    assert_eq!(studio.source, Source::Sound, "the one found by sound stays");
}

#[test]
fn when_sound_finds_nothing_the_text_search_runs() {
    let brainz = Brainz::new();
    let silent = sound(vec![nothing()]);
    let (found, _) = look(&brainz, Some(&silent), TextSearch::IfSoundFoundNothing);
    let found = found.unwrap();
    assert_eq!(brainz.texts(), 1);
    assert_eq!(brainz.recordings(), 0);
    assert!(found.candidates.iter().all(|c| c.source == Source::Name));
    assert_eq!(found.note, None, "nobody knowing the sound is no problem");
}

#[test]
fn a_track_that_cannot_be_listened_to_is_searched_by_name_without_a_word() {
    let deaf = Sound {
        listen: Arc::new(|_| Err(fingerprint::Error::TooShort)),
        client: Arc::new(Acoustid(Mutex::new(vec![nothing()]))),
    };
    let brainz = Brainz::new();
    let (found, _) = look(&brainz, Some(&deaf), TextSearch::IfSoundFoundNothing);
    let found = found.unwrap();
    assert_eq!(found.note, None);
    assert_eq!(brainz.texts(), 1);
    assert!(!found.candidates.is_empty());
}

#[test]
fn text_is_skipped_for_a_row_sound_found_but_not_for_one_track() {
    let heard = || sound(vec![recognised(0.97)]);
    let brainz = Brainz::new();
    let _ = look(&brainz, Some(&heard()), TextSearch::IfSoundFoundNothing);
    assert_eq!(
        brainz.texts(),
        0,
        "a table row found by sound saves the request"
    );
    let brainz = Brainz::new();
    let _ = look(&brainz, Some(&heard()), TextSearch::Always);
    assert_eq!(brainz.texts(), 1, "one track's list has both kinds");
}

#[test]
fn an_unreachable_acoustid_falls_back_to_the_text_search_and_says_so() {
    let brainz = Brainz::new();
    let down = sound(vec![Err(acoustid::Error::Offline("no connection".into()))]);
    let (found, _) = look(&brainz, Some(&down), TextSearch::IfSoundFoundNothing);
    let found = found.unwrap();
    assert_eq!(found.note, Some(Note::ByNameOnly));
    assert_eq!(
        Note::ByNameOnly.text(),
        "AcoustID was unreachable, found by name only"
    );
    assert_eq!(brainz.texts(), 1);
    assert!(!found.candidates.is_empty());
}

#[test]
fn a_busy_acoustid_is_waited_on_before_the_fallback() {
    let brainz = Brainz::new();
    let busy = sound(vec![Err(acoustid::Error::Busy(None))]);
    let waits = Cell::new(0);
    let told = Cell::new(0);
    let result = find(
        Path::new("a.mp3"),
        Some(&query()),
        &brainz,
        Some(&busy),
        TextSearch::IfSoundFoundNothing,
        &Hooks {
            pause: &|_| waits.set(waits.get() + 1),
            busy: &|| told.set(told.get() + 1),
            stage: &|_| {},
            cancel: &AtomicBool::new(false),
        },
    )
    .unwrap();
    assert_eq!(waits.get(), 4, "1, 2, 4 and 8 seconds, like BS55");
    assert_eq!(told.get(), 4);
    assert_eq!(result.note, Some(Note::ByNameOnly));
}

#[test]
fn an_invalid_key_falls_back_to_text_and_says_recognition_is_not_available() {
    let brainz = Brainz::new();
    let refused = sound(vec![Err(acoustid::Error::InvalidKey)]);
    let (found, _) = look(&brainz, Some(&refused), TextSearch::IfSoundFoundNothing);
    let found = found.unwrap();
    assert_eq!(found.note, Some(Note::NoSound));
    assert_eq!(Note::NoSound.text(), "Recognition by sound isn't available");
    assert_eq!(brainz.texts(), 1);
}

#[test]
fn an_invalid_key_from_the_answer_text_is_the_same() {
    let refused = sound(vec![Ok(
        r#"{"status": "error", "error": {"code": 4, "message": "invalid API key"}}"#.to_string(),
    )]);
    let (found, _) = look(&Brainz::new(), Some(&refused), TextSearch::Always);
    assert_eq!(found.unwrap().note, Some(Note::NoSound));
}

#[test]
fn nothing_found_and_a_failed_request_is_an_error() {
    let mut brainz = Brainz::new();
    brainz.fail = Some(musicbrainz::Error::Offline("no connection".into()));
    let heard = sound(vec![recognised(0.97)]);
    let (found, _) = look(&brainz, Some(&heard), TextSearch::Always);
    assert_eq!(
        found,
        Err(musicbrainz::Error::Offline("no connection".into()))
    );
}

#[test]
fn a_failed_text_search_does_not_hide_what_sound_found() {
    struct SoundOnly(Brainz);
    impl Client for SoundOnly {
        fn get(&self, url: &str) -> Result<String, musicbrainz::Error> {
            if url.contains("query=") {
                return Err(musicbrainz::Error::Offline("no connection".into()));
            }
            self.0.get(url)
        }
    }
    let heard = sound(vec![recognised(0.97)]);
    let result = find(
        Path::new("a.mp3"),
        Some(&query()),
        &SoundOnly(Brainz::new()),
        Some(&heard),
        TextSearch::Always,
        &Hooks {
            pause: &|_: Duration| {},
            busy: &|| {},
            stage: &|_| {},
            cancel: &AtomicBool::new(false),
        },
    )
    .unwrap();
    assert_eq!(result.candidates.len(), 2);
    assert!(result.candidates.iter().all(|c| c.source == Source::Sound));
}

#[test]
fn a_track_with_nothing_to_search_by_is_still_recognised_by_sound() {
    let heard = sound(vec![recognised(0.97)]);
    let brainz = Brainz::new();
    let found = find(
        &PathBuf::from("a.mp3"),
        None,
        &brainz,
        Some(&heard),
        TextSearch::Always,
        &Hooks {
            pause: &|_| {},
            busy: &|| {},
            stage: &|_| {},
            cancel: &AtomicBool::new(false),
        },
    )
    .unwrap();
    assert_eq!(found.candidates.len(), 2);
    assert_eq!(brainz.texts(), 0);
}

/// A recording on `count` releases of one album that differ only in the
/// day of their date, so each reads differently.
fn many_releases(count: usize) -> String {
    let releases: Vec<String> = (0..count)
        .map(|n| {
            format!(
                r#"{{"id": "rel-{n}", "title": "Album", "date": "2003-02-0{}", "country": "US",
                    "status": "Official",
                    "release-group": {{"primary-type": "Album", "secondary-types": []}},
                    "media": [{{"format": "CD", "position": 1, "track-count": 12,
                               "track": [{{"number": "5"}}]}}]}}"#,
                n + 1
            )
        })
        .collect();
    format!(
        r#"{{"id": "rec-1", "title": "Obijmy", "length": 252000,
            "artist-credit": [{{"name": "Okean Elzy"}}], "releases": [{}]}}"#,
        releases.join(",")
    )
}

struct Many(String, &'static str);

impl Client for Many {
    fn get(&self, url: &str) -> Result<String, musicbrainz::Error> {
        if url.contains("/recording/") {
            Ok(self.0.clone())
        } else {
            Ok(self.1.to_string())
        }
    }
}

fn look_with(
    client: &dyn Client,
    sound: &Sound,
    text: TextSearch,
) -> Result<Found, musicbrainz::Error> {
    find(
        Path::new("a.mp3"),
        Some(&query()),
        client,
        Some(sound),
        text,
        &Hooks {
            pause: &|_| {},
            busy: &|| {},
            stage: &|_| {},
            cancel: &AtomicBool::new(false),
        },
    )
}

#[test]
fn at_most_four_by_sound_rows_when_by_name_ones_follow() {
    let client = Many(many_releases(8), SEARCH);
    let found = look_with(&client, &sound(vec![recognised(0.97)]), TextSearch::Always).unwrap();
    let by_sound = found
        .candidates
        .iter()
        .filter(|c| c.source == Source::Sound)
        .count();
    let by_name = found
        .candidates
        .iter()
        .filter(|c| c.source == Source::Name)
        .count();
    assert_eq!(by_sound, super::SOUND_ROOM);
    assert!(by_name >= 1, "the by-name rows get room");
    assert!(
        found.candidates[..by_sound]
            .iter()
            .all(|c| c.source == Source::Sound),
        "the order stays: sound first"
    );
}

#[test]
fn no_cap_when_there_are_no_by_name_rows() {
    let client = Many(many_releases(8), r#"{"recordings": []}"#);
    let found = look_with(&client, &sound(vec![recognised(0.97)]), TextSearch::Always).unwrap();
    assert_eq!(found.candidates.len(), 8, "every release stays");
    let table = look_with(
        &Many(many_releases(8), SEARCH),
        &sound(vec![recognised(0.97)]),
        TextSearch::IfSoundFoundNothing,
    )
    .unwrap();
    assert_eq!(table.candidates.len(), 8, "a table row asks no text search");
}

#[test]
fn releases_that_read_the_same_are_one_row() {
    // Four releases with the same date, medium and country: one row.
    let same: Vec<String> = (0..4)
        .map(|n| {
            format!(
                r#"{{"id": "same-{n}", "title": "Album", "date": "2003-02-04", "country": "US",
                    "media": [{{"format": "CD", "track-count": 12, "track": [{{"number": "5"}}]}}]}}"#
            )
        })
        .collect();
    let body = format!(
        r#"{{"id": "rec-1", "title": "Obijmy", "length": 252000,
            "artist-credit": [{{"name": "Okean Elzy"}}], "releases": [{}]}}"#,
        same.join(",")
    );
    let found = look_with(
        &Many(body, r#"{"recordings": []}"#),
        &sound(vec![recognised(0.97)]),
        TextSearch::Always,
    )
    .unwrap();
    assert_eq!(found.candidates.len(), 1);
}

#[test]
fn a_lookup_called_off_listens_to_nothing_and_asks_nothing() {
    let brainz = Brainz::new();
    let mut heard = sound(vec![recognised(0.97)]);
    heard.listen = Arc::new(|_| panic!("the file is not read"));
    let result = find(
        Path::new("a.mp3"),
        Some(&query()),
        &brainz,
        Some(&heard),
        TextSearch::Always,
        &Hooks {
            pause: &|_| {},
            busy: &|| {},
            stage: &|_| {},
            cancel: &AtomicBool::new(true),
        },
    );
    assert_eq!(result, Err(musicbrainz::Error::Cancelled));
    assert_eq!(brainz.texts() + brainz.recordings(), 0);
}

#[test]
fn a_lookup_called_off_while_busy_sends_no_retry() {
    let mut brainz = Brainz::new();
    brainz.fail = Some(musicbrainz::Error::Busy(None));
    let cancel = AtomicBool::new(false);
    let result = find(
        Path::new("a.mp3"),
        Some(&query()),
        &brainz,
        None,
        TextSearch::Always,
        &Hooks {
            pause: &|_| cancel.store(true, Ordering::Release),
            busy: &|| {},
            stage: &|_| {},
            cancel: &cancel,
        },
    );
    assert_eq!(result, Err(musicbrainz::Error::Cancelled));
    assert_eq!(brainz.texts(), 1);
}

#[test]
fn a_wait_ends_soon_after_it_is_called_off() {
    let cancel = AtomicBool::new(false);
    let waited = Cell::new(Duration::ZERO);
    let pause = |step: Duration| {
        waited.set(waited.get() + step);
        cancel.store(waited.get() >= Duration::from_secs(1), Ordering::Release);
    };
    super::cancellable(&cancel, &pause)(Duration::from_secs(30));
    assert_eq!(waited.get(), Duration::from_secs(1));
    cancel.store(false, Ordering::Release);
    waited.set(Duration::ZERO);
    super::cancellable(&cancel, &pause)(Duration::from_millis(250));
    assert_eq!(waited.get(), Duration::from_millis(250), "a whole wait");
}
