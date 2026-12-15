//! A radio station on 127.0.0.1, for the tests and the `stream` scenario:
//! it serves a sound file as an endless ICY stream with its name, bitrate
//! and changing titles, so internet radio is checked without the network.

use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What a station serves.
#[derive(Clone)]
pub struct Programme {
    /// The sound: `head` bytes sent once (a WAV header), then the rest
    /// round and round.
    pub audio: Vec<u8>,
    pub head: usize,
    pub content_type: &'static str,
    pub name: String,
    pub kbps: u32,
    /// Titles in turn, one per `title_every` bytes of sound.
    pub titles: Vec<String>,
    pub title_every: usize,
    /// The first connection ends after this many bytes of sound, as a
    /// station's does when its source restarts.
    pub drop_first_after: Option<usize>,
    /// After that, the station is down this long: a connection gets "503
    /// Service Unavailable".
    pub down_for: Duration,
}

/// Bytes of sound between two ICY metadata blocks.
const METAINT: usize = 8192;

pub struct Station {
    address: String,
    port: u16,
    stop: Arc<AtomicBool>,
    #[cfg(test)]
    connections: Arc<AtomicUsize>,
}

impl Station {
    pub fn start(programme: Programme) -> std::io::Result<Station> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let connections = Arc::new(AtomicUsize::new(0));
        let (thread_stop, thread_count) = (stop.clone(), connections.clone());
        let programme = Arc::new(programme);
        let dropped_at = Arc::new(Mutex::new(None));
        std::thread::Builder::new()
            .name("bitstream-test-station".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if thread_stop.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let number = thread_count.fetch_add(1, Ordering::AcqRel);
                    let programme = programme.clone();
                    let stop = thread_stop.clone();
                    let dropped_at = dropped_at.clone();
                    let _ = std::thread::Builder::new()
                        .name("bitstream-test-listener".into())
                        .spawn(move || serve(stream, &programme, number, &dropped_at, &stop));
                }
            })?;
        Ok(Station {
            address: format!("http://127.0.0.1:{port}/live"),
            port,
            stop,
            #[cfg(test)]
            connections,
        })
    }

    /// The station's address.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// How many times a player has connected.
    #[cfg(test)]
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Acquire)
    }
}

impl Drop for Station {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // The listener waits in accept(): one more connection wakes it.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// One listener: the headers, then the sound with a metadata block after
/// every METAINT bytes when the player asked for them. `dropped_at`: when
/// the first connection ended.
fn serve(
    stream: TcpStream,
    programme: &Programme,
    number: usize,
    dropped_at: &Mutex<Option<Instant>>,
    stop: &AtomicBool,
) {
    let first = number == 0;
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(clone) => clone,
        Err(_) => return,
    });
    let mut wants_icy = false;
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
        if line.trim().is_empty() {
            break;
        }
        if line.to_ascii_lowercase().starts_with("icy-metadata:") && line.contains('1') {
            wants_icy = true;
        }
        line.clear();
    }
    let mut out = stream;
    let down = dropped_at
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some_and(|at| at.elapsed() < programme.down_for);
    if down {
        let _ = out.write_all(b"HTTP/1.0 503 Service Unavailable\r\n\r\n");
        let _ = out.shutdown(Shutdown::Write);
        return;
    }
    let mut headers = format!(
        "HTTP/1.0 200 OK\r\nContent-Type: {}\r\nicy-name: {}\r\nicy-br: {}\r\n",
        programme.content_type, programme.name, programme.kbps
    );
    if wants_icy {
        headers.push_str(&format!("icy-metaint: {METAINT}\r\n"));
    }
    headers.push_str("\r\n");
    if out.write_all(headers.as_bytes()).is_err() {
        return;
    }
    let body = &programme.audio[programme.head..];
    let mut sound = programme.audio[..programme.head].to_vec();
    let mut sent = 0usize;
    let mut since_block = 0usize;
    let mut last_title = None;
    let mut at = 0usize;
    while !stop.load(Ordering::Acquire) {
        if sound.is_empty() {
            let take = (body.len() - at).min(4096);
            sound.extend_from_slice(&body[at..at + take]);
            at = (at + take) % body.len().max(1);
        }
        let take = if wants_icy {
            (METAINT - since_block).min(sound.len())
        } else {
            sound.len()
        };
        if out.write_all(&sound[..take]).is_err() {
            return;
        }
        sound.drain(..take);
        sent += take;
        since_block += take;
        if first
            && programme
                .drop_first_after
                .is_some_and(|limit| sent >= limit)
        {
            *dropped_at
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
            let _ = out.shutdown(Shutdown::Write);
            return;
        }
        if wants_icy && since_block == METAINT {
            since_block = 0;
            let index = (sent / programme.title_every.max(1)) % programme.titles.len().max(1);
            let title = programme.titles.get(index);
            let block = match title {
                Some(title) if last_title != Some(index) => {
                    last_title = Some(index);
                    metadata_block(title)
                }
                _ => vec![0],
            };
            if out.write_all(&block).is_err() {
                return;
            }
        }
    }
}

