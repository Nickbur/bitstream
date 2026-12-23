//! A small MusicBrainz client (spec 6.1, BS44): search recordings by artist
//! and title, turn the answer into candidates (a recording on a release),
//! and score each by how well it matches the track.
//!
//! MusicBrainz's rules: at most one request a second, a User-Agent that names
//! the program and where to read about it, JSON (`fmt=json`). The network
//! sits behind [`Client`], so tests never touch it.

use super::http;
use serde::Deserialize;
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const ENDPOINT: &str = "https://musicbrainz.org/ws/2/recording";
/// MusicBrainz allows one request a second.
const MIN_GAP: Duration = Duration::from_secs(1);
/// How many recordings one search asks for: the most MusicBrainz gives. A
/// well-known song is on dozens of compilations, each with a recording of its
/// own, and the one on the studio album can be anywhere among them.
const LIMIT: &str = "100";

/// A score at or above this is a sure match: the title and the artist are
/// the same or nearly, and the length is close.
pub const SURE: f64 = 0.85;

/// What the track says about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub artist: Option<String>,
    pub title: String,
    /// The file's length in seconds, when known.
    pub length: Option<f64>,
}

/// The query for a track: its tags' artist and title, or the file's name
/// when it has no title. "Artist - Title" splits on " - ", a leading track
/// number ("03 - ") is dropped, and a name with no " - " is all title.
pub fn query_from(
    artist: Option<&str>,
    title: Option<&str>,
    file_name: &str,
    length: Option<f64>,
) -> Option<Query> {
    let clean = |text: &str| Some(text.trim().to_string()).filter(|text| !text.is_empty());
    if let Some(title) = title.and_then(clean) {
        return Some(Query {
            artist: artist.and_then(clean),
            title,
            length,
        });
    }
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem);
    let mut parts: Vec<&str> = stem.split(" - ").collect();
    if parts.len() > 1 && parts[0].trim().chars().all(|c| c.is_ascii_digit()) {
        parts.remove(0);
    }
    let (from_name, title) = match parts.as_slice() {
        [] => return None,
        [only] => (None, clean(only)?),
        [first, rest @ ..] => (clean(first), clean(&rest.join(" - "))?),
    };
    Some(Query {
        artist: artist.and_then(clean).or(from_name),
        title,
        length,
    })
}

/// How a candidate was found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// By the track's artist and title: the text search.
    #[default]
    Name,
    /// By the track's sound: AcoustID recognised it.
    Sound,
}

impl Source {
    /// What the lists say next to a candidate.
    pub fn label(self) -> &'static str {
        match self {
            Source::Name => "by name",
            Source::Sound => "by sound",
        }
    }
}

/// A recording on one release, as MusicBrainz knows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidate {
    /// The recording's MusicBrainz id.
    pub recording: Option<String>,
    pub title: String,
    pub artist: String,
    /// Seconds.
    pub length: Option<f64>,
    pub release: Option<Release>,
    /// How well it matches: the text score for a [`Source::Name`] candidate,
    /// AcoustID's for a [`Source::Sound`] one.
    pub score: f64,
    pub source: Source,
    /// A sure match: for a text match a score of at least [`SURE`]; for a
    /// sound match AcoustID's score of at least 0.8 and a length within two
    /// seconds of the track's.
    pub sure: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    /// The release's MusicBrainz id.
    pub id: Option<String>,
    pub title: String,
    pub year: Option<String>,
    pub artist: Option<String>,
    pub track: Option<u32>,
    pub tracks: Option<u32>,
    pub disc: Option<u32>,
    pub genre: Option<String>,
    /// How much this release is the studio album the track belongs to: 0 for
    /// an official album with no secondary type, 1 for another official
    /// album, single or EP, 2 for the rest (live, compilation, soundtrack,
    /// remix, bootleg...).
    pub rank: u8,
    /// The release date as MusicBrainz has it ("2008-06-03", "2008").
    pub date: Option<String>,
    /// The country code of the release ("US", "XE" for Europe).
    pub country: Option<String>,
    /// The first medium's format ("CD", "Digital Media", "12\" Vinyl").
    pub medium: Option<String>,
}

impl Release {
    /// The date the lists show: the whole one when known, else the year.
    fn when(&self) -> Option<&str> {
        self.date
            .as_deref()
            .filter(|date| date.len() > 4)
            .or(self.year.as_deref())
    }
}

impl Candidate {
    /// The recording and the release it is on, to tell a duplicate from a
    /// different release of the same recording; none when either is unknown.
    pub fn pair(&self) -> Option<(&str, &str)> {
        let release = self.release.as_ref()?.id.as_deref()?;
        Some((self.recording.as_deref()?, release))
    }

