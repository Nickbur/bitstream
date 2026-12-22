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
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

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
        Ok(later(|told| {
            cx.background_spawn(async move {
                let tracks: Vec<Value> = specs
                    .into_iter()
                    .enumerate()
                    .map(|(at, spec)| describe(spec, cover_to.as_deref().filter(|_| at == 0)))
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
        let cover = match &change.cover {
            None => None,
            Some(Cover::Remove) => Some(CoverChange::Remove),
            Some(Cover::From(path)) => {
                let bytes = std::fs::read(path)
                    .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
                Some(CoverChange::Replace(
                    tags::normalize_cover(&bytes).map_err(|e| e.to_string())?,
                ))
            }
        };
        let candidate = match change.found {
            Some(number) => Some(self.found.get(number - 1).cloned().ok_or_else(|| {
                format!("There is no candidate c{number}: ask \"find-info\" again.")
            })?),
            None => None,
        };
        let (targets, skipped) = self.writable(&change.tracks)?;
        let replace = change.replace;
        let writer = self.write_tags;
        let archive = self.covers_client();
        let pause = self.pacing().pause;
        Ok(later(|told| {
            cx.spawn(async move |this, cx: &mut AsyncApp| {
                let written = cx
                    .background_spawn(async move {
                        // The candidate's cover, asked for once for all tracks.
                        let found_cover = candidate
                            .as_ref()
                            .and_then(|candidate| candidate.release.as_ref()?.id.clone())
                            .zip(archive)
                            .and_then(|(release, archive)| {
                                covers::fetch(&*archive, &release, &*pause).ok().flatten()
                            });
                        targets
                            .into_iter()
                            .map(|(id, path, name)| {
                                let old = tags::read(&path);
                                let (edit, before) = match &old {
                                    Ok(old) => {
                                        let mut edit = candidate
                                            .as_ref()
                                            .map(|candidate| edit_for(candidate, old, replace))
                                            .unwrap_or_default();
                                        put_typed(&mut edit, &typed);
                                        edit.cover = match (&cover, &found_cover) {
                                            (Some(cover), _) => cover.clone(),
                                            (None, Some(found))
                                                if replace || old.cover.is_none() =>
                                            {
                                                CoverChange::Replace(found.jpeg.clone())
                                            }
                                            _ => CoverChange::Keep,
                                        };
                                        let before = before_of(id, old, &edit);
                                        (edit, before)
                                    }
                                    Err(_) => (Edit::default(), Map::new()),
                                };
                                let result = match old {
                                    Ok(_) => writer(&path, &edit),
                                    Err(error) => Err(error),
                                };
                                Written {
                                    id,
                                    path,
                                    edit,
                                    name,
                                    before,
                                    result,
                                }
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                let answer = this.update(cx, |this, cx| this.tags_set(written, skipped, cx));
                let _ = told
                    .send(answer.unwrap_or_else(|_| Answer::Failed("The player closed.".into())));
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
        for item in written {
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
                Err(error) => failed.push(format!("{}: {error}", item.name)),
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

/// What the fields an edit changes said before, and where the old cover went
/// when the edit replaces or removes one.
fn before_of(id: u64, old: &tags::Fields, edit: &Edit) -> Map<String, Value> {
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
        let extension = if cover.mime == "image/png" {
            "png"
        } else {
            "jpg"
        };
        let file = std::env::temp_dir().join(format!(
            "bitstream-cover-before-t{id}-{}.{extension}",
            std::process::id()
        ));
        let kept = std::fs::write(&file, &cover.data).map(|()| file.to_string_lossy().into_owned());
        before.insert(
            "cover".into(),
            kept.unwrap_or_else(|e| format!("not kept: {e}")).into(),
        );
    }
    before
}
