//! The app's side: a thread listens, a thread per caller reads the commands,
//! and the app's main loop takes them from [`Door::calls`] when it looks. A
//! command whose caller doesn't wait becomes a job, which the app never knows:
//! its answer is kept here until the app ends.

use crate::channel::Listener;
use crate::wire::{self, Answer, Message, Order, Show};
use serde::de::DeserializeOwned;
use serde_json::json;
use std::io::{self, BufReader, Read, Write};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Where commands come in. It stays open until the app ends.
pub struct Door<C> {
    calls: Receiver<Call<C>>,
}

/// A command and the caller that waits for its answer.
pub struct Call<C> {
    pub command: C,
    pub show: Show,
    answer: Sender<Answer>,
}

impl<C> Call<C> {
    /// A call, and where its answer arrives.
    pub fn new(command: C) -> (Call<C>, Receiver<Answer>) {
        Call::showing(command, Show::No)
    }

    pub fn showing(command: C, show: Show) -> (Call<C>, Receiver<Answer>) {
        let (answer, answers) = channel();
        (
            Call {
                command,
                show,
                answer,
            },
            answers,
        )
    }

    pub fn answer(self, answer: Answer) {
        // A caller that gave up waiting needs no answer.
        let _ = self.answer.send(answer);
    }
}

/// The commands nobody waits for: their answers, none while they run. A
/// job's number is its place, from 1.
#[derive(Clone, Default)]
struct Jobs(Arc<Mutex<Vec<Option<Answer>>>>);

impl Jobs {
    /// Keep the answer once it comes; what the caller is told now.
    fn begin(&self, answers: Receiver<Answer>) -> Answer {
        let number = {
            let mut jobs = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            jobs.push(None);
            jobs.len()
        };
        let jobs = self.clone();
        std::thread::spawn(move || {
            let answer = wait_for(&answers);
            let mut jobs = jobs.0.lock().unwrap_or_else(PoisonError::into_inner);
            jobs[number - 1] = Some(answer);
        });
        Answer::Done(json!({ "job": number }))
    }

    fn ask(&self, number: u64) -> Answer {
        let jobs = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let job = usize::try_from(number)
            .ok()
            .and_then(|number| jobs.get(number.checked_sub(1)?));
        match job {
            None => Answer::Failed(format!(
                "There is no job {number}: the app forgets its jobs when it quits."
            )),
            Some(None) => Answer::Done(json!({ "job": number, "running": true })),
            Some(Some(answer)) => answer.clone(),
        }
    }
}

fn wait_for(answers: &Receiver<Answer>) -> Answer {
    answers
        .recv()
        .unwrap_or_else(|_| Answer::Failed("The app closed before it answered.".into()))
}

impl<C: DeserializeOwned + Send + 'static> Door<C> {
    /// Listen under `id`, see [`crate::App::id`].
    pub fn open(id: &str) -> io::Result<Door<C>> {
        let mut listener = Listener::open(id)?;
        let (sender, calls) = channel();
        let jobs = Jobs::default();
        std::thread::Builder::new()
            .name("outside-door".into())
            .spawn(move || {
                loop {
                    let Ok(stream) = listener.accept() else {
                        // Out of handles or memory: the next try may do.
                        std::thread::sleep(Duration::from_secs(1));
                        continue;
                    };
                    let (sender, jobs) = (sender.clone(), jobs.clone());
                    let _ = std::thread::Builder::new()
                        .name("outside-caller".into())
                        .spawn(move || serve(&stream, &stream, &sender, &jobs));
                }
            })?;
        Ok(Door { calls })
    }

    /// Every command that came since the last look, in order.
    pub fn calls(&self) -> Vec<Call<C>> {
        self.calls.try_iter().collect()
    }
}

