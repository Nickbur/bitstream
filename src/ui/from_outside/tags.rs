//! Tags from outside (spec 6.1, 8.1): what files say, writing tags, and
//! looking tracks up online. A command is the click File info asks for
//! before it writes or goes online (BS62).

use super::playlist::arrival;
use super::{Reply, later};
use crate::lookup::batch::{self, Job, Outcome};
use crate::lookup::musicbrainz::{self, Candidate};
use crate::lookup::{self, Hooks, Sound, TextSearch, covers};
use crate::tags::{self, CoverChange, Edit};
use crate::ui::Player;
use crate::ui::tag_window::lookup_table::edit_for;
use crate::ui::tag_window::{Field, Spec, describe};
use commands::{Cover, TagChange, Which};
use gpui_kit::*;
use outside::Answer;
use serde_json::{Map, Value, json};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// One file a command writes: its track's id, path and name.
type Target = (u64, PathBuf, String);

/// How one file's write went.
struct Written {
    id: u64,
    path: PathBuf,
    edit: Edit,
    name: String,
    before: Map<String, Value>,
    result: Result<(), tags::Error>,
}

impl Player {
    pub(super) fn tags_as_told(
        &mut self,
        named: &[Which],
        cover_to: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let specs: Vec<Spec> = self
            .find_all(named)?
            .into_iter()
            .map(|index| Spec::of(&self.playlist.entries()[index]))
            .collect();
        let cover_to = cover_to.map(Path::to_path_buf);
        let to_bin = self.to_bin;
        Ok(later(|told| {
            cx.background_spawn(async move {
                let tracks: Vec<Value> = specs
                    .into_iter()
                    .enumerate()
                    .map(|(at, spec)| {
                        describe(spec, cover_to.as_deref().filter(|_| at == 0), to_bin)
                    })
                    .collect();
                let _ = told.send(Answer::Done(json!({ "tracks": tracks })));
            })
            .detach();
        }))
    }

    /// The files of the tracks named that can be written, and why the
    /// others can't.
    fn writable(&self, named: &[Which]) -> Result<(Vec<Target>, Vec<String>), String> {
        let mut targets = Vec::new();
        let mut skipped = Vec::new();
        for index in self.find_all(named)? {
            let entry = &self.playlist.entries()[index];
            match tags::editable(entry) {
                Ok(path) => targets.push((entry.id(), path.to_path_buf(), entry.name())),
                Err(why) => skipped.push(format!("{}: {why}", entry.name())),
            }
        }
        if targets.is_empty() {
            return Err(format!("No file to write. {}", skipped.join("; ")));
        }
        Ok((targets, skipped))
    }

    pub(super) fn set_tags_as_told(
        &mut self,
        change: &TagChange,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let mut typed = Edit::default();
        for (name, value) in &change.tags {
            let field = Field::from_id(name).ok_or_else(|| format!("There is no tag {name}."))?;
            field.put(&mut typed, value)?;
        }
        let candidate = match change.found {
            Some(number) => Some(self.found.get(number - 1).cloned().ok_or_else(|| {
                format!("There is no candidate c{number}: ask \"find-info\" again.")
            })?),
            None => None,
        };
        let (targets, skipped) = self.writable(&change.tracks)?;
        let cover = change.cover.clone();
        let replace = change.replace;
        let writer = self.write_tags;
        let archive = self.covers_client();
        let pause = self.pacing().pause;
        Ok(later(|told| {
            cx.spawn(async move |this, cx: &mut AsyncApp| {
                let written = cx
                    .background_spawn(async move {
                        // A picture file may be large, or on a slow drive: it
                        // is read here, off the window's thread.
                        let cover = match cover {
                            None => None,
                            Some(Cover::Remove) => Some(CoverChange::Remove),
                            Some(Cover::From(path)) => {
                                Some(CoverChange::Replace(tags::cover_from(&path)?))
                            }
                        };
                        // The candidate's cover, asked for once for all tracks.
                        let found_cover = candidate
                            .as_ref()
                            .and_then(|candidate| candidate.release.as_ref()?.id.clone())
                            .zip(archive)
                            .and_then(|(release, archive)| {
                                covers::fetch(&*archive, &release, &AtomicBool::new(false), &*pause)
                                    .ok()
                                    .flatten()
                            });
                        let asked = Asked {
                            typed,
                            candidate,
                            replace,
                            cover,
                            found_cover: found_cover.map(|found| found.jpeg.clone()),
                        };
                        let keep_in = std::env::temp_dir();
                        Ok::<_, String>(
                            targets
                                .into_iter()
                                .map(|target| write_one(target, &asked, &keep_in, writer))
                                .collect::<Vec<_>>(),
                        )
                    })
                    .await;
                let answer = match written {
                    Ok(written) => this
                        .update(cx, |this, cx| this.tags_set(written, skipped, cx))
                        .unwrap_or_else(|_| Answer::Failed("The player closed.".into())),
                    Err(why) => Answer::Failed(why),
                };
                let _ = told.send(answer);
            })
            .detach();
        }))
    }

