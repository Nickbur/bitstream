//! Looking a track up online, only when the user clicks Find info (spec
//! 6.1, BS44): the track is recognised by its sound (AcoustID) and searched
//! by its artist and title (MusicBrainz, the open music database), and what
//! is known comes back as candidates to choose from, with the cover of the
//! one chosen (the Cover Art Archive). This and the update check are the
//! only requests besides radio.
//!
//! What leaves the computer: the sound's fingerprint and the track's length
//! go to AcoustID; the artist and title, and the recordings AcoustID named,
//! go to MusicBrainz; the id of the release found goes to the Cover Art
//! Archive, which sends the request on to archive.org.

pub mod acoustid;
pub mod batch;
pub mod covers;
pub mod fingerprint;
mod http;
pub mod musicbrainz;

use musicbrainz::{Candidate, Client, Query, Source};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How much of a wait passes between two looks at whether it was called off.
const WAIT_STEP: Duration = Duration::from_millis(100);

/// `pause`, ending early once `cancel` is set: a service may ask for a wait of
/// half a minute, and nobody waits for a search whose window is closed.
pub fn cancellable<'a>(
    cancel: &'a AtomicBool,
    pause: &'a dyn Fn(Duration),
) -> impl Fn(Duration) + 'a {
    move |mut left| {
        while !left.is_zero() && !cancel.load(Ordering::Acquire) {
            let step = left.min(WAIT_STEP);
            pause(step);
            left -= step;
        }
    }
}

/// A client that asks nothing once the search is called off, so neither a
/// next step nor a retry goes out.
struct Unless<'a, T: ?Sized> {
    cancel: &'a AtomicBool,
    client: &'a T,
}

impl Client for Unless<'_, dyn Client + '_> {
    fn get(&self, url: &str) -> Result<String, musicbrainz::Error> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(musicbrainz::Error::Cancelled);
        }
        self.client.get(url)
    }
}

impl acoustid::Client for Unless<'_, dyn acoustid::Client + '_> {
    fn lookup(&self, print: &fingerprint::Fingerprint) -> Result<String, acoustid::Error> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(acoustid::Error::Cancelled);
        }
        self.client.lookup(print)
    }
}

/// A track's sound listened to: its fingerprint, from the file at the path.
pub type Listener =
    Arc<dyn Fn(&Path) -> Result<fingerprint::Fingerprint, fingerprint::Error> + Send + Sync>;

/// Recognising a track by its sound: the listening and the AcoustID client.
#[derive(Clone)]
pub struct Sound {
    pub listen: Listener,
    pub client: Arc<dyn acoustid::Client>,
}

/// What stands in for AcoustID when the network client can't even be made.
struct Unavailable(String);

impl acoustid::Client for Unavailable {
    fn lookup(&self, _: &fingerprint::Fingerprint) -> Result<String, acoustid::Error> {
        Err(acoustid::Error::Offline(self.0.clone()))
    }
}

impl Sound {
    /// The real one: the player's decoder and AcoustID over HTTPS.
    pub fn real() -> Sound {
        let client: Arc<dyn acoustid::Client> = match acoustid::Http::new() {
            Ok(http) => Arc::new(http),
            Err(error) => Arc::new(Unavailable(error.to_string())),
        };
        Sound {
            listen: Arc::new(fingerprint::of_file),
            client,
        }
    }
}

/// What the lookup tells besides the candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// AcoustID couldn't be reached, even after trying again.
    ByNameOnly,
    /// AcoustID turned the client key down: recognition can't work.
    NoSound,
}

impl Note {
    pub fn text(self) -> &'static str {
        match self {
            Note::ByNameOnly => "AcoustID was unreachable, found by name only",
            Note::NoSound => "Recognition by sound isn't available",
        }
    }
}

/// Where a lookup is, for the line that says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The track's sound is being fingerprinted.
    Listening,
    /// The requests go out.
    Searching,
}

/// When the text search runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSearch {
    /// Always: one track's list has both kinds of candidates.
    Always,
    /// Only when the sound found nothing, to save requests: a table's rows.
    IfSoundFoundNothing,
}

/// What a lookup found.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// The candidates: those found by sound first, then those found by name,
    /// each recording on each release once.
    pub candidates: Vec<Candidate>,
    pub note: Option<Note>,
}

/// What a lookup waits on and tells.
pub struct Hooks<'a> {
    /// Waits when a service is busy.
    pub pause: &'a dyn Fn(Duration),
    /// A service is busy and the lookup is waiting to try again.
    pub busy: &'a dyn Fn(),
    pub stage: &'a dyn Fn(Stage),
    /// Set to call the lookup off: nothing more is read or asked.
    pub cancel: &'a AtomicBool,
}

