//! What goes through the channel: one line of JSON for a command, one for its
//! answer.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, BufRead, ErrorKind, Read, Write};

/// A longer line is not a command or an answer of ours.
const LONGEST: u64 = 16 * 1024 * 1024;

/// What a caller asks of the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Message<C> {
    /// Carry this out and answer when it is done.
    Do(Order<C>),
    /// Carry this out, but answer at once with the number of the job.
    Begin(Order<C>),
    /// What became of a job.
    Job(u64),
}

/// A command and whether the user wants to see it carried out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Order<C> {
    pub command: C,
    #[serde(default)]
    pub show: Show,
}

/// Whether a command brings the app's window up (ai-control.md §4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Show {
    /// The window stays where it is.
    #[default]
    No,
    /// `--show`: the window comes up with the part the command is about.
    Yes,
    /// `--slow`: the same, and the change happens step by step.
    Slow,
}

/// What became of a command. The console program prints it as it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Answer {
    /// It was done: how things are now, or what was asked for.
    Done(Value),
    /// It wasn't, and why, in words an agent can pass on.
    Failed(String),
    /// The words are no command of the app.
    Misunderstood(String),
}

pub(crate) fn send(stream: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}

/// The next message; none when the other side is gone. The outer error is
/// the channel's, the inner one a line that is no `T`.
pub(crate) fn receive<T: DeserializeOwned>(
    stream: &mut impl BufRead,
) -> io::Result<Option<serde_json::Result<T>>> {
    let mut line = Vec::new();
    match stream.take(LONGEST).read_until(b'\n', &mut line) {
        Ok(_) => {}
        // Windows says so when the other end of a pipe closes.
        Err(e) if e.kind() == ErrorKind::BrokenPipe => return Ok(None),
        Err(e) => return Err(e),
    }
    if line.is_empty() {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(serde_json::from_slice(&line)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_message_is_one_line_and_comes_back_the_same() {
        let answers = [
            Answer::Done(json!({"title": "Київ\nRain", "volume": 35})),
            Answer::Failed("Nothing plays.".into()),
            Answer::Misunderstood("There is no command \"dance\".".into()),
        ];
        let mut bytes = Vec::new();
        for answer in &answers {
            send(&mut bytes, answer).expect("a vector takes everything");
        }
        assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 3);
        let mut stream = &bytes[..];
        for answer in answers {
            let read = receive::<Answer>(&mut stream).expect("a whole line");
            assert_eq!(read.expect("a message").expect("an answer"), answer);
        }
        assert!(receive::<Answer>(&mut stream).expect("the end").is_none());
    }

    #[test]
    fn half_a_line_is_an_error_and_a_foreign_line_is_named_as_such() {
        let cut = receive::<Answer>(&mut &br#"{"done": 1"#[..]);
        assert_eq!(cut.unwrap_err().kind(), ErrorKind::UnexpectedEof);
        let foreign = receive::<Answer>(&mut &b"GET / HTTP/1.1\r\n"[..]);
        assert!(foreign.expect("a line").expect("a message").is_err());
    }

    #[test]
    fn the_keys_an_agent_reads_stay_as_they_are() {
        let text = |answer: &Answer| serde_json::to_string(answer).expect("plain data");
        assert_eq!(
            text(&Answer::Done(json!({"volume": 35}))),
            r#"{"done":{"volume":35}}"#
        );
        assert_eq!(text(&Answer::Failed("no".into())), r#"{"failed":"no"}"#);
        assert_eq!(
            text(&Answer::Misunderstood("what".into())),
            r#"{"misunderstood":"what"}"#
        );
    }
}