    /// How the list shows it: "Gloria - Okean Elzy (2005-09-20), CD, US, track 3/12".
    pub fn label(&self) -> String {
        let Some(release) = &self.release else {
            return format!("{} - {}", self.title, self.artist);
        };
        let mut line = format!("{} - {}", release.title, self.artist);
        if let Some(when) = release.when() {
            line.push_str(&format!(" ({when})"));
        }
        // What tells releases of one album apart: the medium and the country.
        for part in [&release.medium, &release.country].into_iter().flatten() {
            line.push_str(&format!(", {part}"));
        }
        match (release.track, release.tracks) {
            (Some(n), Some(total)) => line.push_str(&format!(", track {n}/{total}")),
            (Some(n), None) => line.push_str(&format!(", track {n}")),
            _ => {}
        }
        line
    }
}

#[derive(Debug, PartialEq)]
pub enum Error {
    /// MusicBrainz is shedding load (503): how long it asks to wait.
    Busy(Option<Duration>),
    /// The request didn't get through, or MusicBrainz refused it.
    Offline(String),
    /// The answer isn't what MusicBrainz sends.
    Unreadable(String),
    /// The lookup was called off before the request.
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Offline(why) => write!(f, "Couldn't reach MusicBrainz: {why}"),
            Error::Busy(_) => {
                f.write_str("Couldn't reach MusicBrainz: it is busy (503 Service Unavailable)")
            }
            Error::Unreadable(why) => {
                write!(f, "MusicBrainz sent an answer Bitstream can't read: {why}")
            }
            Error::Cancelled => f.write_str("The search was stopped"),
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

/// Gets a page: the network, or a stand-in in a test.
pub trait Client: Send + Sync {
    fn get(&self, url: &str) -> Result<String, Error>;
}

/// The search address for a query.
pub fn search_url(query: &Query) -> String {
    let quote = |text: &str| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
    let mut lucene = format!("recording:{}", quote(&query.title));
    if let Some(artist) = &query.artist {
        lucene.push_str(&format!(" AND artist:{}", quote(artist)));
    }
    reqwest::Url::parse_with_params(
        ENDPOINT,
        [
            ("query", lucene.as_str()),
            ("fmt", "json"),
            ("limit", LIMIT),
        ],
    )
    .map_or_else(|_| ENDPOINT.to_string(), |url| url.to_string())
}

/// Search MusicBrainz for the track and give its candidates, the best first.
pub fn search(client: &dyn Client, query: &Query) -> Result<Vec<Candidate>, Error> {
    let body = client.get(&search_url(query))?;
    let mut candidates = parse(&body)?;
    for candidate in &mut candidates {
        candidate.score = score(query, candidate);
        candidate.sure = candidate.score >= SURE;
    }
    sort_best_first(&mut candidates);
    Ok(candidates)
}

/// Best match first; among one recording's releases the studio album before
/// a live EP, and among equals the earliest.
pub fn sort_best_first(candidates: &mut [Candidate]) {
    candidates.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| rank_of(a).cmp(&rank_of(b)))
            .then_with(|| date_of(a).cmp(&date_of(b)))
    });
}

/// Drop the rows a list would show the same text for twice (releases of one
/// album that differ in nothing the list shows), keeping the best-ranked: the
/// first, as lists are sorted best first.
pub fn collapse_identical(candidates: &mut Vec<Candidate>) {
    let mut shown: Vec<(String, Source)> = Vec::new();
    candidates.retain(|candidate| {
        let key = (candidate.label(), candidate.source);
        let new = !shown.contains(&key);
        shown.push(key);
        new
    });
}

/// What a lookup of one recording asks for: its releases (with their media,
/// for the track numbers, and release groups, for the ranking), its artist
/// credits and its genres.
pub fn recording_url(id: &str) -> String {
    format!("{ENDPOINT}/{id}?inc=releases+media+artist-credits+release-groups+genres&fmt=json")
}

/// The candidates of one recording MusicBrainz knows by its id, not scored.
pub fn fetch_recording(client: &dyn Client, id: &str) -> Result<Vec<Candidate>, Error> {
    let body = client.get(&recording_url(id))?;
    let recording: Recording =
        serde_json::from_str(&body).map_err(|e| Error::Unreadable(e.to_string()))?;
    Ok(candidates_of(recording))
}

fn rank_of(candidate: &Candidate) -> u8 {
    candidate.release.as_ref().map_or(3, |release| release.rank)
}

/// A date sorts as text; none sorts last.
fn date_of(candidate: &Candidate) -> String {
    candidate
        .release
        .as_ref()
        .and_then(|release| release.date.clone())
        .unwrap_or_else(|| "9999".to_string())
}

/// How long to wait before try number `attempt` again (from 0) after
/// MusicBrainz said it is busy: 1, 2, 4, 8 seconds, never shorter than what
/// it asked for, up to [`MOST_WAIT`]; none after the fourth.
pub fn retry_delay(attempt: usize, asked: Option<Duration>) -> Option<Duration> {
    if attempt >= RETRIES {
        return None;
    }
    let own = Duration::from_secs(1 << attempt);
    Some(asked.map_or(own, |asked| own.max(asked.min(MOST_WAIT))))
}

/// The longest wait taken at a service's word: a larger one would park the
/// search for as long as the answer cares to say.
pub const MOST_WAIT: Duration = Duration::from_secs(30);

