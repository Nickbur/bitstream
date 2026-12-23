//! Text the player shows: the display's clock, durations, the scrolling
//! title, the stream info, the slider readouts, the playlist's bottom line
//! and the lines that say what went wrong.

use crate::media::{Format, TrackMeta};
use crate::playlist::Totals;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Whole seconds of a time that may be unknown, negative or not a number.
fn whole_seconds(secs: f64) -> u64 {
    if secs.is_finite() && secs > 0. {
        secs as u64
    } else {
        0
    }
}

/// The display's clock text (spec 3): a sign slot, then minutes with at
/// least two digits, a colon and seconds. Elapsed: " 03:45"; remaining:
/// "-01:12", counting down from the track's length.
pub fn clock(position: f64, duration: Option<f64>, remaining: bool) -> String {
    let (sign, secs) = match (remaining, duration) {
        (true, Some(duration)) => {
            let left = whole_seconds(duration).saturating_sub(whole_seconds(position));
            ('-', left)
        }
        _ => (' ', whole_seconds(position)),
    };
    format!("{sign}{:02}:{:02}", secs / 60, secs % 60)
}

/// A duration as people write it: "3:45", or "1:02:03" from an hour up.
pub fn duration(secs: f64) -> String {
    let secs = whole_seconds(secs);
    let (hours, minutes, seconds) = (secs / 3600, secs / 60 % 60, secs % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A moment as a date and time in UTC: "2026-12-21T19:40Z".
pub fn utc(unix_secs: u64) -> String {
    let (days, secs) = (unix_secs / 86_400, unix_secs % 86_400);
    // Days to a date in the Gregorian calendar, counted in eras of 400 years
    // from 1 March 0000, so the leap day ends its year (Howard Hinnant's
    // `civil_from_days`).
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + u64::from(month <= 2);
    let (hour, minute) = (secs / 3600, secs / 60 % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}Z")
}

/// What a track is called: "Artist - Title" from its tags, the title alone,
/// or `fallback` (the file name without its extension, a stream's address)
/// when it has no title tag.
pub fn track_name(meta: &TrackMeta, fallback: &str) -> String {
    match (&meta.artist, &meta.title) {
        (Some(artist), Some(title)) => format!("{artist} - {title}"),
        (None, Some(title)) => title.clone(),
        _ => fallback.to_string(),
    }
}

/// The scrolling title (spec 3): "number. Artist - Title (m:ss)". A track
/// taken out of the playlist while it plays has no number.
pub fn title_line(number: Option<usize>, name: &str, length: Option<f64>) -> String {
    let numbered = match number {
        Some(number) => format!("{number}. {name}"),
        None => name.to_string(),
    };
    match length {
        Some(secs) => format!("{numbered} ({})", duration(secs)),
        None => numbered,
    }
}

/// A sample rate in kHz: "44.1 kHz", "48 kHz", "22.05 kHz".
pub fn sample_rate(hz: u32) -> String {
    format!("{} kHz", f64::from(hz) / 1000.)
}

/// The window's name in the taskbar and Alt+Tab (BS54): "257. Metric -
/// handshakes - Bitstream" while a track plays, " [Paused]" or " [Stopped]"
/// after it otherwise, just "Bitstream" with nothing loaded. `track` is the
/// number and the name (a station's current song) of the loaded track.
pub fn window_title(app: &str, track: Option<(Option<usize>, &str)>, state: &str) -> String {
    let Some((number, name)) = track else {
        return app.to_string();
    };
    let line = title_line(number, name, None);
    format!("{line} - {app}{state}")
}

/// The stream info (spec 3), item by item: format with the bit depth of a
/// lossless stream ("FLAC 24 bit"), bitrate, sample rate, mono or stereo.
/// What the file doesn't say is left out. `live_kbps` is the bitrate of the
/// second heard now, which a compressed file shows in place of its average.
pub fn stream_info(meta: &TrackMeta, live_kbps: Option<u32>) -> Vec<String> {
    let mut items = Vec::new();
    if let Some(format) = meta.format {
        match meta.bit_depth.filter(|_| format.is_lossless()) {
            Some(bits) => items.push(format!("{} {bits} bit", format.name())),
            None => items.push(format.name().to_string()),
        }
    }
    if let Some(kbps) = live_kbps.or(meta.kbps) {
        items.push(format!("{kbps} kbps"));
    }
    if let Some(hz) = meta.sample_rate {
        items.push(sample_rate(hz));
    }
    match meta.channels {
        Some(1) => items.push("mono".into()),
        Some(2) => items.push("stereo".into()),
        Some(n) if n > 2 => items.push(format!("{n} channels")),
        _ => {}
    }
    items
}

/// The title area's readout while the volume moves: "Volume 75%".
pub fn volume(level: f32) -> String {
    format!("Volume {}%", (level.clamp(0., 1.) * 100.).round())
}

/// The readout while the balance moves: "Balance center", "Balance 30% left".
pub fn balance(position: f32) -> String {
    let percent = (position.clamp(-1., 1.).abs() * 100.).round();
    if percent == 0. {
        "Balance center".into()
    } else if position < 0. {
        format!("Balance {percent}% left")
    } else {
        format!("Balance {percent}% right")
    }
}

/// The readout while the seek bar is dragged: "Seek to 1:23 of 3:45".
pub fn seek(target: f64, total: f64) -> String {
    format!("Seek to {} of {}", duration(target), duration(total))
}

/// The line shown instead of the title when a file can't be played.
pub fn load_error(path: &Path, reason: &str) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{name}: {reason}")
}

/// The title while a station is being connected: a station that doesn't
/// answer takes a few seconds to say so.
pub fn connecting(name: &str) -> String {
    format!("{name}: connecting...")
}

/// The title while a station that dropped is being connected again.
pub fn reconnecting(name: &str) -> String {
    format!("{name}: connection lost, reconnecting...")
}

/// The time part of a count: ", 12:34", with a "+" when some lengths are
/// unknown; nothing when none is known (streams only), since "0:00+" says
/// nothing.
fn total_time(seconds: f64, unknown: bool) -> String {
    match (whole_seconds(seconds), unknown) {
        (0, true) => String::new(),
        (_, true) => format!(", {}+", duration(seconds)),
        (_, false) => format!(", {}", duration(seconds)),
    }
}

/// The playlist's bottom line (spec 6): "1198 tracks, 81:02:13"; a "+"
/// when some lengths are unknown.
pub fn totals(count: usize, seconds: f64, unknown: bool) -> String {
    let tracks = if count == 1 { "track" } else { "tracks" };
    format!("{count} {tracks}{}", total_time(seconds, unknown))
}

/// The bottom line while added files are read: "Reading tags: 340 of 1195";
/// "Finding files..." before their number is known.
pub fn reading(done: usize, total: usize) -> String {
    if total == 0 {
        "Finding files...".into()
    } else {
        format!("Reading tags: {done} of {total}")
    }
}

/// The selection's part of the bottom line: "3 selected, 12:34".
pub fn selected_totals(count: usize, seconds: f64, unknown: bool) -> String {
    format!("{count} selected{}", total_time(seconds, unknown))
}

/// The playlist's bottom line, one or two lines: the whole list's totals,
/// then how far adding files has got or the selection's totals. An empty
/// list shows no "0 tracks": its empty state says what to do.
pub fn bottom_line(all: Totals, selected: Totals, adding: Option<String>) -> Vec<String> {
    let mut lines = Vec::new();
    if all.count > 0 {
        lines.push(totals(all.count, all.seconds, all.unknown));
    }
    match adding {
        Some(adding) => lines.push(adding),
        None if selected.count > 0 => lines.push(selected_totals(
            selected.count,
            selected.seconds,
            selected.unknown,
        )),
        None => {}
    }
    lines
}

/// A path's last part, as the lines below name it.
fn last_part(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The line when what was added held no track: a folder with no audio, or
/// a playlist file or CUE sheet that names nothing to play (unslop 5.8: what
/// happened and what to do). `folder`: the one path is a folder;
/// `replacing`: an opened playlist file, which leaves the list as it was.
pub fn nothing_added(paths: &[PathBuf], folder: bool, replacing: bool) -> String {
    match paths {
        [path] if folder => format!(
            "{}: no audio files in this folder or its subfolders. Choose another folder",
            last_part(path)
        ),
        [path] if replacing => format!(
            "{}: no tracks found in it. The playlist stays as it was",
            last_part(path)
        ),
        [path] => format!("{}: no tracks found in it", last_part(path)),
        _ => format!(
            "Nothing to add: no audio files among the {} items",
            paths.len()
        ),
    }
}

/// The line when a playlist file couldn't be written: why, by the system's
/// error where there is one, and where to go instead.
pub fn save_failed(path: &Path, kind: Option<ErrorKind>, other: &str) -> String {
    let why = match kind {
        Some(ErrorKind::PermissionDenied) => "no permission to write in that folder".to_string(),
        Some(ErrorKind::NotFound) => "the folder is gone".to_string(),
        Some(ErrorKind::StorageFull) => "the disk is full".to_string(),
        _ => other.to_string(),
    };
    format!(
        "Couldn't save {}: {why}. Save it to another folder",
        last_part(path)
    )
}

/// A data file that couldn't be used at start: where its content is now, and
/// what the player does without it (spec 3, Errors).
pub fn damaged(path: &Path, kept_aside: bool, instead: &str) -> String {
    let name = last_part(path);
    if kept_aside {
        format!("{name} couldn't be read: it is kept as {name}.damaged and {instead}")
    } else {
        format!("{name} couldn't be read or moved: it is left as it is and {instead}")
    }
}

/// An equalizer value in dB, signed: "+4.5 dB", "0.0 dB", "-12.0 dB".
pub fn decibels(db: f32) -> String {
    if db > 0. {
        format!("+{db:.1} dB")
    } else if db < 0. {
        format!("{db:.1} dB")
    } else {
        "0.0 dB".into()
    }
}

/// An equalizer band's frequency: "60 Hz", "1 kHz", "16 kHz".
pub fn band_hz(hz: f32) -> String {
    if hz >= 1000. {
        format!("{} kHz", hz / 1000.)
    } else {
        format!("{hz} Hz")
    }
}

/// A file's size: "8.4 MB", "912 KB".
pub fn file_size(bytes: u64) -> String {
    const KB: f64 = 1024.;
    let bytes = bytes as f64;
    if bytes >= KB * KB * KB {
        format!("{:.1} GB", bytes / KB / KB / KB)
    } else if bytes >= KB * KB {
        format!("{:.1} MB", bytes / KB / KB)
    } else {
        format!("{} KB", (bytes / KB).ceil())
    }
}

/// Windows keeps a tray tooltip in 128 UTF-16 units, its end marker
/// included; `tray-icon` cuts a longer one without the marker.
const TOOLTIP_UNITS: usize = 127;

/// The tray tooltip: the current track, or the player's name. A very long
/// title is cut with "..." to fit (unslop 5.8, long names).
pub fn tooltip(track: Option<&str>) -> String {
    let text = match track {
        Some(track) => format!("{}: {track}", crate::config::PRODUCT_NAME),
        None => crate::config::PRODUCT_NAME.to_string(),
    };
    if text.encode_utf16().count() <= TOOLTIP_UNITS {
        return text;
    }
    let room = TOOLTIP_UNITS - "...".len();
    let mut used = 0;
    let cut: String = text
        .chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= room
        })
        .collect();
    format!("{}...", cut.trim_end())
}

