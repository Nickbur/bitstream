//! Commands from outside (spec 8.1, BS60): an AI agent, a script or another
//! program tells the player what to do through `bitstream-do`. A command does
//! what its button, key or menu item does and is answered with how things are
//! after it, so an answer waits until the engine or the disk has done its
//! part. Each topic has its file: playback, the playlist, tags, and the rest
//! of the program.

mod playback;
mod playlist;
mod program;
mod showing;
mod tags;

use super::Player;
use crate::audio::Status;
use crate::format;
use crate::playlist::{Entry, Location};
use commands::{Command, Track, Which};
use gpui_kit::*;
use outside::{Answer, Call, Show};
use serde_json::{Map, Value};
use showing::{STEP, Slow, Step};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// How long an answer waits for the engine at the most: a slow station then
/// answers as "connecting".
const PATIENCE: Duration = Duration::from_secs(5);

/// A track on its way into the engine, which has neither opened it nor
/// refused it yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Loading {
    /// To play.
    Play,
    /// Paused where it was at Quit (spec 9). A command waits for it: "play"
    /// right after a start goes on from there.
    Resume,
}

/// What an answer waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Until {
    Opened,
    Status(Status),
}

/// How a command that was begun is answered.
enum Reply {
    Now(Value),
    /// When the engine has done its part: with how it plays then.
    When(Until),
    /// When work off the window's thread is done.
    Later(Receiver<Answer>),
    /// When that work is done and then the engine has done its part: what was
    /// told, with how it plays then.
    Played(Receiver<Answer>),
    /// The second half of `Played`.
    Playing(Value),
}

/// What the main loop does for a command, since the player can't: bring the
/// window up, or quit once the answer is on its way.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Wants {
    pub show: bool,
    pub quit: bool,
}

/// The callers whose command is not done yet.
#[derive(Default)]
pub struct Callers {
    /// Came while the window couldn't be reached: they wait for the next
    /// look, so their callers are answered and not left to time out.
    unreached: Vec<Call<Command>>,
    /// Not begun: the player is still loading its last track.
    queued: Vec<(Call<Command>, Instant)>,
    /// Begun, not answered.
    begun: Vec<(Call<Command>, Reply, Instant)>,
    /// Told with `--slow`, under way: the commands after it wait, so all are
    /// carried out in the order they came.
    slow: Option<Slow>,
}

impl Callers {
    /// `serve` in the window `handle`. The system holds a window for a
    /// moment while its menu is open or, on Windows, while its frame is
    /// dragged, and an update can't reach it then: what came waits for the
    /// next look instead of being dropped unanswered.
    pub fn serve_through(
        &mut self,
        handle: AnyWindowHandle,
        player: &Entity<Player>,
        calls: Vec<Call<Command>>,
        cx: &mut impl AppContext,
    ) -> Wants {
        let mut waiting = std::mem::take(&mut self.unreached);
        waiting.extend(calls);
        let mut waiting = Some(waiting);
        let served = handle.update(cx, |_, window, cx| {
            let calls = waiting.take().unwrap_or_default();
            player.update(cx, |player, cx| self.serve(calls, player, window, cx))
        });
        match served {
            Ok(wants) => wants,
            Err(_) => {
                self.unreached = waiting.take().unwrap_or_default();
                Wants::default()
            }
        }
    }

    /// Carry out what came and answer whoever can be answered. The main loop
    /// calls it on every look.
    pub fn serve(
        &mut self,
        calls: Vec<Call<Command>>,
        player: &mut Player,
        window: &mut Window,
        cx: &mut Context<Player>,
    ) -> Wants {
        self.serve_at(Instant::now(), calls, player, window, cx)
    }