/// How many times a busy answer is tried again.
const RETRIES: usize = 4;

/// [`search`], trying again when MusicBrainz is busy: `busy` is called
/// before each wait, `pause` does the waiting. Other errors end it at once.
pub fn search_patiently(
    client: &dyn Client,
    query: &Query,
    pause: &dyn Fn(Duration),
    busy: &dyn Fn(),
) -> Result<Vec<Candidate>, Error> {
    patiently(|| search(client, query), pause, busy)
}

/// Run `request`, trying again when MusicBrainz is busy (see
/// [`search_patiently`]).
pub fn patiently<T>(
    mut request: impl FnMut() -> Result<T, Error>,
    pause: &dyn Fn(Duration),
    busy: &dyn Fn(),
) -> Result<T, Error> {
    let mut attempt = 0;
    loop {
        match request() {
            Err(Error::Busy(asked)) => match retry_delay(attempt, asked) {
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

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    recordings: Vec<Recording>,
}

#[derive(Deserialize)]
struct Recording {
    id: Option<String>,
    title: String,
    /// Milliseconds.
    length: Option<f64>,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<Credit>,
    #[serde(default)]
    releases: Vec<RawRelease>,
    #[serde(default)]
    genres: Vec<Genre>,
}

#[derive(Deserialize)]
struct Credit {
    name: Option<String>,
    #[serde(default)]
    joinphrase: String,
    artist: Option<ArtistName>,
}

#[derive(Deserialize)]
struct ArtistName {
    name: String,
}

#[derive(Deserialize)]
struct Genre {
    name: String,
    #[serde(default)]
    count: i64,
}

#[derive(Deserialize)]
struct RawGroup {
    #[serde(rename = "primary-type")]
    primary: Option<String>,
    #[serde(default, rename = "secondary-types")]
    secondary: Vec<String>,
}

#[derive(Deserialize)]
struct RawRelease {
    id: Option<String>,
    country: Option<String>,
    title: String,
    date: Option<String>,
    status: Option<String>,
    #[serde(rename = "release-group")]
    group: Option<RawGroup>,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<Credit>,
    #[serde(default)]
    media: Vec<Medium>,
}

#[derive(Deserialize)]
struct Medium {
    format: Option<String>,
    position: Option<u32>,
    #[serde(default, rename = "track-count")]
    track_count: Option<u32>,
    #[serde(default)]
    track: Vec<RawTrack>,
}

#[derive(Deserialize)]
struct RawTrack {
    number: Option<String>,
}

fn credit_name(credits: &[Credit]) -> String {
    credits
        .iter()
        .map(|credit| {
            let name = credit
                .name
                .as_deref()
                .or(credit.artist.as_ref().map(|a| a.name.as_str()))
                .unwrap_or("");
            format!("{name}{}", credit.joinphrase)
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// The candidates in an answer, one per recording and release it is on,
/// not scored yet.
pub fn parse(body: &str) -> Result<Vec<Candidate>, Error> {
    let answer: Answer =
        serde_json::from_str(body).map_err(|e| Error::Unreadable(e.to_string()))?;
    Ok(answer
        .recordings
        .into_iter()
        .flat_map(candidates_of)
        .collect())
}

/// The candidates of one recording: one for each release it is on, or one
/// alone when it is on none.
fn candidates_of(recording: Recording) -> Vec<Candidate> {
    let artist = credit_name(&recording.artist_credit);
    let length = recording.length.map(|ms| ms / 1000.);
    let genre = recording
        .genres
        .iter()
        .max_by_key(|genre| genre.count)
        .map(|genre| genre.name.clone());
    let mut base = Candidate {
        recording: recording.id,
        title: recording.title,
        artist,
        length,
        release: None,
        score: 0.,
        source: Source::Name,
        sure: false,
    };
    if recording.releases.is_empty() {
        return vec![base];
    }
    let mut candidates = Vec::new();
    for release in recording.releases {
        let medium = release.media.first();
        let album_artist = credit_name(&release.artist_credit);
        let rank = release_rank(release.status.as_deref(), release.group.as_ref());
        let date = release.date.clone().filter(|date| !date.is_empty());
        base.release = Some(Release {
            id: release.id,
            title: release.title,
            year: release
                .date
                .as_deref()
                .map(|date| date.chars().take(4).collect::<String>())
                .filter(|year| year.len() == 4 && year.chars().all(|c| c.is_ascii_digit())),
            artist: Some(album_artist).filter(|name| !name.is_empty()),
            track: medium
                .and_then(|m| m.track.first())
                .and_then(|t| t.number.as_deref())
                .and_then(|number| number.parse().ok()),
            tracks: medium.and_then(|m| m.track_count),
            disc: medium.and_then(|m| m.position),
            genre: genre.clone(),
            rank,
            date,
            country: release.country.filter(|country| !country.is_empty()),
            medium: medium.and_then(|m| m.format.clone()),
        });
        candidates.push(base.clone());
    }
    candidates
}

/// How much a release looks like the studio album its track is from (see
/// [`Release::rank`]): official status, a release group of primary type
/// Album, and no secondary type, first; other official albums, singles and
/// EPs next; live, compilation, soundtrack, remix and bootleg releases last.
fn release_rank(status: Option<&str>, group: Option<&RawGroup>) -> u8 {
    let official = status.is_some_and(|status| status.eq_ignore_ascii_case("official"));
    let primary = group.and_then(|group| group.primary.as_deref());
    let secondary = group.map_or(&[][..], |group| group.secondary.as_slice());
    let plain_kind = matches!(primary, Some("Album" | "Single" | "EP"));
    match (official, primary, secondary.is_empty()) {
        (true, Some("Album"), true) => 0,
        (true, _, true) if plain_kind => 1,
        _ => 2,
    }
}

/// Letters and digits only, in lower case: "Obijmy." and "obijmy" are alike.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, &x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, &y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y {
                diagonal
            } else {
                1 + diagonal.min(above).min(row[j])
            };
            diagonal = above;
        }
    }
    row[b.len()]
}

/// How alike two names are: 1 for the same letters, less for each edit.
fn similarity(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (plain(a).chars().collect(), plain(b).chars().collect());
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 0.;
    }
    1. - edit_distance(&a, &b) as f64 / longest as f64
}

/// How close two lengths are: 1 within two seconds, falling to 0 at a
/// quarter of a minute apart.
fn closeness(a: f64, b: f64) -> f64 {
    let gap = (a - b).abs();
    if gap <= 2. {
        1.
    } else {
        (1. - (gap - 2.) / 13.).max(0.)
    }
}

/// How well a candidate matches the track, 0..1: the title counts most,
/// then the artist, then the length. What the track doesn't say is neutral:
/// an unknown artist is as good as the title, an unknown length counts 0.7.
pub fn score(query: &Query, candidate: &Candidate) -> f64 {
    let title = similarity(&query.title, &candidate.title);
    let artist = query
        .artist
        .as_deref()
        .map_or(title, |artist| similarity(artist, &candidate.artist));
    let length = match (query.length, candidate.length) {
        (Some(wanted), Some(found)) => closeness(wanted, found),
        _ => 0.7,
    };
    0.5 * title + 0.3 * artist + 0.2 * length
}

/// How long to wait before the next request, `last` being when the previous
/// one went out and `gap` the least time between two: MusicBrainz allows one
/// a second.
pub fn wait_before_request(last: Option<Instant>, now: Instant, gap: Duration) -> Duration {
    last.map_or(Duration::ZERO, |last| {
        gap.saturating_sub(now.saturating_duration_since(last))
    })
}

/// The last request to one service. Each service has one for the whole
/// program: its limit counts every window and outside command together.
pub struct Throttle {
    gap: Duration,
    last: Mutex<Option<Instant>>,
}

impl Throttle {
    pub const fn new(gap: Duration) -> Throttle {
        Throttle {
            gap,
            last: Mutex::new(None),
        }
    }

    /// Wait for the turn and take it.
    pub fn wait(&self) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        std::thread::sleep(wait_before_request(*last, Instant::now(), self.gap));
        *last = Some(Instant::now());
    }
}