/// The names `Format::Other` takes (`media::format_of` from lofty, the
/// engine's codec names, the names the tracker, chip, game audio and MIDI
/// decoders give), so a saved name comes back as the same value.
pub const OTHER_FORMATS: [&str; 48] = [
    "AC3",
    "AIFF",
    "APE",
    "DSD",
    "DTS",
    "DTS-HD",
    "DTS-HD MA",
    "E-AC3",
    "MLP",
    "MP1",
    "MP2",
    "Musepack",
    "Opus",
    "PCM",
    "Speex",
    "TTA",
    "TrueHD",
    "WavPack",
    "WMA",
    "WMA Lossless",
    "WMA Pro",
    "MOD",
    "XM",
    "S3M",
    "IT",
    "MPTM",
    "Module",
    "AY",
    "GBS",
    "GYM",
    "HES",
    "KSS",
    "NSF",
    "NSFE",
    "SAP",
    "SP2",
    "SPC",
    "VGM",
    "ADX",
    "HCA",
    "BRSTM",
    "BCSTM",
    "BFSTM",
    "FSB",
    "Wwise",
    "Game audio",
    "MIDI",
    "Audio",
];

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Mp3 => "MP3",
            Format::Aac => "AAC",
            Format::Alac => "ALAC",
            Format::Flac => "FLAC",
            Format::Vorbis => "Vorbis",
            Format::Wav => "WAV",
            Format::Other(name) => name,
        }
    }

    /// The format a name stands for; an unknown name is just "Audio".
    pub fn from_name(name: &str) -> Format {
        [
            Format::Mp3,
            Format::Aac,
            Format::Alac,
            Format::Flac,
            Format::Vorbis,
            Format::Wav,
        ]
        .into_iter()
        .chain(OTHER_FORMATS.into_iter().map(Format::Other))
        .find(|format| format.name() == name)
        .unwrap_or(Format::Other("Audio"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_a_date_and_time_in_utc() {
        assert_eq!(utc(0), "1970-01-01T00:00Z");
        assert_eq!(utc(951_782_399), "2000-02-28T23:59Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00Z");
        assert_eq!(utc(1_735_689_599), "2024-12-31T23:59Z");
        assert_eq!(utc(1_735_689_600), "2025-01-01T00:00Z");
    }

    fn meta() -> TrackMeta {
        TrackMeta {
            artist: Some("Okean Elzy".into()),
            title: Some("Obijmy".into()),
            album: None,
            track: Some(7),
            duration: Some(245.6),
            kbps: Some(320),
            sample_rate: Some(44_100),
            bit_depth: None,
            channels: Some(2),
            format: Some(Format::Mp3),
            about: None,
        }
    }

    #[test]
    fn the_clock_counts_up_or_down() {
        assert_eq!(clock(0., Some(245.6), false), " 00:00");
        assert_eq!(clock(65.9, Some(245.6), false), " 01:05");
        assert_eq!(clock(65.9, Some(245.6), true), "-03:00");
        assert_eq!(clock(250., Some(245.6), true), "-00:00", "never below zero");
        assert_eq!(clock(6125., None, false), " 102:05", "minutes past 99");
        assert_eq!(
            clock(30., None, true),
            " 00:30",
            "an unknown length can't count down"
        );
        assert_eq!(clock(f64::NAN, None, false), " 00:00");
    }

    #[test]
    fn durations_read_like_people_write_them() {
        assert_eq!(duration(5.), "0:05");
        assert_eq!(duration(245.6), "4:05");
        assert_eq!(duration(3723.), "1:02:03");
        assert_eq!(duration(-3.), "0:00");
    }

    #[test]
    fn the_title_line_falls_back_to_the_file_name() {
        let name = track_name(&meta(), "03 Obijmy");
        assert_eq!(
            title_line(Some(3), &name, Some(245.6)),
            "3. Okean Elzy - Obijmy (4:05)"
        );
        let untagged = track_name(&TrackMeta::default(), "03 Obijmy");
        assert_eq!(title_line(Some(12), &untagged, None), "12. 03 Obijmy");
        assert_eq!(
            title_line(None, &untagged, Some(5.)),
            "03 Obijmy (0:05)",
            "a track no longer in the list has no number"
        );
        let title_only = TrackMeta {
            title: Some("Obijmy".into()),
            ..TrackMeta::default()
        };
        assert_eq!(track_name(&title_only, "03 Obijmy"), "Obijmy");
    }

    #[test]
    fn the_bottom_line_counts_tracks_and_time() {
        assert_eq!(totals(1198, 292_933., false), "1198 tracks, 81:22:13");
        assert_eq!(totals(1, 245., false), "1 track, 4:05");
        assert_eq!(totals(3, 600., true), "3 tracks, 10:00+");
        assert_eq!(selected_totals(3, 754., false), "3 selected, 12:34");
        assert_eq!(selected_totals(1, 245., false), "1 selected, 4:05");
        assert_eq!(selected_totals(2, 60., true), "2 selected, 1:00+");
        assert_eq!(reading(340, 1195), "Reading tags: 340 of 1195");
        assert_eq!(reading(0, 0), "Finding files...", "before the count");
    }

    #[test]
    fn totals_past_a_hundred_hours_keep_every_digit() {
        assert_eq!(totals(1641, 375_151., false), "1641 tracks, 104:12:31");
        assert_eq!(
            selected_totals(212, 49_265., true),
            "212 selected, 13:41:05+"
        );
    }

    #[test]
    fn lengths_nobody_knows_add_up_to_no_time() {
        assert_eq!(totals(2, 0., true), "2 tracks", "two streams");
        assert_eq!(selected_totals(1, 0., true), "1 selected");
        assert_eq!(
            totals(1, 0., false),
            "1 track, 0:00",
            "a known silent track"
        );
    }

    #[test]
    fn the_bottom_line_shows_what_there_is() {
        let none = Totals::default();
        let list = Totals {
            count: 3,
            seconds: 600.,
            unknown: false,
        };
        let selected = Totals {
            count: 1,
            seconds: 245.,
            unknown: false,
        };
        assert!(bottom_line(none, none, None).is_empty(), "empty list");
        assert_eq!(
            bottom_line(none, none, Some(reading(0, 0))),
            ["Finding files..."],
            "the first files of an empty list"
        );
        assert_eq!(bottom_line(list, none, None), ["3 tracks, 10:00"]);
        assert_eq!(
            bottom_line(list, selected, None),
            ["3 tracks, 10:00", "1 selected, 4:05"]
        );
        assert_eq!(
            bottom_line(list, selected, Some(reading(2, 9))),
            ["3 tracks, 10:00", "Reading tags: 2 of 9"],
            "reading goes before the selection"
        );
    }

    #[test]
    fn adding_nothing_says_why_and_what_to_do() {
        let folder = [PathBuf::from("D:/Downloads")];
        assert_eq!(
            nothing_added(&folder, true, false),
            "Downloads: no audio files in this folder or its subfolders. Choose another folder"
        );
        let list = [PathBuf::from("D:/Lists/Road trip.m3u8")];
        assert_eq!(
            nothing_added(&list, false, true),
            "Road trip.m3u8: no tracks found in it. The playlist stays as it was"
        );
        assert_eq!(
            nothing_added(&list, false, false),
            "Road trip.m3u8: no tracks found in it"
        );
        let two = [PathBuf::from("D:/a"), PathBuf::from("D:/b")];
        assert_eq!(
            nothing_added(&two, false, false),
            "Nothing to add: no audio files among the 2 items"
        );
        let root = PathBuf::from(if std::path::Path::new("D:/").is_absolute() {
            "D:/"
        } else {
            "/"
        });
        assert_eq!(
            nothing_added(std::slice::from_ref(&root), true, false),
            if std::path::Path::new("D:/").is_absolute() {
                "D:/: no audio files in this folder or its subfolders. Choose another folder"
            } else {
                "/: no audio files in this folder or its subfolders. Choose another folder"
            },
            "a path root has no last part"
        );
    }

    #[test]
    fn a_failed_save_names_the_file_and_the_way_out() {
        let file = Path::new("D:/Lists/Road trip.m3u8");
        assert_eq!(
            save_failed(file, Some(ErrorKind::PermissionDenied), "denied"),
            "Couldn't save Road trip.m3u8: no permission to write in that folder. Save it to another folder"
        );
        assert_eq!(
            save_failed(file, Some(ErrorKind::StorageFull), ""),
            "Couldn't save Road trip.m3u8: the disk is full. Save it to another folder"
        );
        assert!(save_failed(file, Some(ErrorKind::NotFound), "").contains("the folder is gone"));
        assert_eq!(
            save_failed(file, None, "not a playlist file"),
            "Couldn't save Road trip.m3u8: not a playlist file. Save it to another folder"
        );
    }

    #[test]
    fn a_long_tooltip_is_cut_to_what_windows_keeps() {
        let short = tooltip(Some("Kalyna Drift - Late Trams"));
        assert_eq!(
            short,
            format!("{}: Kalyna Drift - Late Trams", crate::config::PRODUCT_NAME)
        );
        let title =
            "Коломийки з Верховини, записані на весіллі в селі Криворівня, серпень 1987 року. "
                .repeat(3);
        let long = tooltip(Some(&title));
        assert!(long.encode_utf16().count() <= TOOLTIP_UNITS, "{long}");
        assert!(long.ends_with("..."));
        assert!(long.starts_with(crate::config::PRODUCT_NAME));
        // Characters outside the basic plane take two units each: the cut
        // falls between them, never inside one.
        let astral = format!("{}{}", "a".repeat(111), "\u{1D11E}".repeat(10));
        let cut = tooltip(Some(&astral));
        assert_eq!(cut.encode_utf16().count(), TOOLTIP_UNITS);
        assert_eq!(cut.matches('\u{1D11E}').count(), 1);
    }

    #[test]
    fn equalizer_values_and_bands_read_as_written() {
        assert_eq!(decibels(4.5), "+4.5 dB");
        assert_eq!(decibels(0.), "0.0 dB");
        assert_eq!(decibels(-12.), "-12.0 dB");
        assert_eq!(band_hz(60.), "60 Hz");
        assert_eq!(band_hz(1000.), "1 kHz");
        assert_eq!(band_hz(16_000.), "16 kHz");
    }

    #[test]
    fn file_sizes_in_the_nearest_unit() {
        assert_eq!(file_size(900_000), "879 KB");
        assert_eq!(file_size(8_808_038), "8.4 MB");
        assert_eq!(file_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[test]
    fn a_station_says_it_is_connecting_and_coming_back() {
        assert_eq!(connecting("Jazz FM"), "Jazz FM: connecting...");
        assert_eq!(
            reconnecting("Jazz FM"),
            "Jazz FM: connection lost, reconnecting..."
        );
    }

    #[test]
    fn format_names_come_back_as_the_same_format() {
        for format in [
            Format::Mp3,
            Format::Flac,
            Format::Wav,
            Format::Other("Opus"),
            Format::Other("WavPack"),
        ] {
            assert_eq!(Format::from_name(format.name()), format);
        }
        assert_eq!(Format::from_name("Betamax"), Format::Other("Audio"));
    }

    #[test]
    fn stream_info_names_format_bitrate_rate_and_channels() {
        assert_eq!(
            stream_info(&meta(), None),
            ["MP3", "320 kbps", "44.1 kHz", "stereo"]
        );
        let flac = TrackMeta {
            format: Some(Format::Flac),
            bit_depth: Some(24),
            kbps: Some(2_843),
            sample_rate: Some(96_000),
            channels: Some(1),
            ..TrackMeta::default()
        };
        assert_eq!(
            stream_info(&flac, None),
            ["FLAC 24 bit", "2843 kbps", "96 kHz", "mono"]
        );
        let lossy_with_depth = TrackMeta {
            bit_depth: Some(16),
            ..meta()
        };
        assert_eq!(
            stream_info(&lossy_with_depth, None)[0],
            "MP3",
            "no bit depth for lossy"
        );
        assert!(stream_info(&TrackMeta::default(), None).is_empty());
        let surround = TrackMeta {
            channels: Some(6),
            ..TrackMeta::default()
        };
        assert_eq!(stream_info(&surround, None), ["6 channels"]);
    }

    #[test]
    fn the_live_bitrate_replaces_the_files_average() {
        assert_eq!(
            stream_info(&meta(), Some(247)),
            ["MP3", "247 kbps", "44.1 kHz", "stereo"]
        );
        let no_average = TrackMeta {
            kbps: None,
            ..meta()
        };
        assert_eq!(stream_info(&no_average, Some(96))[1], "96 kbps");
        assert_eq!(stream_info(&no_average, None).len(), 3);
    }

    #[test]
    fn sample_rates_keep_their_decimals() {
        assert_eq!(sample_rate(44_100), "44.1 kHz");
        assert_eq!(sample_rate(48_000), "48 kHz");
        assert_eq!(sample_rate(22_050), "22.05 kHz");
    }

    #[test]
    fn slider_readouts_say_where_they_are() {
        assert_eq!(volume(0.754), "Volume 75%");
        assert_eq!(volume(2.), "Volume 100%");
        assert_eq!(balance(0.), "Balance center");
        assert_eq!(balance(-0.3), "Balance 30% left");
        assert_eq!(balance(1.), "Balance 100% right");
        assert_eq!(seek(83., 245.6), "Seek to 1:23 of 4:05");
    }

    #[test]
    fn errors_and_the_tooltip_name_the_file_and_track() {
        assert_eq!(
            load_error(
                Path::new("D:/C64/Steppe Run.sid"),
                "SID tunes aren't supported"
            ),
            "Steppe Run.sid: SID tunes aren't supported"
        );
        assert_eq!(tooltip(None), crate::config::PRODUCT_NAME);
        assert_eq!(
            tooltip(Some("Okean Elzy - Obijmy")),
            format!("{}: Okean Elzy - Obijmy", crate::config::PRODUCT_NAME)
        );
    }

    #[test]
    fn the_window_is_named_after_the_track_and_its_state() {
        let track = Some((Some(257), "Metric - handshakes"));
        assert_eq!(
            window_title("Bitstream", track, ""),
            "257. Metric - handshakes - Bitstream"
        );
        assert_eq!(
            window_title("Bitstream", track, " [Paused]"),
            "257. Metric - handshakes - Bitstream [Paused]"
        );
        assert_eq!(
            window_title("Bitstream", track, " [Stopped]"),
            "257. Metric - handshakes - Bitstream [Stopped]"
        );
        assert_eq!(window_title("Bitstream", None, " [Stopped]"), "Bitstream");
        // A station shows its song, with no number when it is not listed.
        assert_eq!(
            window_title("Bitstream", Some((None, "Night Jazz - Blue in Green")), ""),
            "Night Jazz - Blue in Green - Bitstream"
        );
    }
}
