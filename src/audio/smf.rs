//! Standard MIDI Files (spec 10): types 0, 1 and 2, the RIFF `RMID` wrapper
//! of `.rmi` files, and the `@T` title lines of karaoke `.kar` files. The
//! events come out in time order, each at its second from the start, after
//! the tempo map; FluidSynth only sounds them.

/// A MIDI message, as the synthesizer takes it.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    NoteOn {
        channel: u8,
        key: u8,
        velocity: u8,
    },
    NoteOff {
        channel: u8,
        key: u8,
    },
    KeyPressure {
        channel: u8,
        key: u8,
        value: u8,
    },
    Control {
        channel: u8,
        number: u8,
        value: u8,
    },
    Program {
        channel: u8,
        program: u8,
    },
    ChannelPressure {
        channel: u8,
        value: u8,
    },
    /// 0 to 16383, 8192 in the middle.
    PitchBend {
        channel: u8,
        value: u16,
    },
    /// The bytes between F0 and F7.
    SysEx(Vec<u8>),
}

impl Message {
    /// A note starts here: when a seek replays the messages before its
    /// target, notes are left out and everything else is sent.
    pub fn is_note(&self) -> bool {
        matches!(
            self,
            Message::NoteOn { .. } | Message::NoteOff { .. } | Message::KeyPressure { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Seconds from the start.
    pub at: f64,
    pub message: Message,
}

/// A parsed file: its events in order and the texts it carries, as bytes
/// in whatever encoding the file used.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub events: Vec<Event>,
    /// When the last message is sent.
    pub length: f64,
    /// The first `@T` line of a karaoke file, else the first track's name.
    pub title: Option<Vec<u8>>,
    /// The second `@T` line of a karaoke file.
    pub artist: Option<Vec<u8>>,
    pub copyright: Option<Vec<u8>>,
}

/// Microseconds per quarter note until a tempo event says otherwise.
const DEFAULT_TEMPO: u32 = 500_000;

/// Something read from a track before the tempo map turns ticks into
/// seconds.
enum Item {
    Message(Message),
    Tempo(u32),
    Name(Vec<u8>),
    Text(Vec<u8>),
    Copyright(Vec<u8>),
}

struct Timed {
    tick: u64,
    track: usize,
    item: Item,
}

/// The file inside an `.rmi` RIFF wrapper, or the bytes as they are.
fn unwrap_riff(data: &[u8]) -> &[u8] {
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"RMID" {
        return data;
    }
    let mut at = 12;
    while at + 8 <= data.len() {
        let size = u32::from_le_bytes(data[at + 4..at + 8].try_into().expect("4 bytes")) as usize;
        let body = at + 8;
        if &data[at..at + 4] == b"data" {
            return &data[body..data.len().min(body + size)];
        }
        // RIFF chunks are padded to an even size.
        at = body + size + (size & 1);
    }
    data
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    fn bytes(&mut self, count: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(count)?;
        let slice = self.data.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    /// A variable-length quantity: seven bits a byte, the top bit set on
    /// all but the last, four bytes at most.
    fn number(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for _ in 0..4 {
            let byte = self.byte()?;
            value = (value << 7) | u64::from(byte & 0x7F);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
}

/// One track's events with their ticks. A track cut short keeps what came
/// before the cut, as players do.
fn read_track(data: &[u8], track: usize, out: &mut Vec<Timed>) -> u64 {
    let mut reader = Reader { data, at: 0 };
    let mut tick = 0u64;
    let mut running: Option<u8> = None;
    while let Some(delta) = reader.number() {
        tick += delta;
        let Some(first) = reader.byte() else { break };
        let status = if first & 0x80 != 0 {
            first
        } else {
            // Running status: the byte is the first data byte.
            reader.at -= 1;
            match running {
                Some(status) => status,
                None => break,
            }
        };
        let item = match status {
            0xFF => {
                running = None;
                let (Some(kind), Some(len)) = (reader.byte(), reader.number()) else {
                    break;
                };
                let Some(body) = reader.bytes(len as usize) else {
                    break;
                };
                match kind {
                    0x2F => break,
                    0x51 if body.len() == 3 => Some(Item::Tempo(
                        u32::from(body[0]) << 16 | u32::from(body[1]) << 8 | u32::from(body[2]),
                    )),
                    0x01 => Some(Item::Text(body.to_vec())),
                    0x02 => Some(Item::Copyright(body.to_vec())),
                    0x03 => Some(Item::Name(body.to_vec())),
                    _ => None,
                }
            }
            0xF0 | 0xF7 => {
                running = None;
                let Some(len) = reader.number() else { break };
                let Some(body) = reader.bytes(len as usize) else {
                    break;
                };
                let body = body.strip_suffix(&[0xF7]).unwrap_or(body);
                // F7 continues a message sent in parts, or escapes raw
                // bytes; only whole F0 messages reach the synthesizer.
                (status == 0xF0).then(|| Item::Message(Message::SysEx(body.to_vec())))
            }
            0x80..=0xEF => {
                running = Some(status);
                let channel = status & 0x0F;
                let size = if matches!(status & 0xF0, 0xC0 | 0xD0) {
                    1
                } else {
                    2
                };
                let Some(body) = reader.bytes(size) else {
                    break;
                };
                let (a, b) = (body[0] & 0x7F, body.get(1).map_or(0, |b| b & 0x7F));
                Some(Item::Message(match status & 0xF0 {
                    0x80 => Message::NoteOff { channel, key: a },
                    // A note-on of velocity 0 is a note-off.
                    0x90 if b == 0 => Message::NoteOff { channel, key: a },
                    0x90 => Message::NoteOn {
                        channel,
                        key: a,
                        velocity: b,
                    },
                    0xA0 => Message::KeyPressure {
                        channel,
                        key: a,
                        value: b,
                    },
                    0xB0 => Message::Control {
                        channel,
                        number: a,
                        value: b,
                    },
                    0xC0 => Message::Program {
                        channel,
                        program: a,
                    },
                    0xD0 => Message::ChannelPressure { channel, value: a },
                    _ => Message::PitchBend {
                        channel,
                        value: u16::from(a) | u16::from(b) << 7,
                    },
                }))
            }
            // System common and real-time bytes have no place in a file.
            _ => None,
        };
        if let Some(item) = item {
            out.push(Timed { tick, track, item });
        }
    }
    tick
}

/// Seconds per tick under a tempo, for a header's division.
fn tick_seconds(division: u16, tempo: u32) -> f64 {
    if division & 0x8000 == 0 {
        f64::from(tempo) / 1_000_000. / f64::from(division.max(1))
    } else {
        // SMPTE time: frames a second (29 means 29.97), ticks a frame.
        let frames = match (division >> 8) as u8 as i8 {
            -29 => 29.97,
            other => f64::from(-other),
        };
        let ticks = f64::from(division & 0xFF);
        1. / (frames.max(1.) * ticks.max(1.))
    }
}

/// Parse a MIDI file; none when it isn't one.
pub fn parse(data: &[u8]) -> Option<Song> {
    let data = unwrap_riff(data);
    let mut reader = Reader { data, at: 0 };
    if reader.bytes(4)? != b"MThd" {
        return None;
    }
    let header_len = u32::from_be_bytes(reader.bytes(4)?.try_into().ok()?) as usize;
    let header = reader.bytes(header_len.max(6))?;
    let format = u16::from_be_bytes([header[0], header[1]]);
    let division = u16::from_be_bytes([header[4], header[5]]);
    let mut timed = Vec::new();
    let mut track = 0;
    // A type 2 file's tracks are songs played one after another.
    let mut offset = 0u64;
    while reader.at + 8 <= data.len() {
        let kind = reader.bytes(4)?.to_vec();
        let len = u32::from_be_bytes(reader.bytes(4)?.try_into().ok()?) as usize;
        let body = &data[reader.at..data.len().min(reader.at + len)];
        reader.at = reader.at.saturating_add(len).min(data.len());
        if kind != b"MTrk" {
            continue;
        }
        let first = timed.len();
        let end = read_track(body, track, &mut timed);
        if format == 2 {
            for item in &mut timed[first..] {
                item.tick += offset;
            }
            offset += end;
        }
        track += 1;
    }
    // Ties keep their tracks' order, and each track keeps its own.
    timed.sort_by_key(|item| (item.tick, item.track));
    let mut song = Song::default();
    let mut karaoke = Vec::new();
    let (mut last_tick, mut seconds, mut tempo) = (0u64, 0f64, DEFAULT_TEMPO);
    for item in timed {
        seconds += (item.tick - last_tick) as f64 * tick_seconds(division, tempo);
        last_tick = item.tick;
        match item.item {
            Item::Tempo(value) => tempo = value.max(1),
            Item::Message(message) => {
                song.length = seconds;
                song.events.push(Event {
                    at: seconds,
                    message,
                });
            }
            Item::Text(text) => {
                if let Some(line) = text.strip_prefix(b"@T") {
                    karaoke.push(line.to_vec());
                }
            }
            Item::Name(name) => {
                if song.title.is_none() && item.track == 0 && !name.is_empty() {
                    song.title = Some(name);
                }
            }
            Item::Copyright(text) => {
                if song.copyright.is_none() && !text.is_empty() {
                    song.copyright = Some(text);
                }
            }
        }
    }
    let mut lines = karaoke.into_iter().filter(|line| !line.is_empty());
    if let Some(title) = lines.next() {
        song.title = Some(title);
        song.artist = lines.next();
    }
    Some(song)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A track chunk around `events` (delta times included).
    fn track(events: &[u8]) -> Vec<u8> {
        let mut chunk = b"MTrk".to_vec();
        chunk.extend_from_slice(&(events.len() as u32).to_be_bytes());
        chunk.extend_from_slice(events);
        chunk
    }

    fn file(format: u16, division: u16, tracks: &[Vec<u8>]) -> Vec<u8> {
        let mut data = b"MThd".to_vec();
        data.extend_from_slice(&6u32.to_be_bytes());
        data.extend_from_slice(&format.to_be_bytes());
        data.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
        data.extend_from_slice(&division.to_be_bytes());
        for chunk in tracks {
            data.extend_from_slice(chunk);
        }
        data
    }

    #[test]
    fn a_type_zero_file_runs_on_its_tempo() {
        // 480 ticks a quarter at 120 BPM (500,000 us): 480 ticks = 0.5 s.
        // The note-off rides on running status and on velocity 0.
        let data = file(
            0,
            480,
            &[track(&[
                0x00, 0xC0, 0x05, // program 5
                0x00, 0x90, 60, 100, // note on
                0x83, 0x60, 60, 0, // 480 ticks later: running status, velocity 0
                0x00, 0xFF, 0x2F, 0x00,
            ])],
        );
        let song = parse(&data).unwrap();
        assert_eq!(
            song.events,
            [
                Event {
                    at: 0.,
                    message: Message::Program {
                        channel: 0,
                        program: 5
                    }
                },
                Event {
                    at: 0.,
                    message: Message::NoteOn {
                        channel: 0,
                        key: 60,
                        velocity: 100
                    }
                },
                Event {
                    at: 0.5,
                    message: Message::NoteOff {
                        channel: 0,
                        key: 60
                    }
                },
            ]
        );
        assert_eq!(song.length, 0.5);
    }

    #[test]
    fn a_tempo_change_in_the_first_track_times_every_track() {
        // Track 0: 120 BPM, then after a quarter (96 ticks) 60 BPM.
        let tempo = track(&[
            0x00, 0xFF, 0x51, 3, 0x07, 0xA1, 0x20, // 500,000
            0x60, 0xFF, 0x51, 3, 0x0F, 0x42, 0x40, // 1,000,000 at tick 96
            0x00, 0xFF, 0x2F, 0x00,
        ]);
        // Track 1: notes at ticks 96 and 192.
        let notes = track(&[
            0x60, 0x91, 64, 90, // tick 96 = 0.5 s
            0x60, 0x81, 64, 0, // tick 192 = 0.5 + 1.0 s
            0x00, 0xFF, 0x2F, 0x00,
        ]);
        let song = parse(&file(1, 96, &[tempo, notes])).unwrap();
        let times: Vec<f64> = song.events.iter().map(|e| e.at).collect();
        assert_eq!(times, [0.5, 1.5]);
        assert_eq!(song.length, 1.5);
        assert!(matches!(
            song.events[0].message,
            Message::NoteOn { channel: 1, .. }
        ));
    }

    #[test]
    fn a_type_two_file_plays_its_tracks_in_turn() {
        let one = track(&[
            0x00, 0x90, 60, 64, 0x60, 0x80, 60, 0, 0x00, 0xFF, 0x2F, 0x00,
        ]);
        let two = track(&[
            0x00, 0x90, 62, 64, 0x60, 0x80, 62, 0, 0x00, 0xFF, 0x2F, 0x00,
        ]);
        let song = parse(&file(2, 96, &[one, two])).unwrap();
        let times: Vec<f64> = song.events.iter().map(|e| e.at).collect();
        assert_eq!(times, [0., 0.5, 0.5, 1.]);
    }

    #[test]
    fn smpte_time_counts_frames() {
        // 25 frames a second, 40 ticks a frame: 1000 ticks a second.
        let division = (((-25i8) as u8 as u16) << 8) | 40;
        let data = file(
            0,
            division,
            &[track(&[
                0x00, 0x90, 60, 64, 0x87, 0x68, 0x80, 60, 0, 0x00, 0xFF, 0x2F, 0x00,
            ])],
        );
        let song = parse(&data).unwrap();
        assert_eq!(song.length, 1.0, "1000 ticks");
        assert!((tick_seconds(((-29i8) as u8 as u16) << 8 | 1, 0) - 1. / 29.97).abs() < 1e-12);
    }

    #[test]
    fn texts_give_the_title_artist_and_copyright() {
        let named = track(&[
            0x00, 0xFF, 0x03, 4, b'S', b'o', b'n', b'g', // track name
            0x00, 0xFF, 0x02, 3, b'(', b'c', b')', // copyright
            0x00, 0x90, 60, 64, 0x00, 0xFF, 0x2F, 0x00,
        ]);
        let song = parse(&file(1, 96, &[named])).unwrap();
        assert_eq!(song.title.as_deref(), Some(&b"Song"[..]));
        assert_eq!(song.copyright.as_deref(), Some(&b"(c)"[..]));
        assert_eq!(song.artist, None);
        // A karaoke file's @T lines win: title, then artist.
        let karaoke = track(&[
            0x00, 0xFF, 0x03, 5, b'W', b'o', b'r', b'd', b's', // a lyrics track's name
            0x00, 0xFF, 0x01, 8, b'@', b'T', b'K', b'a', b'l', b'y', b'n', b'a', 0x00, 0xFF, 0x01,
            7, b'@', b'T', b'K', b'o', b'b', b'z', b'a', 0x00, 0xFF, 0x01, 6, b'@', b'K', b'M',
            b'I', b'D', b'I', 0x00, 0xFF, 0x2F, 0x00,
        ]);
        let song = parse(&file(1, 96, &[karaoke])).unwrap();
        assert_eq!(song.title.as_deref(), Some(&b"Kalyna"[..]));
        assert_eq!(song.artist.as_deref(), Some(&b"Kobza"[..]));
    }

    #[test]
    fn sysex_pitch_bend_and_pressure_are_kept() {
        let data = file(
            0,
            96,
            &[track(&[
                0x00, 0xF0, 0x05, 0x7E, 0x7F, 0x09, 0x01, 0xF7, // GM on
                0x00, 0xE2, 0x00, 0x40, // bend to the middle
                0x00, 0xD2, 0x30, // channel pressure
                0x00, 0xA2, 60, 0x10, // key pressure
                0x00, 0xFF, 0x2F, 0x00,
            ])],
        );
        let messages: Vec<Message> = parse(&data)
            .unwrap()
            .events
            .into_iter()
            .map(|e| e.message)
            .collect();
        assert_eq!(
            messages,
            [
                Message::SysEx(vec![0x7E, 0x7F, 0x09, 0x01]),
                Message::PitchBend {
                    channel: 2,
                    value: 8192
                },
                Message::ChannelPressure {
                    channel: 2,
                    value: 0x30
                },
                Message::KeyPressure {
                    channel: 2,
                    key: 60,
                    value: 0x10
                },
            ]
        );
        assert!(!messages[0].is_note() && messages[3].is_note());
    }

    #[test]
    fn an_rmi_wrapper_holds_the_file() {
        let inner = file(
            0,
            96,
            &[track(&[0x00, 0x90, 60, 64, 0x00, 0xFF, 0x2F, 0x00])],
        );
        let mut rmi = b"RIFF".to_vec();
        rmi.extend_from_slice(&((inner.len() + 12 + 8) as u32).to_le_bytes());
        rmi.extend_from_slice(b"RMID");
        // A chunk of another kind comes first, odd-sized and padded.
        rmi.extend_from_slice(b"DISP");
        rmi.extend_from_slice(&3u32.to_le_bytes());
        rmi.extend_from_slice(&[1, 2, 3, 0]);
        rmi.extend_from_slice(b"data");
        rmi.extend_from_slice(&(inner.len() as u32).to_le_bytes());
        rmi.extend_from_slice(&inner);
        assert_eq!(parse(&rmi), parse(&inner));
        assert_eq!(parse(&rmi).unwrap().events.len(), 1);
    }

    #[test]
    fn what_isnt_midi_or_is_cut_short_reads_as_such() {
        assert_eq!(parse(b"ID3\x03 not a midi file"), None);
        assert_eq!(parse(b"MThd"), None);
        // A track cut in the middle of a note keeps what came before.
        let mut cut = file(0, 96, &[track(&[0x00, 0x90, 60, 64, 0x60, 0x80, 60])]);
        cut.truncate(cut.len() - 1);
        let song = parse(&cut).unwrap();
        assert_eq!(song.events.len(), 1);
        // Data bytes with no status before them end the track.
        let song = parse(&file(0, 96, &[track(&[0x00, 60, 64])])).unwrap();
        assert!(song.events.is_empty());
    }
}
