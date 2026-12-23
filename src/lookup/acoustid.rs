//! A small AcoustID client (spec 6.1, BS44): the fingerprint of a track and
//! its length go to AcoustID, which answers with the MusicBrainz recordings
//! that sound like it and how sure it is of each. Nothing else leaves the
//! computer: no file name, no tags, no path.
//!
//! AcoustID allows three requests a second. The network sits behind
//! [`Client`], so tests never touch it.

use super::fingerprint::Fingerprint;
use super::{http, musicbrainz};
use serde::Deserialize;
use std::fmt;
use std::time::Duration;

const ENDPOINT: &str = "https://api.acoustid.org/v2/lookup";
/// The client key AcoustID registered for Bitstream. A client key isn't a
/// secret: open-source players ship theirs, and it only tells AcoustID
/// which program asks.
pub const CLIENT_KEY: &str = "pDmfvKoM3F";
/// The least time between two requests: three a second is the limit.
pub const GAP: Duration = Duration::from_millis(340);
/// One pace for every window and outside command of the program.
static PACE: musicbrainz::Throttle = musicbrainz::Throttle::new(GAP);
/// A match below this is not worth a look.
pub const MIN_SCORE: f64 = 0.5;
/// A match at or above this, with a length within two seconds, is sure.
pub const SURE_SCORE: f64 = 0.8;
/// How many recordings are fetched for one track.
pub const MAX_RECORDINGS: usize = 3;

#[derive(Debug, PartialEq)]
pub enum Error {
    /// AcoustID is busy or the rate limit is reached: how long it asks to
    /// wait.
    Busy(Option<Duration>),
    /// The request didn't get through.
    Offline(String),
    /// AcoustID doesn't accept the client key.
    InvalidKey,
    /// The answer isn't what AcoustID sends.
    Unreadable(String),
    /// The lookup was called off before the request.
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Busy(_) => f.write_str("Couldn't reach AcoustID: it is busy"),
            Error::Offline(why) => write!(f, "Couldn't reach AcoustID: {why}"),
            Error::InvalidKey => f.write_str("AcoustID doesn't accept Bitstream's client key"),
            Error::Cancelled => f.write_str("The search was stopped"),
            Error::Unreadable(why) => {
                write!(f, "AcoustID sent an answer Bitstream can't read: {why}")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<http::Trouble> for Error {
    fn from(trouble: http::Trouble) -> Error {
        match trouble {
            http::Trouble::Broken(why) => Error::Offline(why),
            too_long @ http::Trouble::TooLong(_) => Error::Unreadable(too_long.to_string()),
        }
    }
}

/// Asks AcoustID: the network, or a stand-in in a test.
pub trait Client: Send + Sync {
    /// The answer's text for this fingerprint.
    fn lookup(&self, fingerprint: &Fingerprint) -> Result<String, Error>;
}

/// A recording AcoustID thinks the sound is, and how sure it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    /// The MusicBrainz id.
    pub id: String,
    pub score: f64,
}

#[derive(Deserialize)]
struct Answer {
    status: String,
    #[serde(default)]
    results: Vec<RawResult>,
    error: Option<RawError>,
}

#[derive(Deserialize)]
struct RawError {
    code: i64,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct RawResult {
    #[serde(default)]
    score: f64,
    #[serde(default)]
    recordings: Vec<RawRecording>,
}

#[derive(Deserialize)]
struct RawRecording {
    id: String,
}

/// The recordings in an answer worth fetching: scoring at least
/// [`MIN_SCORE`], the best first, each once, at most [`MAX_RECORDINGS`].
pub fn parse(body: &str) -> Result<Vec<Recording>, Error> {
    let answer: Answer =
        serde_json::from_str(body).map_err(|e| Error::Unreadable(e.to_string()))?;
    if answer.status != "ok" {
        let error = answer.error.unwrap_or(RawError {
            code: 0,
            message: answer.status,
        });
        return Err(match error.code {
            // Invalid API key, invalid user API key.
            4 | 6 => Error::InvalidKey,
            // Internal error, service unavailable, too many requests.
            5 | 13 | 14 => Error::Busy(None),
            _ => Error::Unreadable(format!("error {}: {}", error.code, error.message)),
        });
    }
    let mut found: Vec<Recording> = answer
        .results
        .into_iter()
        .filter(|result| result.score >= MIN_SCORE)
        .flat_map(|result| {
            result
                .recordings
                .into_iter()
                .map(move |recording| Recording {
                    id: recording.id,
                    score: result.score,
                })
        })
        .collect();
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut seen = Vec::new();
    found.retain(|recording| {
        let new = !seen.contains(&recording.id);
        seen.push(recording.id.clone());
        new
    });
    found.truncate(MAX_RECORDINGS);
    Ok(found)
}

/// Ask AcoustID what the track is and give its recordings, the best first.
pub fn recognise(client: &dyn Client, fingerprint: &Fingerprint) -> Result<Vec<Recording>, Error> {
    parse(&client.lookup(fingerprint)?)
}

/// [`recognise`], trying again when AcoustID is busy, on the same schedule
/// as MusicBrainz (BS55): `busy` is called before each wait, `pause` does the
/// waiting. Other errors end it at once.
pub fn recognise_patiently(
    client: &dyn Client,
    fingerprint: &Fingerprint,
    pause: &dyn Fn(Duration),
    busy: &dyn Fn(),
) -> Result<Vec<Recording>, Error> {
    let mut attempt = 0;
    loop {
        match recognise(client, fingerprint) {
            Err(Error::Busy(asked)) => match musicbrainz::retry_delay(attempt, asked) {
                Some(delay) => {
                    busy();
                    pause(delay);
                    attempt += 1;
                }
                None => return Err(Error::Busy(asked)),
            },
            other => return other,
        }
    }
}

/// AcoustID over HTTPS: the client MusicBrainz uses (`reqwest`), a POST so a
/// long fingerprint fits.
pub struct Http {
    client: reqwest::blocking::Client,
    endpoint: String,
}

impl Http {
    pub fn new() -> Result<Http, Error> {
        Http::at(ENDPOINT)
    }