static PACE: Throttle = Throttle::new(MIN_GAP);

/// The usual gap between two requests.
pub const GAP: Duration = MIN_GAP;
/// The gap for a while after MusicBrainz said it is busy.
pub const SLOW_GAP: Duration = Duration::from_secs(2);

/// How a search waits: before a request (until `gap` has passed since the
/// one before it) and when MusicBrainz is busy. A test puts its own in.
#[derive(Clone)]
pub struct Pacing {
    pub pace: std::sync::Arc<dyn Fn(Duration) + Send + Sync>,
    pub pause: std::sync::Arc<dyn Fn(Duration) + Send + Sync>,
}

impl Pacing {
    pub fn real() -> Pacing {
        let last: Mutex<Option<Instant>> = Mutex::new(None);
        Pacing {
            pace: std::sync::Arc::new(move |gap| {
                let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
                std::thread::sleep(wait_before_request(*last, Instant::now(), gap));
                *last = Some(Instant::now());
            }),
            pause: std::sync::Arc::new(std::thread::sleep),
        }
    }
}

/// MusicBrainz over HTTPS: the client the updater brings (`reqwest`).
pub struct Http {
    client: reqwest::blocking::Client,
}

impl Http {
    pub fn new() -> Result<Http, Error> {
        let client =
            http::client(Duration::from_secs(15)).map_err(|e| Error::Offline(e.to_string()))?;
        Ok(Http { client })
    }
}