    /// The files are written, or some wait or failed: the rows show the new
    /// tags, and the caller hears how each went.
    fn tags_set(
        &mut self,
        written: Vec<Written>,
        skipped: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Answer {
        let mut done = Vec::new();
        let mut waiting = Vec::new();
        let mut failed = skipped;
        let mut before = Vec::new();
        let mut busy = Vec::new();
        for mut item in written {
            self.wait_if_held(&item.path, &mut item.result);
            match item.result {
                Ok(()) => {
                    done.push(item.id);
                    before.push(Value::Object(item.before));
                }
                Err(tags::Error::Busy) => {
                    waiting.push(item.name);
                    before.push(Value::Object(item.before));
                    busy.push((item.id, item.path, item.edit));
                }
                Err(error) => failed.push(error.line(&item.name)),
            }
        }
        self.tags_written(&done, cx);
        self.queue_tags(busy);
        if done.is_empty() && waiting.is_empty() {
            return Answer::Failed(format!("Nothing was written. {}", failed.join("; ")));
        }
        let mut told = json!({ "written": done.len(), "before": before });
        if !waiting.is_empty() {
            told["written-when-it-stops-playing"] = waiting.into();
        }
        if !failed.is_empty() {
            told["not-written"] = failed.into();
        }
        Answer::Done(told)
    }

    pub(super) fn find_info_as_told(
        &mut self,
        named: &[Which],
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        let (targets, skipped) = self.writable(named)?;
        let jobs: Vec<Job> = targets
            .iter()
            .map(|(id, path, _)| {
                let meta = self
                    .playlist
                    .index_of(*id)
                    .and_then(|index| self.playlist.get(index))
                    .map(|entry| entry.meta.clone())
                    .unwrap_or_default();
                let file_name = path.file_name().unwrap_or_default().to_string_lossy();
                Job {
                    path: path.clone(),
                    query: musicbrainz::query_from(
                        meta.artist.as_deref(),
                        meta.title.as_deref(),
                        &file_name,
                        meta.duration,
                    ),
                }
            })
            .collect();
        let client = self.musicbrainz_client();
        let sound = self.sound();
        let pacing = self.pacing();
        Ok(later(|told| {
            cx.spawn(async move |this, cx: &mut AsyncApp| {
                let (sender, outcomes) = std::sync::mpsc::channel();
                cx.background_spawn(async move {
                    let _ = sender.send(look_up(&jobs, &*client, sound.as_ref(), &pacing));
                })
                .detach();
                let outcomes = arrival(&outcomes, cx).await.unwrap_or_default();
                let answer = this.update(cx, |this, _| {
                    let tracks: Vec<Value> = targets
                        .iter()
                        .zip(outcomes)
                        .map(|((id, _, name), outcome)| this.found_told(*id, name, outcome))
                        .collect();
                    let mut told = json!({ "tracks": tracks });
                    if !skipped.is_empty() {
                        told["not-looked-up"] = skipped.into();
                    }
                    Answer::Done(told)
                });
                let _ = told
                    .send(answer.unwrap_or_else(|_| Answer::Failed("The player closed.".into())));
            })
            .detach();
        }))
    }

    /// One track's candidates, kept for "set-tags --found" under their
    /// numbers.
    fn found_told(&mut self, id: u64, name: &str, outcome: Outcome) -> Value {
        let mut told = json!({ "id": format!("t{id}"), "name": name });
        match outcome {
            Outcome::Found(candidates) => {
                let listed: Vec<Value> = candidates
                    .into_iter()
                    .map(|candidate| {
                        self.found.push(candidate);
                        candidate_told(self.found.len(), &self.found[self.found.len() - 1])
                    })
                    .collect();
                told["candidates"] = listed.into();
            }
            Outcome::Failed(why) => told["failed"] = why.into(),
            Outcome::Noted(note) => told["note"] = note.text().into(),
            _ => told["nothing-found"] = true.into(),
        }
        told
    }

    fn musicbrainz_client(&self) -> Arc<dyn musicbrainz::Client> {
        match &self.lookup_client {
            Some(client) => client.clone(),
            None => match musicbrainz::Http::new() {
                Ok(http) => Arc::new(http),
                Err(error) => Arc::new(Offline(error.to_string())),
            },
        }
    }

    /// Recognition by sound, and the cover archive: the real ones only
    /// outside tests, as in File info, so no test listens to a file or asks
    /// the network.
    fn sound(&self) -> Option<Sound> {
        let real = self.lookup_client.is_none() && !cfg!(test);
        self.lookup_sound.clone().or_else(|| real.then(Sound::real))
    }

    fn covers_client(&self) -> Option<Arc<dyn covers::Client>> {
        let real = self.lookup_client.is_none() && !cfg!(test);
        self.lookup_covers
            .clone()
            .or_else(|| real.then(covers::real))
    }

    fn pacing(&self) -> musicbrainz::Pacing {
        self.lookup_pacing
            .clone()
            .unwrap_or_else(musicbrainz::Pacing::real)
    }
}

/// What a network client is when it can't even be made.
struct Offline(String);

impl musicbrainz::Client for Offline {
    fn get(&self, _: &str) -> Result<String, musicbrainz::Error> {
        Err(musicbrainz::Error::Offline(self.0.clone()))
    }
}

/// Each track's last word: one track looks by sound and by name, several by
/// name only where the sound found nothing (BS44), as File info does.
fn look_up(
    jobs: &[Job],
    client: &dyn musicbrainz::Client,
    sound: Option<&Sound>,
    pacing: &musicbrainz::Pacing,
) -> Vec<Outcome> {
    if let [job] = jobs {
        let hooks = Hooks {
            pause: &*pacing.pause,
            busy: &|| {},
            stage: &|_| {},
            cancel: &AtomicBool::new(false),
        };
        let found = lookup::find(
            &job.path,
            job.query.as_ref(),
            client,
            sound,
            TextSearch::Always,
            &hooks,
        );
        return vec![match found {
            Ok(found) if !found.candidates.is_empty() => {
                let mut candidates = found.candidates;
                candidates.truncate(batch::CANDIDATES);
                Outcome::Found(candidates)
            }
            Ok(found) => found.note.map_or(Outcome::NothingFound, Outcome::Noted),
            Err(error) => Outcome::Failed(error.to_string()),
        }];
    }
    let mut last: Vec<Outcome> = jobs.iter().map(|_| Outcome::NothingFound).collect();
    batch::run(
        jobs,
        client,
        sound,
        &AtomicBool::new(false),
        &*pacing.pace,
        &*pacing.pause,
        &mut |index, outcome| {
            if !matches!(
                outcome,
                Outcome::Busy | Outcome::Listening | Outcome::Searching | Outcome::Noted(_)
            ) {
                last[index] = outcome;
            }
        },
    );
    last
}

fn candidate_told(number: usize, candidate: &Candidate) -> Value {
    let mut told = json!({
        "candidate": format!("c{number}"),
        "title": candidate.title,
        "artist": candidate.artist,
        "found-by": candidate.source.label(),
        "sure": candidate.sure,
    });
    if let Some(length) = candidate.length {
        told["length"] = crate::format::duration(length).into();
    }
    if let Some(release) = &candidate.release {
        told["album"] = release.title.clone().into();
        for (key, value) in [
            ("album-artist", &release.artist),
            ("year", &release.year),
            ("genre", &release.genre),
        ] {
            if let Some(value) = value {
                told[key] = value.clone().into();
            }
        }
        if let Some(track) = release.track {
            told["track"] = track.into();
        }
        if let Some(disc) = release.disc {
            told["disc"] = disc.into();
        }
    }
    told
}

/// The typed tags go over what a candidate gave.
fn put_typed(edit: &mut Edit, typed: &Edit) {
    for field in Field::ALL
        .into_iter()
        .filter(|field| field.is_changed_by(typed))
    {
        field.copy_change(typed, edit);
    }
}

/// What "set-tags" was asked to write, the same for every track.
struct Asked {
    typed: Edit,
    candidate: Option<Candidate>,
    replace: bool,
    /// The cover the caller named, over the candidate's.
    cover: Option<CoverChange>,
    /// The candidate's cover, when the archive has one.
    found_cover: Option<Vec<u8>>,
}

/// Write one track's file. A cover it replaces or removes is set aside in
/// `keep_in` first: without that copy the file is not written (spec 8.1).
fn write_one(target: Target, asked: &Asked, keep_in: &Path, writer: tags::Writer) -> Written {
    let (id, path, name) = target;
    let mut written = Written {
        id,
        path,
        edit: Edit::default(),
        name,
        before: Map::new(),
        result: Ok(()),
    };
    let old = match tags::read(&written.path) {
        Ok(old) => old,
        Err(error) => {
            written.result = Err(error);
            return written;
        }
    };
    let mut edit = asked
        .candidate
        .as_ref()
        .map(|candidate| edit_for(candidate, &old, asked.replace))
        .unwrap_or_default();
    put_typed(&mut edit, &asked.typed);
    edit.cover = match (&asked.cover, &asked.found_cover) {
        (Some(cover), _) => cover.clone(),
        (None, Some(found)) if asked.replace || old.cover.is_none() => {
            CoverChange::Replace(found.clone())
        }
        _ => CoverChange::Keep,
    };
    match before_of(id, &old, &edit, keep_in) {
        Ok(before) => {
            written.before = before;
            written.result = writer(&written.path, &edit);
            written.edit = edit;
        }
        Err(e) => written.result = Err(tags::Error::OldCover(e)),
    }
    written
}

/// What the fields an edit changes said before, and where the old cover went
/// when the edit replaces or removes one.
fn before_of(
    id: u64,
    old: &tags::Fields,
    edit: &Edit,
    keep_in: &Path,
) -> std::io::Result<Map<String, Value>> {
    let mut before = Map::new();
    before.insert("id".into(), format!("t{id}").into());
    for field in Field::ALL
        .into_iter()
        .filter(|field| field.is_changed_by(edit))
    {
        before.insert(field.id().into(), field.of(old).unwrap_or_default().into());
    }
    if edit.cover != CoverChange::Keep
        && let Some(cover) = &old.cover
    {
        let file = keep_cover(id, cover, keep_in)?;
        before.insert("cover".into(), file.to_string_lossy().into());
    }
    Ok(before)
}

/// A file of its own in `folder` for an old cover: a later write of the same
/// track must not put its cover over this one.
fn keep_cover(id: u64, cover: &tags::Cover, folder: &Path) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let extension = if cover.mime == "image/png" {
        "png"
    } else {
        "jpg"
    };
    loop {
        let file = folder.join(format!(
            "bitstream-cover-before-t{id}-{}-{}.{extension}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match std::fs::File::create_new(&file) {
            Ok(mut made) => return made.write_all(&cover.data).map(|()| file),
            // An earlier run of the player with the same process id.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    // Named one by one: a glob would bring GPUI's own `test` attribute.
    use super::{Asked, write_one};
    use crate::audio::fixtures;
    use crate::tags::{self, CoverChange, Edit};
    use std::path::{Path, PathBuf};

    /// A FLAC with a cover of one gray, in a folder of the test's own.
    fn covered(folder: &Path, gray: u8) -> PathBuf {
        let mut args = fixtures::tone(44_100, 1.);
        args.extend(["-c:a".to_string(), "flac".to_string()]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let path = folder.join("Obijmy.flac");
        std::fs::copy(fixtures::make("outside-covered.flac", &args), &path).expect("a copy");
        tags::write(&path, &replaced_by(gray)).expect("a first cover");
        path
    }

    fn replaced_by(gray: u8) -> Edit {
        let picture = image::RgbImage::from_pixel(16, 16, image::Rgb([gray, gray, gray]));
        let mut png = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("a png");
        Edit {
            cover: CoverChange::Replace(tags::normalize_cover(png.get_ref()).expect("a jpeg")),
            ..Edit::default()
        }
    }

    fn asked(cover: CoverChange) -> Asked {
        Asked {
            typed: Edit::default(),
            candidate: None,
            replace: false,
            cover: Some(cover),
            found_cover: None,
        }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bitstream-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        dir
    }

    #[test]
    fn every_replaced_cover_is_kept_in_a_file_of_its_own() {
        let dir = folder("outside-old-covers");
        let path = covered(&dir, 10);
        let first = tags::read(&path).expect("tags").cover.expect("a cover");
        let kept: Vec<String> = [120, 240]
            .into_iter()
            .map(|gray| {
                let target = (1, path.clone(), "Obijmy".to_string());
                let written = write_one(target, &asked(replaced_by(gray).cover), &dir, tags::write);
                written.result.expect("written");
                written.before["cover"].as_str().expect("kept").to_string()
            })
            .collect();
        assert_ne!(kept[0], kept[1]);
        assert_eq!(std::fs::read(&kept[0]).expect("the first"), first.data);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_track_whose_old_cover_cannot_be_kept_is_not_written() {
        let dir = folder("outside-no-room");
        let path = covered(&dir, 10);
        let before = std::fs::read(&path).expect("the file");
        let target = (1, path.clone(), "Obijmy".to_string());
        let written = write_one(
            target,
            &asked(CoverChange::Remove),
            &dir.join("no-such-folder"),
            tags::write,
        );
        let why = written.result.expect_err("refused").line("Obijmy");
        assert!(
            why.starts_with("Couldn't save Obijmy: the old cover couldn't be kept"),
            "{why}"
        );
        assert_eq!(std::fs::read(&path).expect("the file"), before);
        let _ = std::fs::remove_dir_all(dir);
    }
}