/// Take commands from one caller until it leaves.
fn serve<C: DeserializeOwned>(
    reading: impl Read,
    mut writing: impl Write,
    calls: &Sender<Call<C>>,
    jobs: &Jobs,
) {
    let mut reading = BufReader::new(reading);
    while let Ok(Some(message)) = wire::receive::<Message<C>>(&mut reading) {
        let hand_over = |order: Order<C>| {
            let (call, answers) = Call::showing(order.command, order.show);
            calls.send(call).ok().map(|()| answers)
        };
        let answer = match message {
            Ok(Message::Do(order)) => match hand_over(order) {
                Some(answers) => wait_for(&answers),
                None => return,
            },
            Ok(Message::Begin(order)) => match hand_over(order) {
                Some(answers) => jobs.begin(answers),
                None => return,
            },
            Ok(Message::Job(number)) => jobs.ask(number),
            Err(e) => Answer::Misunderstood(format!("The app can't read this command: {e}")),
        };
        if wire::send(&mut writing, &answer).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_caller_is_answered_line_by_line_and_a_bad_line_doesnt_end_it() {
        let (sender, calls) = channel::<Call<u32>>();
        let app = std::thread::spawn(move || {
            for call in calls {
                let doubled = call.command * 2;
                let slow = call.show == Show::Slow;
                call.answer(Answer::Done(json!([doubled, slow])));
            }
        });
        let mut written = Vec::new();
        serve(
            &b"{\"do\":{\"command\":21}}\n\"what\"\n{\"do\":{\"command\":4,\"show\":\"slow\"}}\n"[..],
            &mut written,
            &sender,
            &Jobs::default(),
        );
        drop(sender);
        app.join().expect("the app's side");
        let lines: Vec<&str> = std::str::from_utf8(&written)
            .expect("text")
            .lines()
            .collect();
        assert_eq!(lines[0], r#"{"done":[42,false]}"#);
        assert!(lines[1].starts_with(r#"{"misunderstood":"The app can't read"#));
        assert_eq!(lines[2], r#"{"done":[8,true]}"#);
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn a_dropped_call_and_a_closed_app_leave_no_caller_waiting() {
        let (sender, calls) = channel::<Call<u32>>();
        let app = std::thread::spawn(move || drop(calls.recv()));
        let mut written = Vec::new();
        serve(
            &b"{\"do\":{\"command\":1}}\n{\"do\":{\"command\":2}}\n"[..],
            &mut written,
            &sender,
            &Jobs::default(),
        );
        app.join().expect("the app's side");
        let text = String::from_utf8(written).expect("text");
        assert_eq!(
            text,
            "{\"failed\":\"The app closed before it answered.\"}\n"
        );
    }

    #[test]
    fn a_job_is_answered_at_once_and_keeps_its_answer() {
        let (sender, calls) = channel::<Call<u32>>();
        let jobs = Jobs::default();
        let say = |line: &str| {
            let mut written = Vec::new();
            serve(line.as_bytes(), &mut written, &sender, &jobs);
            String::from_utf8(written).expect("text")
        };
        assert_eq!(
            say("{\"begin\":{\"command\":21}}\n"),
            "{\"done\":{\"job\":1}}\n"
        );
        assert_eq!(
            say("{\"job\":1}\n"),
            "{\"done\":{\"job\":1,\"running\":true}}\n"
        );
        calls
            .recv()
            .expect("the command came")
            .answer(Answer::Done(json!(42)));
        let mut told = String::new();
        for _ in 0..200 {
            told = say("{\"job\":1}\n");
            if !told.contains("running") {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(told, "{\"done\":42}\n");
        assert_eq!(say("{\"job\":1}\n"), told, "asked again, told again");
        for unknown in ["0", "2"] {
            assert!(say(&format!("{{\"job\":{unknown}}}\n")).contains("There is no job"));
        }
    }

    #[test]
    fn an_answer_to_a_caller_that_left_is_dropped() {
        let (call, answers) = Call::new(1);
        drop(answers);
        call.answer(Answer::Failed("too late".into()));
    }
}