impl Client for Http {
    fn get(&self, url: &str) -> Result<String, Error> {
        PACE.wait();
        let response = self
            .client
            .get(url)
            .header("Accept", "application/json")
            .send()
            .map_err(|e| Error::Offline(http::describe(&e)))?;
        let status = response.status();
        if status == reqwest::StatusCode::SERVICE_UNAVAILABLE {
            return Err(Error::Busy(http::retry_after(&response)));
        }
        if !status.is_success() {
            return Err(Error::Offline(format!("it answered {status}")));
        }
        Ok(http::text(response, http::MOST_TEXT)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of a real search answer, cut down.
    const ANSWER: &str = r#"{
      "created": "2026-12-14T10:00:00.000Z", "count": 3, "offset": 0,
      "recordings": [
        {"id": "r1", "score": 100, "title": "Obijmy", "length": 252000,
         "artist-credit": [{"name": "Okean Elzy", "joinphrase": "", "artist": {"id": "a1", "name": "Океан Ельзи"}}],
         "releases": [
           {"id": "l1", "title": "Gloria", "date": "2005-03-01", "country": "UA",
            "artist-credit": [{"name": "Okean Elzy", "artist": {"name": "Okean Elzy"}}],
            "media": [{"format": "CD", "position": 1, "track-count": 12, "track-offset": 2,
                       "track": [{"id": "t1", "number": "3", "title": "Obijmy"}]}]},
           {"id": "l2", "title": "Best of", "date": "2010",
            "media": [{"position": 2, "track-count": 20, "track": [{"number": "11"}]}]}
         ],
         "genres": [{"name": "rock", "count": 4}, {"name": "pop rock", "count": 9}]},
        {"id": "r2", "score": 80, "title": "Obijmy (live)", "length": 301000,
         "artist-credit": [{"name": "Okean Elzy"}], "releases": []},
        {"id": "r3", "score": 60, "title": "Obijmy", "artist-credit": [{"name": "Somebody Else"}]}
      ]
    }"#;

    #[test]
    fn a_search_answer_turns_into_one_candidate_per_release() {
        let candidates = parse(ANSWER).unwrap();
        assert_eq!(candidates.len(), 4, "two releases, none, none");
        let first = &candidates[0];
        assert_eq!(
            (first.title.as_str(), first.artist.as_str()),
            ("Obijmy", "Okean Elzy")
        );
        assert_eq!(first.length, Some(252.));
        assert_eq!(
            first.release,
            Some(Release {
                id: Some("l1".into()),
                title: "Gloria".into(),
                year: Some("2005".into()),
                artist: Some("Okean Elzy".into()),
                track: Some(3),
                tracks: Some(12),
                disc: Some(1),
                genre: Some("pop rock".into()),
                rank: 2,
                date: Some("2005-03-01".into()),
                country: Some("UA".into()),
                medium: Some("CD".into()),
            })
        );
        let second = candidates[1].release.as_ref().unwrap();
        assert_eq!(
            (second.year.as_deref(), second.disc, second.track),
            (Some("2010"), Some(2), Some(11))
        );
        assert_eq!(candidates[2].release, None);
        assert_eq!(candidates[3].length, None);
        assert_eq!(
            first.label(),
            "Gloria - Okean Elzy (2005-03-01), CD, UA, track 3/12"
        );
        assert_eq!(
            candidates[1].label(),
            "Best of - Okean Elzy (2010), track 11/20",
            "a year alone, and no medium or country when MusicBrainz has none"
        );
        assert_eq!(candidates[2].label(), "Obijmy (live) - Okean Elzy");
        assert!(parse("not json").is_err());
        assert!(parse("{}").unwrap().is_empty(), "no recordings");
    }

    #[test]
    fn the_query_comes_from_the_tags_or_from_the_file_name() {
        let from_tags =
            query_from(Some("Okean Elzy"), Some("Obijmy"), "x.mp3", Some(252.)).unwrap();
        assert_eq!(
            from_tags,
            Query {
                artist: Some("Okean Elzy".into()),
                title: "Obijmy".into(),
                length: Some(252.)
            }
        );
        let named = query_from(None, None, "Okean Elzy - Obijmy.mp3", None).unwrap();
        assert_eq!(
            (named.artist.as_deref(), named.title.as_str()),
            (Some("Okean Elzy"), "Obijmy")
        );
        let numbered = query_from(None, None, "03 - Okean Elzy - Obijmy.flac", None).unwrap();
        assert_eq!(
            (numbered.artist.as_deref(), numbered.title.as_str()),
            (Some("Okean Elzy"), "Obijmy")
        );
        let bare = query_from(None, None, "Obijmy.mp3", None).unwrap();
        assert_eq!((bare.artist, bare.title.as_str()), (None, "Obijmy"));
        let two_dashes = query_from(None, None, "Artist - Title - Remix.mp3", None).unwrap();
        assert_eq!(two_dashes.title, "Title - Remix");
        // An artist tag with no title tag keeps the artist and takes the title from the name.
        let mixed = query_from(Some("Tag Artist"), None, "Name - Song.mp3", None).unwrap();
        assert_eq!(
            (mixed.artist.as_deref(), mixed.title.as_str()),
            (Some("Tag Artist"), "Song")
        );
        assert_eq!(query_from(None, None, "", None), None);
        assert_eq!(query_from(None, Some("  "), "", None), None);
    }

    #[test]
    fn the_address_asks_for_json_and_quotes_what_it_looks_for() {
        let query = Query {
            artist: Some("Okean \"Elzy\"".into()),
            title: "Obijmy".into(),
            length: None,
        };
        let url = reqwest::Url::parse(&search_url(&query)).unwrap();
        assert_eq!(url.host_str(), Some("musicbrainz.org"));
        let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs["fmt"], "json");
        assert_eq!(pairs["limit"], "100", "the most one search gives");
        assert_eq!(
            pairs["query"],
            r#"recording:"Obijmy" AND artist:"Okean \"Elzy\"""#
        );
        let no_artist = Query {
            artist: None,
            ..query
        };
        let url = reqwest::Url::parse(&search_url(&no_artist)).unwrap();
        let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs["query"], r#"recording:"Obijmy""#);
    }