    /// `serve` as of `now`, so a test needn't sit out the waits.
    pub(crate) fn serve_at(
        &mut self,
        now: Instant,
        calls: Vec<Call<Command>>,
        player: &mut Player,
        window: &mut Window,
        cx: &mut Context<Player>,
    ) -> Wants {
        let mut wants = Wants::default();
        for call in calls {
            match call.command.fault() {
                Some(why) => call.answer(Answer::Misunderstood(why.into())),
                None => self.queued.push((call, now)),
            }
        }
        let ready = player.loading != Some(Loading::Resume)
            || self
                .queued
                .first()
                .is_some_and(|(_, since)| now.duration_since(*since) > PATIENCE);
        while ready && self.slow.is_none() && !self.queued.is_empty() {
            let (call, _) = self.queued.remove(0);
            if call.show != Show::No && showing::shows(&call.command) {
                wants.show = true;
                player.show_part(&call.command, window, cx);
            }
            if call.show == Show::Slow && showing::slows(&call.command) {
                self.slow = Some(Slow {
                    call,
                    step: Step::LeadIn(now + STEP),
                });
            } else {
                // The wait for the engine counts from here, not from when the
                // command arrived: it may have been held behind others.
                self.begin(call, now, &mut wants, player, window, cx);
            }
        }
        if let Some(slow) = self.slow.take() {
            self.slow = self.go_on_slowly(slow, now, &mut wants, player, window, cx);
        }
        for (call, reply, since) in std::mem::take(&mut self.begun) {
            match reply {
                Reply::Now(told) => call.answer(Answer::Done(told)),
                Reply::When(until)
                    if player.has_done(until) || now.duration_since(since) > PATIENCE =>
                {
                    let answer = player.when_done(until);
                    call.answer(answer);
                }
                Reply::Later(answers) => match answers.try_recv() {
                    Ok(answer) => call.answer(answer),
                    Err(TryRecvError::Empty) => {
                        self.begun.push((call, Reply::Later(answers), since));
                    }
                    Err(TryRecvError::Disconnected) => call.answer(dropped()),
                },
                Reply::Played(answers) => match answers.try_recv() {
                    Ok(Answer::Done(told)) => self.begun.push((call, Reply::Playing(told), now)),
                    Ok(answer) => call.answer(answer),
                    Err(TryRecvError::Empty) => {
                        self.begun.push((call, Reply::Played(answers), since));
                    }
                    Err(TryRecvError::Disconnected) => call.answer(dropped()),
                },
                Reply::Playing(mut told)
                    if player.has_done(Until::Opened) || now.duration_since(since) > PATIENCE =>
                {
                    told["playing"] = Value::Object(player.playing());
                    call.answer(Answer::Done(told));
                }
                waiting => self.begun.push((call, waiting, since)),
            }
        }
        wants
    }

    fn begin(
        &mut self,
        call: Call<Command>,
        since: Instant,
        wants: &mut Wants,
        player: &mut Player,
        window: &mut Window,
        cx: &mut Context<Player>,
    ) {
        match player.carry_out(&call.command, call.show == Show::Slow, wants, window, cx) {
            Ok(reply) => {
                if call.show != Show::No {
                    player.show_change(&call.command);
                }
                self.begun.push((call, reply, since));
            }
            Err(reason) => call.answer(Answer::Failed(reason)),
        }
    }

    /// The next step of a slow command, and what is left of it.
    fn go_on_slowly(
        &mut self,
        slow: Slow,
        now: Instant,
        wants: &mut Wants,
        player: &mut Player,
        window: &mut Window,
        cx: &mut Context<Player>,
    ) -> Option<Slow> {
        let Slow { call, step } = slow;
        match step {
            Step::LeadIn(at) if now < at => Some(Slow {
                call,
                step: Step::LeadIn(at),
            }),
            Step::LeadIn(_) => {
                let from = player.sliders();
                self.begin(call, now, wants, player, window, cx);
                let to = player.sliders();
                let (call, reply, _) = self.begun.pop_if(|_| from != to)?;
                player.put_sliders(from, cx);
                Some(Slow {
                    call,
                    step: Step::Glide {
                        from,
                        to,
                        started: now,
                        reply,
                    },
                })
            }
            Step::Glide {
                from,
                to,
                started,
                reply,
            } => {
                let part = now.duration_since(started).as_secs_f32() / STEP.as_secs_f32();
                if part >= 1. {
                    player.put_sliders(to, cx);
                    self.begun.push((call, reply, now));
                    return None;
                }
                player.put_sliders(from.toward(to, part), cx);
                Some(Slow {
                    call,
                    step: Step::Glide {
                        from,
                        to,
                        started,
                        reply,
                    },
                })
            }
        }
    }
}

