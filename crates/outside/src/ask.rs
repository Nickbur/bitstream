//! The caller's side: one command to the running app and its answer.

use crate::channel;
use crate::wire::{self, Answer};
use serde_json::Value;
use std::io::{self, BufReader, ErrorKind};
use std::sync::mpsc::channel as mpsc;
use std::time::Duration;

/// The app's answer to `command`; none when it isn't running. An app that
/// says nothing for `patience` is an error.
pub(crate) fn ask(id: &str, command: &Value, patience: Duration) -> io::Result<Option<Answer>> {
    let (id, command) = (id.to_string(), command.clone());
    let (done, answers) = mpsc();
    // On a thread of its own: reading a pipe can't be given a time limit.
    std::thread::spawn(move || {
        let _ = done.send(ask_and_wait(&id, &command));
    });
    answers
        .recv_timeout(patience)
        .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()))
}

fn ask_and_wait(id: &str, command: &Value) -> io::Result<Option<Answer>> {
    let stream = match channel::connect(id) {
        Ok(stream) => stream,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    wire::send(&mut &stream, command)?;
    match wire::receive(&mut BufReader::new(&stream))? {
        Some(answer) => Ok(Some(answer?)),
        None => Err(ErrorKind::UnexpectedEof.into()),
    }
}