    #[test]
    fn rows_that_read_the_same_collapse_into_the_best_ranked() {
        let release = |id: &str, medium: Option<&str>, rank: u8| Release {
            id: Some(id.into()),
            title: "Tomorrow Come Today".into(),
            year: Some("2003".into()),
            date: Some("2003-02-04".into()),
            country: Some("US".into()),
            medium: medium.map(Into::into),
            track: Some(5),
            tracks: Some(12),
            rank,
            ..Default::default()
        };
        let row = |release| Candidate {
            title: "High Wire Escape Artist".into(),
            artist: "Boysetsfire".into(),
            release: Some(release),
            ..Default::default()
        };
        let mut list = vec![
            row(release("best", Some("CD"), 0)),
            row(release("same text", Some("CD"), 2)),
            row(release("digital", Some("Digital Media"), 1)),
            row(release("no medium", None, 1)),
        ];
        assert_eq!(
            list[0].label(),
            "Tomorrow Come Today - Boysetsfire (2003-02-04), CD, US, track 5/12"
        );
        collapse_identical(&mut list);
        let kept: Vec<_> = list.iter().filter_map(|c| c.pair()).collect();
        assert!(kept.is_empty(), "no recording id here, so no pairs");
        let ids: Vec<_> = list
            .iter()
            .map(|c| c.release.as_ref().unwrap().id.clone().unwrap())
            .collect();
        assert_eq!(ids, ["best", "digital", "no medium"]);
        let mut by_sound = row(release("best", Some("CD"), 0));
        by_sound.source = Source::Sound;
        let mut both = vec![row(release("best", Some("CD"), 0)), by_sound];
        collapse_identical(&mut both);
        assert_eq!(both.len(), 2, "a row found by sound is not the same row");
    }

