//! What the lookup's clients share over HTTPS: the client with the name
//! MusicBrainz and the Cover Art Archive ask programs to send, how long a
//! busy service asks to wait, and why a request failed.

use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use std::fmt;
use std::io::Read;
use std::time::Duration;

/// No search answer comes near this many bytes.
pub const MOST_TEXT: u64 = 16 * 1024 * 1024;

/// Why an answer's body couldn't be taken.
#[derive(Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The connection gave way while it came.
    Broken(String),
    /// It is larger than the most bytes taken: a part of it is no answer.
    TooLong(u64),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::Broken(why) => f.write_str(why),
            Trouble::TooLong(most) => write!(f, "it is larger than {} MB", most / (1024 * 1024)),
        }
    }
}

/// The body of an answer of at most `most` bytes.
pub fn body(response: Response, most: u64) -> Result<Vec<u8>, Trouble> {
    let mut body = Vec::new();
    response
        .take(most + 1)
        .read_to_end(&mut body)
        .map_err(|error| Trouble::Broken(error.to_string()))?;
    if body.len() as u64 > most {
        return Err(Trouble::TooLong(most));
    }
    Ok(body)
}

/// [`body`] as text.
pub fn text(response: Response, most: u64) -> Result<String, Trouble> {
    body(response, most).map(|body| String::from_utf8_lossy(&body).into_owned())
}

/// The HTTP client the updater brings (`reqwest`), under Bitstream's name.
pub fn client(timeout: Duration) -> reqwest::Result<Client> {
    // The services and the archive's redirects are all https. A test's server
    // on this machine speaks plain http.
    client_with(timeout, !cfg!(test))
}

fn client_with(timeout: Duration, https_only: bool) -> reqwest::Result<Client> {
    let agent = format!(
        "Bitstream/{} ( https://burakov.net )",
        env!("CARGO_PKG_VERSION")
    );
    Client::builder()
        .user_agent(agent)
        .timeout(timeout)
        .https_only(https_only)
        .build()
}

/// Whether the answer means "not now": too many requests, or a server that
/// is out for a moment.
pub fn is_busy(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

/// How long a busy service asks to wait, when it says so in seconds.
pub fn retry_after(response: &Response) -> Option<Duration> {
    response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
}

/// Why a request failed, in a few plain words.
pub fn describe(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "it didn't answer in time".to_string()
    } else if error.is_connect() {
        "no connection".to_string()
    } else {
        error.to_string()
    }
}

/// A server on this machine that gives each connection the next of
/// `answers` and hands back what was asked: the request lines.
#[cfg(test)]
pub fn serve(answers: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let served = std::thread::spawn(move || {
        let mut asked = Vec::new();
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            asked.push(lines.next().unwrap().unwrap());
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            stream.write_all(&answer).unwrap();
        }
        asked
    });
    (address, served)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_answer_says_how_long_to_wait() {
        let (address, served) = serve(vec![
            b"HTTP/1.1 503 Busy\r\nRetry-After: 7\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ]);
        let client = client(Duration::from_secs(5)).unwrap();
        let busy = client.get(&address).send().unwrap();
        assert!(is_busy(busy.status()));
        assert_eq!(retry_after(&busy), Some(Duration::from_secs(7)));
        let fine = client.get(&address).send().unwrap();
        assert!(!is_busy(fine.status()));
        assert_eq!(retry_after(&fine), None);
        served.join().unwrap();
    }

    #[test]
    fn outside_tests_plain_http_is_refused() {
        let client = client_with(Duration::from_secs(5), true).unwrap();
        let refused = client.get("http://127.0.0.1:9/").send().unwrap_err();
        assert!(refused.is_builder(), "{refused:?}");
    }

    #[test]
    fn an_answer_past_the_limit_is_an_error_and_not_cut_short() {
        let answer =
            || b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nabcde".to_vec();
        let (address, served) = serve(vec![answer(), answer()]);
        let client = client(Duration::from_secs(5)).unwrap();
        let ask = || client.get(&address).send().unwrap();
        assert_eq!(text(ask(), 5).as_deref(), Ok("abcde"));
        assert_eq!(text(ask(), 4), Err(Trouble::TooLong(4)));
        assert_eq!(
            Trouble::TooLong(MOST_TEXT).to_string(),
            "it is larger than 16 MB"
        );
        served.join().unwrap();
    }

    #[test]
    fn a_failed_request_is_told_in_plain_words() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", free.local_addr().unwrap());
        // Nobody accepts, so nothing is ever answered.
        let silent = client(Duration::from_millis(200)).unwrap().get(&address);
        assert_eq!(
            describe(&silent.send().unwrap_err()),
            "it didn't answer in time"
        );
        let wrong = client(Duration::from_secs(5)).unwrap().get("nowhere");
        assert!(describe(&wrong.send().unwrap_err()).contains("builder error"));
    }
}