    fn at(endpoint: &str) -> Result<Http, Error> {
        let client =
            http::client(Duration::from_secs(20)).map_err(|e| Error::Offline(e.to_string()))?;
        Ok(Http {
            client,
            endpoint: endpoint.to_string(),
        })
    }
}

impl Client for Http {
    fn lookup(&self, fingerprint: &Fingerprint) -> Result<String, Error> {
        PACE.wait();
        let seconds = fingerprint.seconds.to_string();
        let response = self
            .client
            .post(&self.endpoint)
            .form(&[
                ("client", CLIENT_KEY),
                ("meta", "recordingids"),
                ("duration", seconds.as_str()),
                ("fingerprint", fingerprint.encoded.as_str()),
            ])
            .send()
            .map_err(|e| Error::Offline(http::describe(&e)))?;
        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS
            || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
        {
            return Err(Error::Busy(http::retry_after(&response)));
        }
        // AcoustID sends its errors as JSON with a 4xx status: the body says
        // which, so it is read whatever the status.
        let body = http::text(response, http::MOST_TEXT)?;
        if !status.is_success() && !body.trim_start().starts_with('{') {
            return Err(Error::Offline(format!("it answered {status}")));
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    const ANSWER: &str = r#"{
        "status": "ok",
        "results": [
            {"id": "9ff43b6a-4f16-427c-93c2-92307ca505e0", "score": 0.97,
             "recordings": [
                {"id": "cd2e7c47-1c30-4e3c-a6a9-8a5d3f0c1b11"},
                {"id": "11111111-2222-3333-4444-555555555555"}
             ]},
            {"id": "aaaaaaaa-0000-0000-0000-000000000001", "score": 0.62,
             "recordings": [{"id": "cd2e7c47-1c30-4e3c-a6a9-8a5d3f0c1b11"},
                            {"id": "22222222-2222-3333-4444-555555555555"}]},
            {"id": "aaaaaaaa-0000-0000-0000-000000000002", "score": 0.31,
             "recordings": [{"id": "33333333-2222-3333-4444-555555555555"}]},
            {"id": "aaaaaaaa-0000-0000-0000-000000000003", "score": 0.9}
        ]
    }"#;

    #[test]
    fn an_answer_gives_the_recordings_worth_a_look_best_first_each_once() {
        let found = parse(ANSWER).unwrap();
        let ids: Vec<&str> = found.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "cd2e7c47-1c30-4e3c-a6a9-8a5d3f0c1b11",
                "11111111-2222-3333-4444-555555555555",
                "22222222-2222-3333-4444-555555555555",
            ],
            "the 0.31 result is below the least score, the one with no recordings gives none, \
             and a recording seen twice keeps its best score"
        );
        assert_eq!(found[0].score, 0.97);
        assert_eq!(found[2].score, 0.62);
    }