    #[test]
    fn a_recording_is_fetched_by_its_id_with_its_releases_and_credits() {
        let url = recording_url("cd2e7c47-1c30-4e3c-a6a9-8a5d3f0c1b11");
        assert!(url.starts_with(
            "https://musicbrainz.org/ws/2/recording/cd2e7c47-1c30-4e3c-a6a9-8a5d3f0c1b11?"
        ));
        assert!(url.contains("inc=releases+media+artist-credits+release-groups+genres"));
        assert!(url.ends_with("fmt=json"));
        let body = r#"{"id": "cd2e7c47", "title": "Obijmy", "length": 252000,
            "artist-credit": [{"name": "Okean Elzy"}],
            "genres": [{"name": "rock", "count": 3}],
            "releases": [{"id": "r1", "title": "Gloria", "date": "2005-09-20", "status": "Official",
                          "release-group": {"primary-type": "Album", "secondary-types": []},
                          "media": [{"position": 1, "track-count": 12, "track": [{"number": "3"}]}]}]}"#;
        let found = fetch_recording(&Fixed(Ok(body.into())), "cd2e7c47").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].recording.as_deref(), Some("cd2e7c47"));
        assert_eq!(found[0].pair(), Some(("cd2e7c47", "r1")));
        assert_eq!(found[0].length, Some(252.));
        let release = found[0].release.as_ref().unwrap();
        assert_eq!(
            (release.track, release.tracks, release.rank),
            (Some(3), Some(12), 0)
        );
        assert_eq!(release.genre.as_deref(), Some("rock"));
        assert!(matches!(
            fetch_recording(&Fixed(Ok("{}".into())), "x"),
            Err(Error::Unreadable(_))
        ));
        assert_eq!(Source::Sound.label(), "by sound");
        assert_eq!(Source::Name.label(), "by name");
    }

    struct Fixed(Result<String, Error>);

    impl Client for Fixed {
        fn get(&self, _: &str) -> Result<String, Error> {
            match &self.0 {
                Ok(body) => Ok(body.clone()),
                Err(Error::Offline(why)) => Err(Error::Offline(why.clone())),
                Err(Error::Busy(asked)) => Err(Error::Busy(*asked)),
                Err(Error::Unreadable(why)) => Err(Error::Unreadable(why.clone())),
                Err(Error::Cancelled) => Err(Error::Cancelled),
            }
        }
    }

    #[test]
    fn candidates_come_best_first_and_the_length_counts() {
        let query = Query {
            artist: Some("Okean Elzy".into()),
            title: "Obijmy".into(),
            length: Some(252.),
        };
        let found = search(&Fixed(Ok(ANSWER.into())), &query).unwrap();
        // The studio recording on its two releases, then the others.
        assert_eq!(found[0].title, "Obijmy");
        assert_eq!(found[0].artist, "Okean Elzy");
        assert!(found[0].score >= SURE, "{}", found[0].score);
        assert!(found.windows(2).all(|pair| pair[0].score >= pair[1].score));
        let live = found.iter().find(|c| c.title.contains("live")).unwrap();
        assert!(
            live.score < SURE,
            "a longer live version is not sure: {}",
            live.score
        );
        let other = found.iter().find(|c| c.artist == "Somebody Else").unwrap();
        assert!(other.score < live.score + 0.3 && other.score < SURE);
        // The length decides between two otherwise equal recordings.
        let same = |length| Candidate {
            title: "Obijmy".into(),
            artist: "Okean Elzy".into(),
            length,
            release: None,
            score: 0.,
            ..Default::default()
        };
        let close = score(&query, &same(Some(251.)));
        let far = score(&query, &same(Some(290.)));
        let unknown = score(&query, &same(None));
        assert!(close > unknown && unknown > far, "{close} {unknown} {far}");
        assert!(close >= SURE && far < SURE);
        // Without an artist the title and the length decide.
        let bare = Query {
            artist: None,
            ..query
        };
        assert!(score(&bare, &same(Some(252.))) >= SURE);
    }

    #[test]
    fn the_sure_threshold_separates_a_match_from_a_guess() {
        let query = Query {
            artist: Some("Okean Elzy".into()),
            title: "Obijmy".into(),
            length: Some(252.),
        };
        let candidate = |title: &str, artist: &str| Candidate {
            title: title.into(),
            artist: artist.into(),
            length: Some(252.),
            release: None,
            score: 0.,
            ..Default::default()
        };
        assert!(
            score(&query, &candidate("Obijmy.", "okean elzy")) >= SURE,
            "punctuation and case"
        );
        assert!(score(&query, &candidate("Obijmy", "Okean Elzy Band")) < 1.);
        assert!(score(&query, &candidate("Druh", "Okean Elzy")) < SURE);
        assert!(score(&query, &candidate("Obijmy", "Kalyna Drift")) < SURE);
        assert_eq!(similarity("", ""), 0.);
    }

    #[test]
    fn requests_are_spaced_a_second_apart() {
        let start = Instant::now();
        assert_eq!(wait_before_request(None, start, GAP), Duration::ZERO);
        assert_eq!(
            wait_before_request(Some(start), start + Duration::from_millis(300), GAP),
            Duration::from_millis(700)
        );
        assert_eq!(
            wait_before_request(Some(start), start + Duration::from_secs(1), GAP),
            Duration::ZERO
        );
        assert_eq!(
            wait_before_request(Some(start), start + Duration::from_secs(5), GAP),
            Duration::ZERO
        );
    }

    #[test]
    fn a_failed_request_says_what_happened() {
        let query = Query {
            artist: None,
            title: "Obijmy".into(),
            length: None,
        };
        let offline = search(&Fixed(Err(Error::Offline("no connection".into()))), &query);
        assert_eq!(
            offline.unwrap_err().to_string(),
            "Couldn't reach MusicBrainz: no connection"
        );
        let garbled = search(&Fixed(Ok("<html>".into())), &query).unwrap_err();
        assert!(
            garbled
                .to_string()
                .starts_with("MusicBrainz sent an answer")
        );
        assert!(
            search(&Fixed(Ok(r#"{"recordings": []}"#.into())), &query)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn two_clients_share_one_pace() {
        let answer =
            || b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec();
        let (address, served) = http::serve(vec![answer(), answer()]);
        let [first, second] = [(); 2].map(|()| Http::new().unwrap());
        first.get(&address).unwrap();
        let sent = Instant::now();
        second.get(&address).unwrap();
        // The first went out a moment before its answer came.
        assert!(sent.elapsed() > MIN_GAP - Duration::from_millis(100));
        served.join().unwrap();
    }

    #[test]
    fn a_busy_answer_is_tried_again_after_one_two_four_and_eight_seconds() {
        let second = Duration::from_secs;
        assert_eq!(retry_delay(0, None), Some(second(1)));
        assert_eq!(retry_delay(1, None), Some(second(2)));
        assert_eq!(retry_delay(2, None), Some(second(4)));
        assert_eq!(retry_delay(3, None), Some(second(8)));
        assert_eq!(retry_delay(4, None), None, "four retries, then it gives up");
        // Never shorter than what MusicBrainz asked.
        assert_eq!(retry_delay(0, Some(second(5))), Some(second(5)));
        assert_eq!(retry_delay(3, Some(second(5))), Some(second(8)));
        assert_eq!(retry_delay(1, Some(second(2))), Some(second(2)));
        // Nor longer than the cap, whatever the answer says.
        assert_eq!(retry_delay(0, Some(second(86_400))), Some(MOST_WAIT));
        assert_eq!(MOST_WAIT, second(30));
    }

    /// Answers busy a number of times, then with `body`.
    struct Shedding {
        busy: std::sync::atomic::AtomicUsize,
        body: &'static str,
        asked: Option<Duration>,
    }

    impl Client for Shedding {
        fn get(&self, _: &str) -> Result<String, Error> {
            use std::sync::atomic::Ordering;
            let left = self.busy.load(Ordering::SeqCst);
            if left > 0 {
                self.busy.store(left - 1, Ordering::SeqCst);
                return Err(Error::Busy(self.asked));
            }
            Ok(self.body.to_string())
        }
    }

    fn plain_query() -> Query {
        Query {
            artist: None,
            title: "Obijmy".into(),
            length: None,
        }
    }

    #[test]
    fn a_search_that_is_shed_twice_and_then_answered_succeeds_without_an_error() {
        let client = Shedding {
            busy: std::sync::atomic::AtomicUsize::new(2),
            body: ANSWER,
            asked: Some(Duration::from_secs(1)),
        };
        let pauses = std::cell::RefCell::new(Vec::new());
        let told = std::cell::Cell::new(0);
        let found = search_patiently(
            &client,
            &plain_query(),
            &|delay| pauses.borrow_mut().push(delay),
            &|| told.set(told.get() + 1),
        )
        .unwrap();
        assert!(!found.is_empty());
        assert_eq!(told.get(), 2, "the window is told before each wait");
        assert_eq!(
            *pauses.borrow(),
            [Duration::from_secs(1), Duration::from_secs(2)]
        );
    }

    #[test]
    fn a_search_that_is_always_shed_ends_in_the_error_after_four_retries() {
        let client = Shedding {
            busy: std::sync::atomic::AtomicUsize::new(100),
            body: ANSWER,
            asked: None,
        };
        let pauses = std::cell::RefCell::new(Vec::new());
        let error = search_patiently(
            &client,
            &plain_query(),
            &|delay| pauses.borrow_mut().push(delay),
            &|| {},
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Couldn't reach MusicBrainz: it is busy (503 Service Unavailable)"
        );
        let waited: Vec<u64> = pauses.borrow().iter().map(Duration::as_secs).collect();
        assert_eq!(waited, [1, 2, 4, 8]);
        // Another failure is not retried by itself.
        let offline = Fixed(Err(Error::Offline("no connection".into())));
        let pauses = std::cell::Cell::new(0);
        assert!(search_patiently(&offline, &plain_query(), &|_| pauses.set(1), &|| {}).is_err());
        assert_eq!(pauses.get(), 0);
    }

    /// A release the way MusicBrainz's search shapes it.
    fn release_json(
        title: &str,
        date: &str,
        status: &str,
        primary: &str,
        secondary: &str,
    ) -> String {
        format!(
            r#"{{"title": "{title}", "date": "{date}", "status": "{status}",
               "release-group": {{"primary-type": "{primary}", "secondary-types": [{secondary}]}}}}"#
        )
    }

    #[test]
    fn the_studio_album_comes_before_a_live_ep_and_the_earliest_before_a_reissue() {
        let releases = [
            release_json(
                "Live & Indestructible",
                "2008-12-01",
                "Official",
                "EP",
                "\"Live\"",
            ),
            release_json(
                "Indestructible (bootleg)",
                "2008-05-01",
                "Bootleg",
                "Album",
                "",
            ),
            release_json(
                "Indestructible (deluxe)",
                "2009-03-10",
                "Official",
                "Album",
                "",
            ),
            release_json("Inside the Fire", "2008-09-02", "Official", "Single", ""),
            release_json("Indestructible", "2008-06-03", "Official", "Album", ""),
            release_json(
                "Now 70",
                "2008-11-17",
                "Official",
                "Album",
                "\"Compilation\"",
            ),
        ]
        .join(",");
        let body = format!(
            r#"{{"recordings": [{{"title": "Inside the Fire", "length": 235000,
               "artist-credit": [{{"name": "Disturbed"}}], "releases": [{releases}]}}]}}"#
        );
        let query = Query {
            artist: Some("Disturbed".into()),
            title: "Inside the Fire".into(),
            length: Some(235.),
        };
        let found = search(&Fixed(Ok(body)), &query).unwrap();
        let titles: Vec<&str> = found
            .iter()
            .map(|c| c.release.as_ref().unwrap().title.as_str())
            .collect();
        assert_eq!(
            titles,
            [
                "Indestructible",
                "Indestructible (deluxe)",
                "Inside the Fire",
                "Indestructible (bootleg)",
                "Now 70",
                "Live & Indestructible",
            ],
            "studio albums by date, then the single, then the rest by date"
        );
        let ranks: Vec<u8> = found
            .iter()
            .map(|c| c.release.as_ref().unwrap().rank)
            .collect();
        assert_eq!(ranks, [0, 0, 1, 2, 2, 2]);
    }
}