impl Player {
    /// Begin a command: how it is answered, or why it can't be done.
    fn carry_out(
        &mut self,
        command: &Command,
        slow: bool,
        wants: &mut Wants,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Reply, String> {
        match command {
            Command::State => Ok(Reply::Now(self.state())),
            Command::Play(None) => self.go_on(cx),
            Command::Play(Some(track)) => {
                let index = self.find(*track)?;
                self.start(index, crate::playlist::Advance::User);
                cx.notify();
                Ok(Reply::When(Until::Opened))
            }
            Command::Pause => self.pause_as_told(cx),
            Command::Stop => {
                self.stop(cx);
                Ok(Reply::When(Until::Status(Status::Stopped)))
            }
            Command::Next => {
                self.need_tracks()?;
                self.next(cx);
                Ok(Reply::When(Until::Opened))
            }
            Command::Previous => self.previous_as_told(cx),
            Command::Seek(seek) => self.seek_as_told(*seek, cx),
            Command::Volume(volume) => Ok(self.volume_as_told(*volume, cx)),
            Command::Balance(balance) => {
                self.balance_to(*balance, cx);
                Ok(Reply::Now(
                    serde_json::json!({ "balance": self.balance_words() }),
                ))
            }
            Command::Shuffle(on) => Ok(self.shuffle_as_told(*on, cx)),
            Command::Repeat(repeat) => Ok(self.repeat_as_told(*repeat, cx)),
            Command::List(listing) => self.list(listing, cx),
            Command::Genres => Ok(Reply::Now(self.genres())),
            Command::Add { what, before, play } => self.add_as_told(what, *before, *play, slow, cx),
            Command::Remove(removal) => self.remove_as_told(removal, cx),
            Command::Move { tracks, before } => self.move_as_told(tracks, *before, cx),
            Command::Sort(by) => Ok(self.sort_as_told(*by, cx)),
            Command::Mix => Ok(self.mix(cx)),
            Command::Reverse => Ok(self.reverse(cx)),
            Command::Select(selection) => self.select_as_told(selection, cx),
            Command::Queue { tracks, on } => self.queue_as_told(tracks, *on, cx),
            Command::OpenList(file) => self.open_list_as_told(file, cx),
            Command::SaveList(file) => self.save_list_as_told(file, cx),
            Command::DeleteFiles(tracks) => self.delete_as_told(tracks, cx),
            Command::Reveal(tracks) => self.reveal_as_told(tracks, cx),
            Command::Tags { tracks, cover } => self.tags_as_told(tracks, cover.as_deref(), cx),
            Command::SetTags(change) => self.set_tags_as_told(change, cx),
            Command::FindInfo(tracks) => self.find_info_as_told(tracks, cx),
            Command::Equalizer(curve) => Ok(self.equalizer_as_told(*curve, cx)),
            Command::Preset(preset) => self.preset_as_told(preset, cx),
            Command::Settings => Ok(Reply::Now(self.settings_told(cx))),
            Command::Set { name, value } => self.set_as_told(name, value, window, cx),
            Command::Show(part) => self.show_as_told(part.as_ref(), wants, window, cx),
            Command::Hide(section) => Ok(self.hide_as_told(*section, window, cx)),
            Command::Minimize => {
                window.minimize_window();
                Ok(Reply::Now(serde_json::json!({ "window": "minimized" })))
            }
            Command::Quit => {
                self.may_quit(cx)?;
                wants.quit = true;
                Ok(Reply::Now(serde_json::json!({ "quitting": true })))
            }
            Command::Update(update) => self.update_as_told(*update, cx),
        }
    }

    fn need_tracks(&self) -> Result<(), String> {
        if self.playlist.is_empty() {
            Err("The playlist is empty.".into())
        } else {
            Ok(())
        }
    }

    /// Where the track a caller named is in the playlist.
    fn find(&self, track: Track) -> Result<usize, String> {
        self.need_tracks()?;
        let count = self.playlist.len();
        match track {
            Track::Current => self
                .playlist
                .current()
                .map(|(index, _)| index)
                .ok_or_else(|| "No track is current: name one, or say \"play\".".into()),
            Track::Place(place) if place <= count => Ok(place - 1),
            Track::Place(place) => Err(format!(
                "There is no track {place}: the playlist has {count}."
            )),
            Track::Id(id) => self
                .playlist
                .index_of(id)
                .ok_or_else(|| format!("No track t{id} is in the playlist.")),
        }
    }

    /// Where the tracks a caller named are, each once, in the order named.
    fn find_all(&self, named: &[Which]) -> Result<Vec<usize>, String> {
        self.need_tracks()?;
        let count = self.playlist.len();
        let mut found = Vec::new();
        for which in named {
            match *which {
                Which::One(track) => found.push(self.find(track)?),
                Which::Places(from, to) if to <= count => found.extend(from - 1..to),
                Which::Places(_, to) => {
                    return Err(format!("There is no track {to}: the playlist has {count}."));
                }
                Which::Selected => {
                    let selected: Vec<usize> = (0..count)
                        .filter(|&index| self.playlist.entries()[index].selected)
                        .collect();
                    if selected.is_empty() {
                        return Err("No track is selected.".into());
                    }
                    found.extend(selected);
                }
                Which::All => found.extend(0..count),
            }
        }
        let mut seen = std::collections::HashSet::new();
        found.retain(|index| seen.insert(*index));
        Ok(found)
    }

    /// The ids of the tracks a caller named.
    fn find_ids(&self, named: &[Which]) -> Result<Vec<u64>, String> {
        Ok(self
            .find_all(named)?
            .into_iter()
            .map(|index| self.playlist.entries()[index].id())
            .collect())
    }

    /// What every answer says about a track.
    fn about_track(&self, index: Option<usize>, entry: &Entry) -> Map<String, Value> {
        let mut about = Map::new();
        about.insert("id".into(), format!("t{}", entry.id()).into());
        // A track taken out of the list plays on without a place.
        if let Some(index) = index {
            about.insert("place".into(), (index + 1).into());
        }
        about.insert("name".into(), entry.name().into());
        let meta = &entry.meta;
        for (key, tag) in [
            ("artist", &meta.artist),
            ("title", &meta.title),
            ("album", &meta.album),
        ] {
            if let Some(tag) = tag {
                about.insert(key.into(), tag.as_str().into());
            }
        }
        if let Some(about_more) = &meta.about {
            if let Some(genre) = &about_more.genre {
                about.insert("genre".into(), genre.as_str().into());
            }
            if let Some(year) = &about_more.year {
                about.insert("year".into(), year.as_str().into());
            }
            if let Some(bpm) = about_more.bpm {
                about.insert("bpm".into(), bpm.into());
            }
        }
        if let Some(length) = meta.duration {
            about.insert("length".into(), format::duration(length).into());
        }
        let key = match entry.location {
            Location::File(_) => "file",
            Location::Url(_) => "address",
        };
        about.insert(key.into(), entry.location.full().into());
        about
    }

    fn has_done(&self, until: Until) -> bool {
        match until {
            Until::Opened => self.loading.is_none(),
            Until::Status(status) => self.engine.status() == status,
        }
    }

    /// The answer to a command that waited for the engine.
    fn when_done(&self, until: Until) -> Answer {
        if until == Until::Opened
            && let Some(error) = &self.error
        {
            return Answer::Failed(error.clone());
        }
        Answer::Done(Value::Object(self.playing()))
    }
}

fn dropped() -> Answer {
    Answer::Failed("The player dropped the work before it was done.".into())
}

/// A job off the window's thread whose answer comes later: what it gives
/// `told` goes to the caller.
fn later(work: impl FnOnce(std::sync::mpsc::Sender<Answer>)) -> Reply {
    Reply::Later(answers_of(work))
}

fn answers_of(work: impl FnOnce(std::sync::mpsc::Sender<Answer>)) -> Receiver<Answer> {
    let (told, answers) = std::sync::mpsc::channel();
    work(told);
    answers
}