    #[test]
    fn at_most_three_recordings_are_kept() {
        let results: Vec<String> = (0..6)
            .map(|n| format!(r#"{{"score": 0.9, "recordings": [{{"id": "id-{n}"}}]}}"#))
            .collect();
        let body = format!(r#"{{"status": "ok", "results": [{}]}}"#, results.join(","));
        assert_eq!(parse(&body).unwrap().len(), MAX_RECORDINGS);
    }

    #[test]
    fn an_answer_with_no_results_is_empty() {
        assert_eq!(parse(r#"{"status": "ok", "results": []}"#), Ok(Vec::new()));
        assert_eq!(parse(r#"{"status": "ok"}"#), Ok(Vec::new()));
    }

    #[test]
    fn an_error_answer_says_what_is_wrong() {
        let error = |code: i64| {
            parse(&format!(
                r#"{{"status": "error", "error": {{"code": {code}, "message": "words"}}}}"#
            ))
        };
        assert_eq!(error(4), Err(Error::InvalidKey));
        assert_eq!(error(14), Err(Error::Busy(None)), "too many requests");
        assert_eq!(error(13), Err(Error::Busy(None)));
        assert_eq!(
            error(3),
            Err(Error::Unreadable("error 3: words".to_string()))
        );
        assert!(matches!(parse("not json"), Err(Error::Unreadable(_))));
    }

    #[test]
    fn two_clients_share_one_pace() {
        let answer =
            || b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec();
        let (address, served) = http::serve(vec![answer(), answer()]);
        let [first, second] = [(); 2].map(|()| Http::at(&address).unwrap());
        first.lookup(&print()).unwrap();
        let sent = Instant::now();
        second.lookup(&print()).unwrap();
        // The first went out a moment before its answer came.
        assert!(sent.elapsed() > GAP - Duration::from_millis(100));
        served.join().unwrap();
    }

    #[test]
    fn requests_stay_under_three_a_second() {
        let start = Instant::now();
        let mut last = None;
        let mut sent = Vec::new();
        let mut now = start;
        for _ in 0..7 {
            now += musicbrainz::wait_before_request(last, now, GAP);
            sent.push(now);
            last = Some(now);
        }
        for window in sent.windows(4) {
            assert!(
                window[3] - window[0] > Duration::from_secs(1),
                "four requests never fit in one second"
            );
        }
        assert_eq!(
            musicbrainz::wait_before_request(None, start, GAP),
            Duration::ZERO,
            "the first goes at once"
        );
    }

    /// Answers with what it is given, in turn, and counts the requests.
    struct Fixed(Mutex<Vec<Result<String, Error>>>, AtomicUsize);

    impl Fixed {
        fn new(answers: Vec<Result<String, Error>>) -> Fixed {
            Fixed(Mutex::new(answers), AtomicUsize::new(0))
        }
    }

    impl Client for Fixed {
        fn lookup(&self, _: &Fingerprint) -> Result<String, Error> {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0.lock().unwrap().remove(0)
        }
    }

    fn print() -> Fingerprint {
        Fingerprint {
            encoded: "AQAA".into(),
            seconds: 200,
        }
    }

    #[test]
    fn a_busy_answer_is_tried_again_on_the_musicbrainz_schedule() {
        let client = Fixed::new(vec![
            Err(Error::Busy(None)),
            Err(Error::Busy(Some(Duration::from_secs(5)))),
            Ok(ANSWER.to_string()),
        ]);
        let waits = RefCell::new(Vec::new());
        let told = Cell::new(0);
        let found = recognise_patiently(
            &client,
            &print(),
            &|wait| waits.borrow_mut().push(wait),
            &|| told.set(told.get() + 1),
        )
        .unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(
            *waits.borrow(),
            [Duration::from_secs(1), Duration::from_secs(5)],
            "1 second, then what AcoustID asked for"
        );
        assert_eq!(told.get(), 2);
    }

    #[test]
    fn it_gives_up_after_four_tries_and_other_errors_end_at_once() {
        let client = Fixed::new((0..5).map(|_| Err(Error::Busy(None))).collect());
        let result = recognise_patiently(&client, &print(), &|_| {}, &|| {});
        assert_eq!(result, Err(Error::Busy(None)));
        assert_eq!(
            client.1.load(Ordering::SeqCst),
            5,
            "the first try and four more"
        );

        let key = Fixed::new(vec![Ok(
            r#"{"status": "error", "error": {"code": 4, "message": "invalid API key"}}"#.into(),
        )]);
        assert_eq!(
            recognise_patiently(&key, &print(), &|_| panic!("no wait"), &|| {}),
            Err(Error::InvalidKey)
        );
    }
}