/// The files of `folder` over plain HTTP on 127.0.0.1, for an HLS playlist
/// and its segments; the address of `name` in it.
#[cfg(test)]
pub fn serve_folder(folder: std::path::PathBuf, name: &str) -> std::io::Result<String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    std::thread::Builder::new()
        .name("bitstream-test-files".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let folder = folder.clone();
                let _ = std::thread::Builder::new()
                    .name("bitstream-test-file".into())
                    .spawn(move || serve_file(stream, &folder));
            }
        })?;
    Ok(format!("http://127.0.0.1:{port}/{name}"))
}

/// Answer one request for a file of `folder`, or 404.
#[cfg(test)]
fn serve_file(stream: TcpStream, folder: &std::path::Path) {
    let Ok(clone) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(clone);
    let mut request = String::new();
    if reader.read_line(&mut request).is_err() {
        return;
    }
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
        line.clear();
    }
    let name = request.split_whitespace().nth(1).unwrap_or("/");
    let path = folder.join(name.trim_start_matches('/'));
    let mut out = stream;
    let reply = match std::fs::read(&path) {
        Ok(body) => {
            let mut reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes();
            reply.extend(body);
            reply
        }
        Err(_) => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
    };
    let _ = out.write_all(&reply);
}

/// An ICY metadata block: its length in 16-byte units, then the text padded
/// with zeros.
fn metadata_block(title: &str) -> Vec<u8> {
    let text = format!("StreamTitle='{title}';");
    let units = text.len().div_ceil(16);
    let mut block = vec![units as u8];
    block.extend_from_slice(text.as_bytes());
    block.resize(1 + units * 16, 0);
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn metadata_blocks_are_padded_to_sixteen_bytes() {
        let block = metadata_block("Night Jazz");
        assert_eq!(block[0], 2);
        assert_eq!(block.len(), 33);
        assert!(block.ends_with(&[0, 0]));
        assert_eq!(
            crate::audio::icy::stream_title(&block[1..]).as_deref(),
            Some("Night Jazz")
        );
    }

    #[test]
    fn the_station_answers_with_icy_headers_and_sound() {
        let station = Station::start(Programme {
            audio: vec![7; 100],
            head: 0,
            content_type: "audio/mpeg",
            name: "Test FM".into(),
            kbps: 128,
            titles: vec!["One".into()],
            title_every: 1 << 20,
            drop_first_after: None,
            down_for: Duration::ZERO,
        })
        .unwrap();
        let port = station.address().split(':').nth(2).unwrap();
        let port: u16 = port.trim_end_matches("/live").parse().unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .write_all(b"GET /live HTTP/1.0\r\nIcy-MetaData: 1\r\n\r\n")
            .unwrap();
        let mut reply = vec![0; METAINT + 600];
        stream.read_exact(&mut reply).unwrap();
        let text = String::from_utf8_lossy(&reply);
        assert!(text.starts_with("HTTP/1.0 200 OK"));
        assert!(text.contains("icy-name: Test FM"));
        assert!(text.contains("icy-metaint: 8192"));
        assert!(text.contains("StreamTitle='One';"));
        assert_eq!(station.connections(), 1);
    }
}