/// Look the track at `path` up: by its sound when `sound` is given, and by
/// the `query` as `text` says. Candidates come back by sound first. An error
/// only when nothing was found and a request failed, or the lookup was called
/// off.
pub fn find(
    path: &Path,
    query: Option<&Query>,
    musicbrainz: &dyn Client,
    sound: Option<&Sound>,
    text: TextSearch,
    hooks: &Hooks,
) -> Result<Found, musicbrainz::Error> {
    let musicbrainz: &dyn Client = &Unless {
        cancel: hooks.cancel,
        client: musicbrainz,
    };
    let mut note = None;
    let mut failure = None;
    let mut candidates = Vec::new();
    if let Some(sound) = sound.filter(|_| !hooks.cancel.load(Ordering::Acquire)) {
        match recognise(path, musicbrainz, sound, hooks) {
            Ok(found) => candidates = found,
            Err(Trouble::Quiet) => {}
            Err(Trouble::Note(raised)) => note = Some(raised),
            Err(Trouble::Musicbrainz(error)) => failure = Some(error),
        }
    }
    let heard = !candidates.is_empty();
    (hooks.stage)(Stage::Searching);
    let by_name = match text {
        TextSearch::Always => true,
        TextSearch::IfSoundFoundNothing => !heard,
    };
    if by_name && let Some(query) = query {
        match musicbrainz::search_patiently(musicbrainz, query, hooks.pause, hooks.busy) {
            Ok(found) => {
                for candidate in found {
                    let twin = candidate.pair().is_some_and(|pair| {
                        candidates.iter().any(|known| known.pair() == Some(pair))
                    });
                    if !twin {
                        candidates.push(candidate);
                    }
                }
                failure = None;
            }
            Err(error) if !heard => failure = Some(error),
            Err(_) => {}
        }
    }
    musicbrainz::collapse_identical(&mut candidates);
    keep_room_for_names(&mut candidates);
    if candidates.is_empty() && hooks.cancel.load(Ordering::Acquire) {
        return Err(musicbrainz::Error::Cancelled);
    }
    if candidates.is_empty()
        && let Some(error) = failure
    {
        return Err(error);
    }
    Ok(Found { candidates, note })
}

/// How many candidates found by sound a list keeps when candidates found by
/// name follow: one recording is on many releases, and without a limit they
/// would fill every place.
pub const SOUND_ROOM: usize = 4;

/// Keep at most [`SOUND_ROOM`] candidates found by sound when there are any
/// found by name; with none, all stay.
fn keep_room_for_names(candidates: &mut Vec<Candidate>) {
    if !candidates.iter().any(|c| c.source == Source::Name) {
        return;
    }
    let mut sound = 0;
    candidates.retain(|candidate| {
        if candidate.source == Source::Sound {
            sound += 1;
            return sound <= SOUND_ROOM;
        }
        true
    });
}

/// Why recognising by sound gave nothing.
enum Trouble {
    /// The track can't be listened to, or nobody knows it: not worth a word.
    Quiet,
    Note(Note),
    /// MusicBrainz failed on a recording AcoustID named.
    Musicbrainz(musicbrainz::Error),
}

/// The candidates AcoustID's recordings make, best first.
fn recognise(
    path: &Path,
    musicbrainz: &dyn Client,
    sound: &Sound,
    hooks: &Hooks,
) -> Result<Vec<Candidate>, Trouble> {
    (hooks.stage)(Stage::Listening);
    let print = (sound.listen)(path).map_err(|error| {
        log::debug!("{}: {error}", path.display());
        Trouble::Quiet
    })?;
    (hooks.stage)(Stage::Searching);
    let acoustid = Unless {
        cancel: hooks.cancel,
        client: &*sound.client,
    };
    let recordings = acoustid::recognise_patiently(&acoustid, &print, hooks.pause, hooks.busy)
        .map_err(|error| match error {
            acoustid::Error::Cancelled => Trouble::Quiet,
            acoustid::Error::InvalidKey => {
                log::warn!("AcoustID refused the client key");
                Trouble::Note(Note::NoSound)
            }
            acoustid::Error::Unreadable(why) => {
                log::warn!("AcoustID: {why}");
                Trouble::Quiet
            }
            other => {
                log::info!("{other}");
                Trouble::Note(Note::ByNameOnly)
            }
        })?;
    let mut candidates = Vec::new();
    let mut failure = None;
    for recording in recordings {
        let id = recording.id.clone();
        match musicbrainz::patiently(
            || musicbrainz::fetch_recording(musicbrainz, &id),
            hooks.pause,
            hooks.busy,
        ) {
            Ok(found) => {
                for mut candidate in found {
                    candidate.source = Source::Sound;
                    candidate.score = recording.score;
                    candidate.sure = recording.score >= acoustid::SURE_SCORE
                        && candidate
                            .length
                            .is_some_and(|length| (length - f64::from(print.seconds)).abs() <= 2.);
                    candidates.push(candidate);
                }
            }
            Err(error) => failure = Some(error),
        }
    }
    musicbrainz::sort_best_first(&mut candidates);
    if candidates.is_empty() {
        return failure.map_or(Err(Trouble::Quiet), |error| {
            Err(Trouble::Musicbrainz(error))
        });
    }
    Ok(candidates)
}

#[cfg(test)]
mod tests;
