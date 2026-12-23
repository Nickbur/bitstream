//! The player told what to do from outside (spec 8.1): each command as
//! `bitstream-do` hands it over, carried out in the real window, and its
//! answer.

use super::*;
use crate::ui::from_outside::{Callers, Wants};
use outside::{Answer, Call, Request, Show};
use serde_json::Value;
use std::time::Instant;

/// The words of a line as a shell takes them apart, with double quotes.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    for (at, part) in line.split('"').enumerate() {
        if at % 2 == 1 {
            words.push(part.to_string());
        } else {
            words.extend(part.split_whitespace().map(str::to_string));
        }
    }
    words
}

/// Say `line` to the player as `bitstream-do` would and wait for the answer,
/// with what the main loop is asked to do.
fn tell_wanting(window: &mut Window, line: &str) -> (Answer, Wants) {
    tell_watching(window, line, Show::No, &mut |_| {})
}

/// The same with `--show` or `--slow`; `watch` looks at the player on every
/// look of the main loop.
fn tell_watching(
    window: &mut Window,
    line: &str,
    show: Show,
    watch: &mut dyn FnMut(&Player),
) -> (Answer, Wants) {
    let (call, answers) = Call::showing(command(line), show);
    let mut callers = Callers::default();
    let mut calls = vec![call];
    let mut wanted = Wants::default();
    for _ in 0..600 {
        let new = std::mem::take(&mut calls);
        let wants = window.update(|player, window, cx| callers.serve(new, player, window, cx));
        wanted.show |= wants.show;
        wanted.quit |= wants.quit;
        window.read(|player| watch(player));
        if let Ok(answer) = answers.try_recv() {
            return (answer, wanted);
        }
        window.wait(15);
    }
    panic!("{line}: no answer");
}

fn command(line: &str) -> commands::Command {
    let Ok(Request::Command { command, .. }) = commands::read(&words(line)) else {
        panic!("{line}: no command");
    };
    command
}

fn tell(window: &mut Window, line: &str) -> Answer {
    tell_wanting(window, line).0
}

fn done(window: &mut Window, line: &str) -> Value {
    match tell(window, line) {
        Answer::Done(told) => told,
        other => panic!("{line}: {other:?}"),
    }
}

fn failed(window: &mut Window, line: &str) -> String {
    match tell(window, line) {
        Answer::Failed(reason) => reason,
        other => panic!("{line}: {other:?}"),
    }
}

/// A short tone with a title and a genre.
fn genred(name: &str, title: &str, genre: &str) -> PathBuf {
    let mut args = fixtures::tone(44_100, 1.);
    for part in [
        "-metadata",
        &format!("title={title}"),
        "-metadata",
        "artist=Kalyna Drift",
        "-metadata",
        &format!("genre={genre}"),
        "-metadata",
        "date=2019",
        "-c:a",
        "flac",
    ] {
        args.push(part.to_string());
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    fixtures::make(name, &args)
}

thread_local! {
    static BINNED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What stands in for the Recycle Bin: the files are only named.
fn record_bin(files: &[PathBuf]) -> anyhow::Result<()> {
    BINNED.with(|binned| binned.borrow_mut().extend(files.iter().cloned()));
    Ok(())
}

/// A file the player holds open: every write waits.
fn always_busy(_: &std::path::Path, _: &crate::tags::Edit) -> Result<(), crate::tags::Error> {
    Err(crate::tags::Error::Busy)
}

fn ids(told: &Value) -> Vec<String> {
    told["tracks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|track| track["name"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn a_caller_plays_pauses_moves_and_stops_and_hears_how_it_is() {
    let mut window = Window::open("caller-plays", Window::silent());
    window.add(three_tones(), false);
    let told = done(&mut window, "play");
    assert_eq!(told["state"], "playing");
    assert_eq!(told["track"]["place"], 1);
    assert_eq!(told["track"]["artist"], "Kalyna Drift");
    assert_eq!(told["track"]["length"], "0:30");
    assert_eq!(done(&mut window, "pause")["state"], "paused");
    assert_eq!(done(&mut window, "pause")["state"], "paused", "not resumed");
    assert_eq!(done(&mut window, "play")["state"], "playing");

    let told = done(&mut window, "next");
    assert_eq!(told["track"]["place"], 2);
    let second = told["track"]["id"].as_str().expect("an id").to_string();
    assert_eq!(done(&mut window, "play 3")["track"]["place"], 3);
    assert_eq!(done(&mut window, "previous")["track"]["place"], 2);
    assert_eq!(done(&mut window, "play 1")["track"]["place"], 1);
    let by_id = done(&mut window, &format!("play {second}"));
    assert_eq!(by_id["track"]["place"], 2);

    assert_eq!(done(&mut window, "seek 0:20")["time"], "0:20");
    let going_on = done(&mut window, "play");
    assert_eq!(going_on["track"]["place"], 2);
    assert_ne!(going_on["time"], "0:00", "a playing track is left alone");
    assert_eq!(done(&mut window, "seek -5")["time"], "0:15");
    assert_eq!(done(&mut window, "play current")["time"], "0:00");
    let listed = done(&mut window, "list");
    assert_eq!(listed["tracks"][1]["current"], true);
    // Taken out of the list while it plays: it plays on, known by its id.
    let id = listed["tracks"][1]["id"].clone();
    done(&mut window, "remove current");
    let state = done(&mut window, "state");
    assert_eq!(state["track"]["id"], id);
    assert!(state["track"].get("place").is_none());
    assert_eq!(done(&mut window, "stop")["state"], "stopped");
}

#[test]
fn a_caller_sets_the_sound_and_the_order() {
    let mut window = Window::open("caller-sets", Window::silent());
    assert_eq!(done(&mut window, "volume 35")["volume"], 35);
    assert_eq!(done(&mut window, "volume +10")["volume"], 45);
    assert_eq!(done(&mut window, "volume -100")["volume"], 0);
    assert_eq!(done(&mut window, "balance left 20")["balance"], "left 20");
    assert_eq!(done(&mut window, "balance right 5")["balance"], "center");
    assert_eq!(done(&mut window, "balance right 70")["balance"], "right 70");
    assert_eq!(
        window.read(|player| player.readout.clone().map(|(text, _)| text)),
        Some("Balance 70% right".to_string()),
        "the window shows it as after a drag"
    );
    for _ in 0..2 {
        assert_eq!(done(&mut window, "shuffle on")["shuffle"], true);
    }
    assert_eq!(done(&mut window, "shuffle off")["shuffle"], false);
    for mode in ["one", "all", "off"] {
        let told = done(&mut window, &format!("repeat {mode}"));
        assert_eq!(told["repeat"], mode);
    }
    let state = done(&mut window, "state");
    assert_eq!(state["state"], "stopped");
    assert_eq!(state["balance"], "right 70");
    assert_eq!(state["repeat"], "off");
    assert_eq!(state["equalizer"]["on"], true);
    assert_eq!(state["output"], "the system's default");
    assert_eq!(state["playlist"]["tracks"], 0);
    assert_eq!(state["window"]["playlist"], true);
    assert!(state.get("track").is_none());
}

#[test]
fn a_caller_is_told_why_nothing_happened() {
    let mut window = Window::open("caller-refused", Window::silent());
    for line in ["play", "play 1", "next", "previous", "remove 1", "list"] {
        if line == "list" {
            assert_eq!(done(&mut window, line)["found"], 0);
        } else {
            assert_eq!(failed(&mut window, line), "The playlist is empty.");
        }
    }
    assert_eq!(failed(&mut window, "pause"), "Nothing plays.");
    assert_eq!(
        failed(&mut window, "save-list D:/Music/Evening.txt"),
        "A playlist is saved as .m3u8, .m3u or .pls."
    );
    assert_eq!(
        failed(&mut window, "seek 1:00"),
        "Play a track to seek in it."
    );

    let folder = Folder::new("caller-broken");
    let broken = folder.0.join("window-caller-broken.flac");
    std::fs::write(&broken, b"no sound in here").expect("a file");
    let mut files = three_tones();
    files.push(broken);
    window.add(files, false);
    assert!(failed(&mut window, "play current").starts_with("No track is current"));
    for (line, why) in [
        ("play 9", "There is no track 9: the playlist has 4."),
        ("remove 3-9", "There is no track 9: the playlist has 4."),
        ("play t9999", "No track t9999 is in the playlist."),
        ("queue selected", "No track is selected."),
    ] {
        assert_eq!(failed(&mut window, line), why, "{line}");
    }
    assert!(failed(&mut window, "play 4").contains("window-caller-broken"));
    assert!(done(&mut window, "state")["error"].is_string());

    let first = done(&mut window, "next");
    assert_eq!(first["track"]["place"], 1, "round from the last track");
    assert!(first.get("error").is_none());
    assert_eq!(failed(&mut window, "seek 4:00"), "The track is 0:30 long.");
}

#[test]
fn previous_in_shuffle_needs_a_track_that_played() {
    let mut window = Window::open("caller-shuffle", Window::silent());
    window.add(three_tones(), false);
    done(&mut window, "shuffle on");
    assert_eq!(
        failed(&mut window, "previous"),
        "No track played before this one."
    );
    let first = done(&mut window, "next")["track"]["id"].clone();
    assert_ne!(done(&mut window, "next")["track"]["id"], first);
    assert_eq!(done(&mut window, "previous")["track"]["id"], first);
}

#[test]
fn play_right_after_a_start_goes_on_where_the_player_was() {
    let mut window = Window::open("caller-resumes", Window::silent());
    window.add(three_tones(), false);
    done(&mut window, "play 2");
    done(&mut window, "seek 0:20");
    window.wait(300);
    window.update(|player, _, cx| {
        player.save_resume();
        player.stop(cx);
        // What the next launch does, with a command waiting already.
        player.resume_last();
    });
    let told = done(&mut window, "play");
    assert_eq!(told["state"], "playing");
    assert_eq!(told["track"]["place"], 2);
    assert!(
        ["0:20", "0:21"].contains(&told["time"].as_str().unwrap_or_default()),
        "{told}"
    );
}

#[test]
fn the_list_tells_genres_plays_and_the_queue_in_parts() {
    let mut window = Window::open("caller-list", Window::silent());
    let files = vec![
        genred("caller-list-a.flac", "Kurgan", "Rock"),
        genred("caller-list-b.flac", "Vesna", "Jazz"),
        genred("caller-list-c.flac", "Steppe", "rock"),
    ];
    window.add(files.clone(), false);
    let told = done(&mut window, "list");
    assert_eq!(told["found"], 3);
    assert_eq!(told["more"], false);
    let first = &told["tracks"][0];
    assert_eq!(first["genre"], "Rock");
    assert_eq!(first["year"], "2019");
    assert!(
        first["file"]
            .as_str()
            .unwrap_or_default()
            .ends_with("caller-list-a.flac")
    );
    assert_eq!(
        ids(&done(&mut window, "list --genre rock")),
        ["Kalyna Drift - Kurgan", "Kalyna Drift - Steppe"]
    );
    assert_eq!(
        ids(&done(&mut window, "list --search vesna")),
        ["Kalyna Drift - Vesna"]
    );
    let genres = done(&mut window, "genres");
    assert_eq!(genres["genres"][0]["genre"], "Rock");
    assert_eq!(genres["genres"][0]["tracks"], 2);
    assert_eq!(genres["without-genre"], 0);

    // The first track played twice, the third once.
    window.update(|player, _, _| {
        let key = |at: usize| player.playlist.entries()[at].key();
        let (a, c) = (key(0), key(2));
        player.plays.add(&a, 1_000);
        player.plays.add(&a, 2_000);
        player.plays.add(&c, 1_500);
    });
    assert_eq!(
        ids(&done(&mut window, "list --order last-played")),
        [
            "Kalyna Drift - Vesna",
            "Kalyna Drift - Steppe",
            "Kalyna Drift - Kurgan"
        ]
    );
    let by_plays = done(&mut window, "list --order plays --from 3 --count 1");
    assert_eq!(by_plays["tracks"][0]["plays"], 2);
    assert_eq!(by_plays["tracks"][0]["last-played"], "1970-01-01T00:33Z");
    let part = done(&mut window, "list --count 2");
    assert_eq!(
        (part["tracks"].as_array().map(Vec::len), &part["more"]),
        (Some(2), &Value::Bool(true))
    );

    let queue = done(&mut window, "queue 3 1");
    assert_eq!(queue["queue"][0]["place"], 3);
    assert_eq!(queue["queue"][1]["place"], 1);
    assert_eq!(done(&mut window, "list --queue")["found"], 2);
    assert_eq!(done(&mut window, "queue 3 --off")["queue"][0]["place"], 1);
    assert_eq!(done(&mut window, "select 2-3")["selected"], 2);
    assert_eq!(done(&mut window, "list --selected")["found"], 2);
    assert_eq!(done(&mut window, "select invert")["selected"], 1);
    assert_eq!(done(&mut window, "select none")["selected"], 0);
    std::fs::remove_file(&files[1]).expect("a test file");
    assert_eq!(
        done(&mut window, "list --from 2 --count 1")["tracks"][0]["missing"],
        true
    );
    assert_eq!(done(&mut window, "remove --missing")["removed"], 1);
}

#[test]
fn tracks_are_added_moved_sorted_and_removed() {
    let mut window = Window::open("caller-add", Window::silent());
    let folder = Folder::new("caller-add-files");
    for (name, title) in [("b.flac", "Beta"), ("a.flac", "Alpha")] {
        std::fs::copy(
            tagged(&format!("caller-add-{name}"), title, "Kalyna Drift"),
            folder.0.join(name),
        )
        .expect("a copy");
    }
    let one = tone("caller-add-one.flac", "Zeta");
    let told = done(&mut window, &format!("add {}", one.display()));
    assert_eq!(
        (told["added"].clone(), told["tracks"].clone()),
        (1.into(), 1.into())
    );
    let told = done(
        &mut window,
        &format!("add {} --before 1 --play", folder.0.display()),
    );
    assert_eq!(told["added"], 2);
    assert_eq!(told["playing"]["track"]["place"], 1);
    let again = done(
        &mut window,
        &format!("add {} Z:/no-such.mp3", one.display()),
    );
    assert_eq!(
        (again["added"].clone(), again["already-there"].clone()),
        (0.into(), 1.into())
    );
    assert!(
        again["not-found"][0]
            .as_str()
            .unwrap_or_default()
            .ends_with("no-such.mp3")
    );
    assert!(failed(&mut window, "add Z:/no-such.mp3").starts_with("Nothing to add:"));
    let radio = done(&mut window, "add http://radio.example.com/live");
    assert_eq!(radio["tracks"], 4);

    window.finish_reading();
    assert_eq!(done(&mut window, "move 4 --before 1")["now-at"][0], 1);
    let sorted = done(&mut window, "sort title");
    // The station is named by its address, which sorts first.
    assert_eq!(sorted["first"][1], "Kalyna Drift - Alpha");
    assert_eq!(done(&mut window, "sort file-name")["tracks"], 4);
    assert_eq!(done(&mut window, "sort path")["tracks"], 4);
    assert_eq!(done(&mut window, "reverse")["tracks"], 4);
    assert_eq!(done(&mut window, "mix")["tracks"], 4);
    assert_eq!(done(&mut window, "remove 1")["tracks"], 3);
    assert_eq!(done(&mut window, "remove --all-but 1,2")["tracks"], 2);
    assert_eq!(done(&mut window, "move 1")["now-at"][0], 2);
}

#[test]
fn playlist_files_open_and_save_and_an_old_one_goes_to_the_bin() {
    let mut window = Window::open("caller-lists", Window::silent());
    window.update(|player, _, _| player.to_bin = record_bin);
    window.add(three_tones(), false);
    let folder = Folder::new("caller-lists-files");
    let list = folder.0.join("Evening.m3u8");
    let saved = done(&mut window, &format!("save-list {}", list.display()));
    assert_eq!(saved["tracks"], 3);
    assert!(saved.get("old-file").is_none());
    let again = done(&mut window, &format!("save-list {}", list.display()));
    assert_eq!(again["old-file"], "in the Recycle Bin");
    assert_eq!(
        BINNED.with(|binned| binned.borrow().clone()),
        std::slice::from_ref(&list)
    );
    assert!(failed(&mut window, "save-list D:/Evening.txt").contains(".m3u8"));

    done(&mut window, "remove 2-3");
    assert_eq!(
        done(&mut window, &format!("open-list {}", list.display()))["tracks"],
        3
    );
    let empty = folder.0.join("Empty.m3u");
    std::fs::write(&empty, "#EXTM3U\n").expect("a file");
    assert!(
        failed(&mut window, &format!("open-list {}", empty.display()))
            .starts_with("There is no track")
    );
    assert!(failed(&mut window, "open-list Z:/no-such.m3u").ends_with("isn't there."));
    let text = folder.0.join("Notes.txt");
    std::fs::write(&text, "Kurgan").expect("a file");
    assert_eq!(
        failed(&mut window, &format!("open-list {}", text.display())),
        "Only M3U, M3U8 and PLS playlists open."
    );
}

#[test]
fn files_go_to_the_bin_and_their_folders_open_on_request() {
    let mut window = Window::open("caller-files", Window::silent());
    window.update(|player, _, _| {
        player.to_bin = record_bin;
        player.reveal = record_reveal;
    });
    let files = three_tones();
    window.add(files.clone(), false);
    done(&mut window, "add http://radio.example.com/live");
    let opened = done(&mut window, "reveal 1");
    assert_eq!(
        opened["opened"][0],
        files[0].parent().unwrap().to_string_lossy().as_ref()
    );
    let deleted = done(&mut window, "delete-files 2 4");
    assert_eq!(deleted["deleted"], 1);
    assert!(
        deleted["kept"][0]
            .as_str()
            .unwrap_or_default()
            .contains("a station")
    );
    assert_eq!(
        BINNED.with(|binned| binned.borrow().clone()),
        [files[1].clone()]
    );
    assert_eq!(done(&mut window, "state")["playlist"]["tracks"], 3);
    assert!(failed(&mut window, "delete-files 3").starts_with("Nothing was deleted."));
}

#[test]
fn tags_are_told_and_written_with_the_values_from_before() {
    let mut window = Window::open("caller-tags", Window::silent());
    let folder = Folder::new("caller-tags-files");
    let path = folder.0.join("Obijmy.flac");
    std::fs::copy(tagged("caller-tags.flac", "Obijmy", "Okean Elzy"), &path).expect("a copy");
    window.add(vec![path.clone()], false);
    done(&mut window, "add http://radio.example.com/live");
    let cover_out = folder.0.join("cover.jpg");
    let told = done(
        &mut window,
        &format!("tags 1 --cover {}", cover_out.display()),
    );
    let track = &told["tracks"][0];
    assert_eq!(track["title"], "Obijmy");
    assert_eq!(track["cover"], false);
    assert_eq!(track["cover-not-saved"], "The track has no cover.");
    assert_eq!(track["format"], "FLAC 16 bit");
    assert_eq!(
        done(&mut window, "tags 2")["tracks"][0]["can't-be-edited"],
        "a station has no file to edit"
    );

    let written = done(
        &mut window,
        "set-tags 1 --title \"Obijmy (live)\" --genre Rock --year \"\"",
    );
    assert_eq!(written["written"], 1);
    assert_eq!(written["before"][0]["title"], "Obijmy");
    assert_eq!(written["before"][0]["genre"], "");
    let picture = folder.0.join("picture.png");
    std::fs::write(&picture, png_bytes(40, 40, 90)).expect("a picture");
    done(
        &mut window,
        &format!("set-tags 1 --cover {}", picture.display()),
    );
    let told = done(
        &mut window,
        &format!("tags 1 --cover {}", cover_out.display()),
    );
    assert_eq!(told["tracks"][0]["title"], "Obijmy (live)");
    assert_eq!(told["tracks"][0]["genre"], "Rock");
    assert_eq!(
        told["tracks"][0]["cover-saved-to"],
        cover_out.to_string_lossy().as_ref()
    );
    assert!(cover_out.exists());
    let removed = done(&mut window, "set-tags 1 --cover none");
    let kept = removed["before"][0]["cover"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(std::path::Path::new(&kept).exists(), "{kept}");
    let _ = std::fs::remove_file(&kept);

    assert_eq!(
        failed(&mut window, "set-tags 1 --track three"),
        "Track must be a whole number"
    );
    assert!(failed(&mut window, "set-tags 2 --title Jazz").starts_with("No file to write."));
    assert!(failed(&mut window, "set-tags 1 --cover Z:/no-such.png").starts_with("Couldn't read"));
    assert!(failed(&mut window, "set-tags 1 --found c1").starts_with("There is no candidate c1"));
    // A playing file is written when it ends.
    window.update(|player, _, _| player.write_tags = always_busy);
    let waiting = done(&mut window, "set-tags 1 --comment Encore");
    assert_eq!(waiting["written"], 0);
    assert!(waiting["written-when-it-stops-playing"].is_array());
}

#[test]
fn found_info_fills_what_is_empty_and_replaces_only_when_told() {
    let mut window = Window::open("caller-found", Window::silent());
    let folder = Folder::new("caller-found-files");
    let path = folder.0.join("Obijmy.flac");
    std::fs::copy(tagged("caller-found.flac", "Obijmy", "Kalyna Drift"), &path).expect("a copy");
    window.add(vec![path], false);
    window.update(|player, _, _| {
        player.lookup_client = Some(std::sync::Arc::new(FakeMusicBrainz(Ok(FOUND))));
    });
    let found = done(&mut window, "find-info 1");
    let first = &found["tracks"][0]["candidates"][0];
    assert_eq!(first["candidate"], "c1");
    assert_eq!(first["album"], "Gloria");
    assert_eq!(first["found-by"], "by name");
    let filled = done(&mut window, "set-tags 1 --found c1");
    assert_eq!(filled["before"][0]["album"], "");
    assert!(
        filled["before"][0].get("artist").is_none(),
        "a value it had stays"
    );
    let replaced = done(&mut window, "set-tags 1 --found c1 --replace");
    assert_eq!(replaced["before"][0]["artist"], "Kalyna Drift");
    assert_eq!(
        done(&mut window, "tags 1")["tracks"][0]["artist"],
        "Okean Elzy"
    );

    window.update(|player, _, _| {
        player.lookup_client = Some(std::sync::Arc::new(FakeMusicBrainz(Err("no network"))));
    });
    done(&mut window, "add http://radio.example.com/live");
    let second = folder.0.join("Vidpusty.flac");
    std::fs::copy(
        tagged("caller-found-2.flac", "Vidpusty", "Kalyna Drift"),
        &second,
    )
    .expect("a copy");
    window.add(vec![second], false);
    let offline = done(&mut window, "find-info all");
    assert_eq!(
        offline["tracks"].as_array().map(Vec::len),
        Some(2),
        "two files looked up in one batch"
    );
    assert!(
        offline["tracks"][0]["failed"]
            .as_str()
            .unwrap_or_default()
            .contains("no network")
    );
    assert!(
        offline["not-looked-up"][0]
            .as_str()
            .unwrap_or_default()
            .contains("station")
    );
}

#[test]
fn the_equalizer_and_its_presets_are_set_from_outside() {
    let mut window = Window::open("caller-equalizer", Window::silent());
    let told = done(&mut window, "equalizer");
    assert_eq!(told["on"], true);
    assert_eq!(told["bands"]["60"], 0.0);
    assert_eq!(done(&mut window, "equalizer off")["on"], false);
    assert_eq!(done(&mut window, "equalizer auto on")["auto"], true);
    assert_eq!(done(&mut window, "equalizer 1k +4.3")["bands"]["1k"], 4.5);
    assert_eq!(done(&mut window, "equalizer preamp -3")["preamp"], -3.0);
    let bands = done(&mut window, "equalizer bands 6 5 3 1 0 0 0 0 0 -1");
    assert_eq!(
        (bands["bands"]["60"].clone(), bands["bands"]["16k"].clone()),
        (6.0.into(), (-1.0).into())
    );

    assert_eq!(done(&mut window, "preset load Rock")["loaded"], "Rock");
    assert!(
        failed(&mut window, "preset load Dance")
            .starts_with("There is no preset \"Dance\". Presets: Rock,")
    );
    assert_eq!(
        done(&mut window, "preset save \"Late night\"")["own"][0],
        "Late night"
    );
    assert_eq!(
        failed(&mut window, "preset save Rock"),
        "A built-in preset has this name."
    );
    assert_eq!(
        done(&mut window, "preset rename \"Late night\" --to Night")["own"][0],
        "Night"
    );
    assert!(
        failed(&mut window, "preset rename Rock --to Stone")
            .contains("no preset of the user's own")
    );
    assert!(failed(&mut window, "preset delete Rock").contains("no preset of the user's own"));
    assert_eq!(
        done(&mut window, "preset delete Night")["own"],
        Value::Array(Vec::new())
    );
    let reset = done(&mut window, "preset reset");
    assert_eq!(reset["loaded"], Value::Null);
    assert_eq!(done(&mut window, "preset")["built-in"][0], "Rock");
}

#[test]
fn settings_are_told_and_set_by_name() {
    let mut window = Window::open("caller-settings", Window::silent());
    let told = done(&mut window, "settings");
    let names: Vec<&str> = told["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|setting| setting["setting"].as_str())
        .collect();
    assert_eq!(names.len(), commands::SETTINGS.len());
    // A hotkey is told the way its platform spells it, as Settings shows it.
    let ctrl_alt_s = if cfg!(target_os = "macos") {
        "Control+Option+S"
    } else {
        "Ctrl+Alt+S"
    };
    for (line, key, value) in [
        ("set always-on-top on", "always-on-top", "on"),
        ("set scale 125", "scale", "125"),
        ("set playlist-height 300", "playlist-height", "300"),
        ("set clock remaining", "clock", "remaining"),
        ("set track-card when-hidden", "track-card", "when-hidden"),
        ("set tray-animation off", "tray-animation", "off"),
        ("set output-device default", "output-device", "default"),
        ("set exclusive-mode off", "exclusive-mode", "off"),
        ("set replay-gain album", "replay-gain", "album"),
        ("set resume off", "resume", "off"),
        (
            "set visualization oscilloscope",
            "visualization",
            "oscilloscope",
        ),
        ("set spectrum-style line", "spectrum-style", "line"),
        ("set spectrum-bands thin", "spectrum-bands", "thin"),
        ("set spectrum-peaks off", "spectrum-peaks", "off"),
        ("set bar-falloff slowest", "bar-falloff", "slowest"),
        ("set peak-falloff fastest", "peak-falloff", "fastest"),
        (
            "set oscilloscope-style solid",
            "oscilloscope-style",
            "solid",
        ),
        ("set update-check on", "update-check", "on"),
        ("set hotkey-stop Ctrl+Alt+S", "hotkey-stop", ctrl_alt_s),
        ("set hotkey-stop none", "hotkey-stop", "none"),
        ("set track-card always", "track-card", "always"),
        ("set track-card off", "track-card", "off"),
        ("set replay-gain off", "replay-gain", "off"),
        ("set replay-gain track", "replay-gain", "track"),
        ("set visualization spectrum", "visualization", "spectrum"),
        ("set spectrum-style normal", "spectrum-style", "normal"),
        ("set spectrum-style fire", "spectrum-style", "fire"),
        ("set spectrum-bands thick", "spectrum-bands", "thick"),
        ("set oscilloscope-style dots", "oscilloscope-style", "dots"),
        (
            "set oscilloscope-style lines",
            "oscilloscope-style",
            "lines",
        ),
        ("set spectrum-peaks on", "spectrum-peaks", "on"),
        ("set visualization off", "visualization", "off"),
    ] {
        assert_eq!(done(&mut window, line)[key], value, "{line}");
    }
    assert_eq!(window.read(|player| player.settings.scale), 125);
    assert!(window.read(|player| player.settings.time_remaining));
    assert_eq!(done(&mut window, "set clock elapsed")["clock"], "elapsed");
    assert!(!window.read(|player| player.settings.time_remaining));
    assert_eq!(
        failed(&mut window, "set scale 90"),
        "scale can be 75 | 85 | 100 | 125 | 150 | 200; not \"90\"."
    );
    assert!(
        failed(&mut window, "set always-on-top maybe").starts_with("always-on-top can be on | off")
    );
    assert!(
        failed(&mut window, "set output-device Nowhere Speakers")
            .starts_with("There is no output device")
    );
    assert!(
        failed(&mut window, "set hotkey-next Ctrl+Alt+Nothing").starts_with("hotkey-next can be")
    );
    assert!(failed(&mut window, "set hotkey-stop Shift+Alt+B").contains("Previous"));
    let add_modifier = if cfg!(target_os = "macos") {
        "Add Cmd, Option or Control"
    } else {
        "Add Ctrl, Alt or Win"
    };
    assert!(failed(&mut window, "set hotkey-stop Shift+S").contains(add_modifier));
    assert!(failed(&mut window, "set clock soon").starts_with("clock can be"));
    assert!(failed(&mut window, "set visualization loud").starts_with("visualization can be"));
    for (line, name) in [
        ("set track-card sometimes", "track-card"),
        ("set replay-gain loud", "replay-gain"),
        ("set spectrum-style wavy", "spectrum-style"),
        ("set spectrum-bands wide", "spectrum-bands"),
        ("set oscilloscope-style smoke", "oscilloscope-style"),
        ("set bar-falloff never", "bar-falloff"),
    ] {
        assert!(
            failed(&mut window, line).starts_with(&format!("{name} can be")),
            "{line}"
        );
    }
    // A Mac has no page to open, so it says where the choice is made.
    if cfg!(windows) {
        assert_eq!(
            done(&mut window, "set default-player")["opened"],
            "the system's page for the default player"
        );
    } else {
        assert!(failed(&mut window, "set default-player").contains("Change All"));
    }
    assert_eq!(
        done(&mut window, "set hotkeys default")["hotkeys"],
        Value::Null
    );
    assert_eq!(
        window.read(|player| player.settings.hotkeys.clone()),
        crate::hotkeys::Bindings::default()
    );
}

#[test]
fn the_guide_for_ai_agents_comes_and_goes_with_its_switch() {
    let mut window = Window::open("caller-guide", Window::silent());
    let home = window
        .read(|player| player.home.clone())
        .expect("the test's own home");
    let guide = home.join(".agents/skills/bitstream/SKILL.md");
    let told = done(&mut window, "set tell-ai-agents on");
    assert_eq!(told["tell-ai-agents"], "on");
    assert!(
        told["folders"][0]
            .as_str()
            .is_some_and(|folder| folder.ends_with("bitstream"))
    );
    assert!(std::fs::read_to_string(&guide).is_ok_and(|text| text.contains("bitstream-do")));
    assert_eq!(
        done(&mut window, "set tell-ai-agents off")["tell-ai-agents"],
        "off"
    );
    assert!(!guide.exists());
    assert_eq!(
        window.read(|player| player.settings.skill_version.clone()),
        None
    );
    // The switch in Settings, General does the same.
    window.update(|player, window, cx| player.apply(Change::TellAiAgents(true), window, cx));
    assert!(guide.exists());
    assert_eq!(
        window
            .read(|player| player.settings.skill_version.clone())
            .as_deref(),
        Some(crate::skill::VERSION)
    );
    // With no home known, nothing can change, and the answer says why.
    window.update(|player, window, cx| {
        player.home = None;
        player.apply(Change::TellAiAgents(false), window, cx);
    });
    assert!(guide.exists());
    assert!(failed(&mut window, "set tell-ai-agents off").contains("home folder"));
}

#[test]
fn the_window_shows_hides_and_quits_on_request() {
    let mut window = Window::open("caller-window", Window::silent());
    window.add(three_tones(), false);
    for line in [
        "show",
        "show playlist",
        "show equalizer",
        "show info 1",
        "show search two",
    ] {
        let (answer, wants) = tell_wanting(&mut window, line);
        assert_eq!(
            answer,
            Answer::Done(serde_json::json!({ "window": "shown" })),
            "{line}"
        );
        assert!(wants.show && !wants.quit, "{line}");
    }
    assert!(window.read(|player| player.settings.show_equalizer));
    assert_eq!(
        window.read(|player| player.view.len()),
        1,
        "the search narrows the list"
    );
    let hidden = done(&mut window, "hide equalizer");
    assert_eq!(hidden["equalizer"], false);
    assert_eq!(done(&mut window, "hide playlist")["playlist"], false);
    // On macOS "hide" hides the whole app, which GPUI's test platform can't
    // do: there it is tried on the real one, like "minimize".
    if !cfg!(target_os = "macos") {
        assert_eq!(done(&mut window, "hide")["window"], "hidden");
    }
    // GPUI's test window can't be minimized: "minimize" is tried on the real one.
    let (answer, wants) = tell_wanting(&mut window, "quit");
    assert_eq!(
        answer,
        Answer::Done(serde_json::json!({ "quitting": true }))
    );
    assert!(wants.quit);
    assert!(failed(&mut window, "show info 9").starts_with("There is no track 9"));
}

#[test]
fn a_command_to_see_brings_up_the_part_it_is_about() {
    let mut window = Window::open("caller-show", Window::silent());
    window.add(three_tones(), false);
    let shown = |window: &mut Window, line: &str| {
        let (answer, wants) = tell_watching(window, line, Show::Yes, &mut |_| {});
        assert!(matches!(answer, Answer::Done(_)), "{line}: {answer:?}");
        wants.show
    };
    assert!(shown(&mut window, "equalizer 60 +3"));
    assert!(window.read(|player| player.settings.show_equalizer));
    assert!(!shown(&mut window, "hide playlist"), "hiding isn't shown");
    assert!(shown(&mut window, "move 3 --before 1"));
    assert!(window.read(|player| player.settings.show_playlist));
    assert_eq!(
        window.read(|player| player.playlist.entries()[0].meta.title.clone()),
        Some("Podil at Six".to_string())
    );
    for line in ["play 2", "tags 1", "set-tags 2 --year 2004", "volume 5"] {
        assert!(shown(&mut window, line), "{line}");
    }
    assert_eq!(
        window.read(|player| player.playlist.current().map(|(index, _)| index)),
        Some(1)
    );
}

#[test]
fn slow_sliders_glide_to_their_values() {
    let mut window = Window::open("caller-slow", Window::silent());
    let started = Instant::now();
    let mut volumes = Vec::new();
    let (answer, wants) = tell_watching(&mut window, "volume 30", Show::Slow, &mut |player| {
        volumes.push(player.settings.volume);
    });
    assert_eq!(answer, Answer::Done(serde_json::json!({ "volume": 30 })));
    assert!(wants.show);
    assert!(
        started.elapsed() >= Duration::from_millis(1800),
        "a second to look, a second to move"
    );
    assert!(
        volumes
            .iter()
            .any(|volume| *volume > 0.01 && *volume < 0.29),
        "the volume passes the values between: {volumes:?}"
    );
    assert!(
        volumes.windows(2).all(|pair| pair[1] >= pair[0]),
        "{volumes:?}"
    );
    let mut levels = Vec::new();
    tell_watching(&mut window, "preset load Rock", Show::Slow, &mut |player| {
        levels.push(player.eq.curve.bands[0]);
    });
    let rock = window.read(|player| player.eq.curve.bands[0]);
    assert!(rock > 0., "Rock lifts the lowest band");
    assert!(
        levels.iter().any(|level| *level > 0. && *level < rock),
        "{levels:?}"
    );
    assert!(window.read(|player| player.settings.show_equalizer));
    // Nothing to see moving: done at once.
    let quick = Instant::now();
    tell_watching(&mut window, "state", Show::Slow, &mut |_| {});
    assert!(quick.elapsed() < Duration::from_millis(900));
}

#[test]
fn a_slow_add_puts_the_tracks_in_one_by_one() {
    let mut window = Window::open("caller-slow-add", Window::silent());
    let line = three_tones().iter().fold("add".to_string(), |line, path| {
        format!("{line} \"{}\"", path.display())
    });
    // Every change of the player, as the window would draw it: the test
    // executor runs the add's own loop to its end between two looks.
    let lengths = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = lengths.clone();
    let player = window.player.clone();
    let _watching = window.cx.update(|_, cx| {
        cx.observe(&player, move |player, cx| {
            seen.borrow_mut().push(player.read(cx).playlist.len());
        })
    });
    let (answer, _) = tell_watching(&mut window, &line, Show::Slow, &mut |_| {});
    assert!(
        matches!(&answer, Answer::Done(told) if told["added"] == 3),
        "{answer:?}"
    );
    let mut lengths = lengths.borrow().clone();
    lengths.dedup();
    assert_eq!(lengths, [0, 1, 2, 3]);
}

#[test]
fn commands_after_a_slow_one_wait_their_turn() {
    let mut window = Window::open("caller-slow-turn", Window::silent());
    let (slow, slow_answers) = Call::showing(command("volume 40"), Show::Slow);
    let (quick, quick_answers) = Call::new(command("volume 10"));
    let mut callers = Callers::default();
    let mut calls = vec![slow, quick];
    let mut heard = Vec::new();
    for _ in 0..600 {
        let new = std::mem::take(&mut calls);
        window.update(|player, window, cx| callers.serve(new, player, window, cx));
        if let Ok(answer) = slow_answers.try_recv() {
            heard.push(("slow", answer));
        }
        if let Ok(answer) = quick_answers.try_recv() {
            heard.push(("quick", answer));
        }
        if heard.len() == 2 {
            break;
        }
        window.wait(15);
    }
    let order: Vec<&str> = heard.iter().map(|(who, _)| *who).collect();
    assert_eq!(order, ["slow", "quick"]);
    assert!((window.read(|player| player.settings.volume) - 0.1).abs() < 1e-6);
}

#[test]
fn an_update_check_that_reaches_nothing_says_so() {
    let mut window = Window::open("caller-update", Window::silent());
    window.update(|player, _, _| {
        player.update_feed = crate::update::Feed::at("http://127.0.0.1:9/latest.json");
    });
    assert!(failed(&mut window, "update check").starts_with("Couldn't reach GitHub for updates"));
}

/// What a command does in place of a playlist menu item (spec 8.1, parity).
/// A new item fails to compile here until it has its command.
fn told_by_menu(command: ListCommand) -> &'static str {
    use crate::playlist::CopyText;
    match command {
        ListCommand::AddFiles => "add D:/Music/Obijmy.mp3",
        ListCommand::AddFolder => "add D:/Music",
        ListCommand::AddUrl => "add http://radio.example.com/live",
        ListCommand::RemoveSelected => "remove selected",
        ListCommand::RemoveUnselected => "remove --all-but selected",
        ListCommand::RemoveMissing => "remove --missing",
        ListCommand::Clear => "remove all",
        ListCommand::SelectAll => "select all",
        ListCommand::SelectNone => "select none",
        ListCommand::InvertSelection => "select invert",
        ListCommand::Sort(SortKey::Title) => "sort title",
        ListCommand::Sort(SortKey::FileName) => "sort file-name",
        ListCommand::Sort(SortKey::Path) => "sort path",
        ListCommand::ShuffleList => "mix",
        ListCommand::Reverse => "reverse",
        ListCommand::OpenList => "open-list D:/Music/Evening.m3u8",
        ListCommand::SaveList => "save-list D:/Music/Evening.m3u8",
        ListCommand::Play => "play 1",
        ListCommand::Queue => "queue selected",
        ListCommand::FileInfo => "tags selected",
        // The paths and names are in every row of "list".
        ListCommand::Copy(CopyText::Path | CopyText::Name) => "list --selected",
        ListCommand::ShowInFiles => "reveal selected",
        ListCommand::DeleteFromDisk => "delete-files selected",
    }
}

fn told_by_preset(command: &PresetCommand) -> &'static str {
    match command {
        PresetCommand::Load(_) => "preset load Rock",
        PresetCommand::Save => "preset save Night",
        PresetCommand::Rename(_) => "preset rename Night --to Late",
        PresetCommand::Delete(_) => "preset delete Late",
        PresetCommand::Reset => "preset reset",
    }
}

fn told_by_setting(change: &Change) -> &'static str {
    match change {
        Change::AlwaysOnTop(_) => "set always-on-top on",
        Change::Scale(_) => "set scale 125",
        Change::TrackCard(_) => "set track-card off",
        Change::TrayAnimation(_) => "set tray-animation off",
        Change::OutputDevice(_) => "set output-device default",
        Change::ExclusiveMode(_) => "set exclusive-mode on",
        Change::ReplayGain(_) => "set replay-gain album",
        Change::Resume(_) => "set resume off",
        Change::Vis(_) => "set visualization off",
        Change::UpdateCheck(_) => "set update-check on",
        Change::TellAiAgents(_) => "set tell-ai-agents off",
        Change::Hotkey(..) => "set hotkey-next Ctrl+Alt+N",
        Change::ResetHotkeys => "set hotkeys default",
    }
}

fn told_by_hotkey(action: crate::hotkeys::Action) -> &'static str {
    use crate::hotkeys::Action;
    match action {
        Action::Previous => "previous",
        Action::PlayPause => "play",
        Action::Next => "next",
        Action::Stop => "stop",
        Action::VolumeUp => "volume +5",
        Action::VolumeDown => "volume -5",
        Action::ShowWindow => "show",
    }
}

fn told_by_tray(playback: Playback) -> &'static str {
    match playback {
        Playback::PlayPause | Playback::Play => "play",
        Playback::Pause => "pause",
        Playback::Stop => "stop",
        Playback::Next => "next",
        Playback::Previous => "previous",
        Playback::VolumeUp => "volume +5",
        Playback::VolumeDown => "volume -5",
    }
}

/// The window's keys, by their action's name; none for one without a command.
fn told_by_key(action: &str) -> Option<&'static str> {
    // A field turns the player's letters off with GPUI's empty action: the
    // letter is typed, nothing is told.
    if action == "zed::NoAction" {
        return Some("state");
    }
    Some(match action.strip_prefix("bitstream::")? {
        "Previous" => "previous",
        "Play" | "PlayPause" => "play",
        "Pause" => "pause",
        "Stop" => "stop",
        "Next" => "next",
        "SeekBack" => "seek -5",
        "SeekForward" => "seek +5",
        "VolumeUp" => "volume +5",
        "VolumeDown" => "volume -5",
        "OpenFiles" => "add D:/Music/Obijmy.mp3 --play",
        "CycleRepeat" => "repeat all",
        "ToggleShuffle" => "shuffle on",
        "FindTrack" => "show search obijmy",
        "QueueTracks" => "queue selected",
        "RemoveTracks" => "remove selected",
        "SelectAllTracks" => "select all",
        "OpenUrl" => "add http://radio.example.com/live",
        "CloseBar" => "show playlist",
        "OpenFileInfo" => "show info selected",
        "ScaleUp" | "ScaleDown" | "ScaleReset" => "set scale 100",
        "ToggleAlwaysOnTop" => "set always-on-top on",
        "OpenSettings" => "show settings",
        "Quit" => "quit",
        // Cmd+H and "hide" both hide the app on macOS.
        "HideWindow" | "HideApp" => "hide",
        "MinimizeWindow" => "minimize",
        _ => return None,
    })
}

/// The items of the Settings window, by their id: each has a command, or
/// only shows something "settings" or "update" tell.
fn told_by_item(id: &str) -> Option<&'static str> {
    Some(match id {
        "always-on-top" => "set always-on-top on",
        "scale" => "set scale 100",
        "track-card" => "set track-card always",
        "tray-animation" => "set tray-animation on",
        "launch-at-login" => "set launch-at-login on",
        "output-device" => "set output-device default",
        "exclusive-mode" => "set exclusive-mode off",
        "replay-gain" => "set replay-gain track",
        "resume" => "set resume on",
        "vis-mode" => "set visualization spectrum",
        "vis-style" => "set spectrum-style fire",
        "vis-bands" => "set spectrum-bands thick",
        "vis-peaks" => "set spectrum-peaks on",
        "vis-bar-falloff" => "set bar-falloff faster",
        "vis-peak-falloff" => "set peak-falloff medium",
        "vis-scope" => "set oscilloscope-style lines",
        "default-player" => "set default-player",
        "explorer-menu" => "set explorer-menu on",
        "update-check" => "set update-check off",
        "tell-ai-agents" => "set tell-ai-agents on",
        "updates" => "update check",
        "hotkey-reset" => "set hotkeys default",
        // What is only read: "settings" and "update" tell the version, the
        // formats are in the help, the links are pages, not settings.
        "formats" | "version" | "source" | "licences" | "log" => "settings",
        hotkey if hotkey.starts_with("hotkey-") => "set hotkey-next none",
        _ => return None,
    })
}

/// Parity (spec 8.1): everything a person can do in the window has a command
/// that does the same. The buttons and sliders do what keys and menus do
/// (play, the volume wedge, the EQ and PL buttons, the equalizer's sliders)
/// and are listed by hand at the end.
#[test]
fn everything_a_person_can_do_has_a_command() {
    let mut examples: Vec<&str> = Vec::new();
    for command in [
        ListCommand::AddFiles,
        ListCommand::AddFolder,
        ListCommand::AddUrl,
        ListCommand::RemoveSelected,
        ListCommand::RemoveUnselected,
        ListCommand::RemoveMissing,
        ListCommand::Clear,
        ListCommand::SelectAll,
        ListCommand::SelectNone,
        ListCommand::InvertSelection,
        ListCommand::Sort(SortKey::Title),
        ListCommand::Sort(SortKey::FileName),
        ListCommand::Sort(SortKey::Path),
        ListCommand::ShuffleList,
        ListCommand::Reverse,
        ListCommand::OpenList,
        ListCommand::SaveList,
        ListCommand::Play,
        ListCommand::Queue,
        ListCommand::FileInfo,
        ListCommand::Copy(crate::playlist::CopyText::Path),
        ListCommand::ShowInFiles,
        ListCommand::DeleteFromDisk,
    ] {
        examples.push(told_by_menu(command));
    }
    for command in [
        PresetCommand::Load(String::new()),
        PresetCommand::Save,
        PresetCommand::Rename(String::new()),
        PresetCommand::Delete(String::new()),
        PresetCommand::Reset,
    ] {
        examples.push(told_by_preset(&command));
    }
    for change in [
        Change::AlwaysOnTop(true),
        Change::Scale(100),
        Change::TrackCard(crate::settings::TrackCard::Off),
        Change::TrayAnimation(true),
        Change::OutputDevice(None),
        Change::ExclusiveMode(true),
        Change::ReplayGain(crate::settings::ReplayGain::Album),
        Change::Resume(true),
        Change::Vis(VisSettings::default()),
        Change::UpdateCheck(true),
        Change::TellAiAgents(false),
        Change::Hotkey(crate::hotkeys::Action::Next, None),
        Change::ResetHotkeys,
    ] {
        examples.push(told_by_setting(&change));
    }
    examples.extend(crate::hotkeys::Action::ALL.into_iter().map(told_by_hotkey));
    for playback in [
        Playback::PlayPause,
        Playback::Play,
        Playback::Pause,
        Playback::Stop,
        Playback::Next,
        Playback::Previous,
        Playback::VolumeUp,
        Playback::VolumeDown,
    ] {
        examples.push(told_by_tray(playback));
    }
    for binding in crate::ui::app::window_bindings() {
        let name = binding.action().name();
        // Hide Others (Option+Cmd+H on macOS) hides the other apps and leaves
        // the player as it is: there is nothing of the player's to tell.
        if name == "bitstream::HideOtherApps" {
            continue;
        }
        examples.push(
            told_by_key(name).unwrap_or_else(|| panic!("the key action {name} has no command")),
        );
    }
    for item in crate::ui::settings_window::ITEMS {
        examples.push(
            told_by_item(item.id)
                .unwrap_or_else(|| panic!("the Settings item {} has no command", item.id)),
        );
    }
    examples.extend([
        // The transport buttons, Open, Shuffle, Repeat, EQ and PL.
        "previous",
        "play",
        "pause",
        "stop",
        "next",
        "add D:/Music/Obijmy.mp3 --play",
        "shuffle off",
        "repeat one",
        "show equalizer",
        "hide playlist",
        // The sliders: seek, volume, balance, the equalizer's and its switches.
        "seek 1:00",
        "volume 50",
        "balance center",
        "equalizer 60 +3",
        "equalizer preamp -2",
        "equalizer on",
        "equalizer auto off",
        // The clock, a click on the visualization, the playlist's height.
        "set clock remaining",
        "set visualization oscilloscope",
        "set playlist-height 400",
        // The title strip: its menu, Minimize and Close.
        "minimize",
        "hide",
    ]);
    for example in examples {
        assert!(commands::read(&words(example)).is_ok(), "{example}");
    }
}

/// What stands in for the Recycle Bin when the file has to be gone from its
/// place: it is moved beside it.
fn move_aside(files: &[PathBuf]) -> anyhow::Result<()> {
    for file in files {
        std::fs::rename(file, file.with_extension("binned"))?;
    }
    Ok(())
}

fn full_bin(_: &[PathBuf]) -> anyhow::Result<()> {
    anyhow::bail!("the bin is full")
}

#[test]
fn a_cover_never_writes_over_what_is_there() {
    let mut window = Window::open("caller-cover-over", Window::silent());
    let folder = Folder::new("caller-cover-over-files");
    let path = folder.0.join("Obijmy.flac");
    let covered = with_cover("caller-cover-over.flac", Some(&png_bytes(32, 32, 9)));
    std::fs::copy(covered, &path).expect("a copy");
    window.add(vec![path], false);
    let taken = folder.0.join("Other.mp3");
    std::fs::write(&taken, b"a song").expect("a file");
    let ask = format!("tags 1 --cover {}", taken.display());

    window.update(|player, _, _| player.to_bin = full_bin);
    let kept = done(&mut window, &ask);
    assert!(
        kept["tracks"][0]["cover-not-saved"]
            .as_str()
            .unwrap_or_default()
            .contains("couldn't go to the Recycle Bin"),
        "{kept}"
    );
    assert_eq!(std::fs::read(&taken).expect("the file"), b"a song");

    window.update(|player, _, _| player.to_bin = move_aside);
    let saved = done(&mut window, &ask);
    assert_eq!(saved["tracks"][0]["old-file"], "in the Recycle Bin");
    assert_eq!(
        std::fs::read(taken.with_extension("binned")).expect("the old file"),
        b"a song"
    );
    assert!(
        std::fs::read(&taken)
            .expect("the cover")
            .starts_with(&[0xFF, 0xD8])
    );

    // A folder would go to the bin with all that is in it.
    let told = done(
        &mut window,
        &format!("tags 1 --cover {}", folder.0.display()),
    );
    assert!(
        told["tracks"][0]["cover-not-saved"]
            .as_str()
            .unwrap_or_default()
            .ends_with("is a folder. Name a file.")
    );
    assert!(taken.exists());
}

#[test]
fn a_cover_file_too_large_is_refused() {
    let mut window = Window::open("caller-cover-large", Window::silent());
    let folder = Folder::new("caller-cover-large-files");
    let path = folder.0.join("Obijmy.flac");
    std::fs::copy(tagged("caller-large.flac", "Obijmy", "Kalyna Drift"), &path).expect("a copy");
    window.add(vec![path], false);
    let huge = folder.0.join("huge.jpg");
    std::fs::File::create(&huge)
        .and_then(|file| file.set_len(51 * 1024 * 1024))
        .expect("a large file");
    assert_eq!(
        failed(
            &mut window,
            &format!("set-tags 1 --cover {}", huge.display())
        ),
        "can't use this picture: it is larger than 50 MB"
    );
}

/// One look of the main loop as of `now`, with no background work run after
/// the closure.
fn serve_once(
    window: &mut Window,
    callers: &mut Callers,
    now: Instant,
    calls: Vec<Call<commands::Command>>,
) {
    window.update(|player, window, cx| {
        callers.serve_at(now, calls, player, window, cx);
    });
}

/// Look until `answers` has its answer.
fn heard(
    window: &mut Window,
    callers: &mut Callers,
    answers: &std::sync::mpsc::Receiver<Answer>,
) -> Value {
    for _ in 0..600 {
        serve_once(window, callers, Instant::now(), Vec::new());
        match answers.try_recv() {
            Ok(Answer::Done(told)) => return told,
            Ok(other) => panic!("{other:?}"),
            Err(_) => window.wait(15),
        }
    }
    panic!("no answer");
}

#[test]
fn a_command_held_in_the_queue_still_waits_for_its_track() {
    let mut window = Window::open("caller-queued", Window::silent());
    window.add(three_tones(), false);
    window.update(|player, _, _| player.loading = Some(crate::ui::from_outside::Loading::Resume));
    let mut callers = Callers::default();
    let came = Instant::now();
    let (call, answers) = Call::new(command("play 2"));
    serve_once(&mut window, &mut callers, came, vec![call]);
    assert!(
        answers.try_recv().is_err(),
        "held while the last track loads"
    );
    let later = came + std::time::Duration::from_secs(6);
    serve_once(&mut window, &mut callers, later, Vec::new());
    assert!(answers.try_recv().is_err(), "begun, its track not open yet");
    let told = heard(&mut window, &mut callers, &answers);
    assert_eq!(told["state"], "playing");
    assert_eq!(told["track"]["place"], 2);
}

#[test]
fn adding_to_play_is_answered_once_the_first_track_opened_or_failed() {
    let mut window = Window::open("caller-add-play", Window::silent());
    let files = three_tones();
    let line = |files: &[PathBuf]| {
        let named: Vec<String> = files
            .iter()
            .map(|file| format!("\"{}\"", file.display()))
            .collect();
        format!("add {} --play", named.join(" "))
    };
    let told = done(&mut window, &line(&files));
    assert_eq!(told["added"], 3);
    assert_eq!(told["playing"]["state"], "playing", "{told}");

    let folder = Folder::new("caller-add-play-broken");
    let broken = folder.0.join("window-caller-add-broken.flac");
    std::fs::write(&broken, b"no sound in here").expect("a file");
    let told = done(&mut window, &line(&[broken]));
    assert_eq!(told["added"], 1);
    assert!(
        told["playing"]["error"]
            .as_str()
            .is_some_and(|error| error.contains("window-caller-add-broken")),
        "{told}"
    );
}

#[test]
fn the_disk_is_asked_off_the_windows_thread() {
    let mut window = Window::open("caller-off-thread", Window::silent());
    window.update(|player, _, _| player.to_bin = record_bin);
    window.add(three_tones(), false);
    let folder = Folder::new("caller-off-thread-files");
    let song = folder.0.join("Late.flac");
    let list = folder.0.join("Late.m3u8");
    let saved = folder.0.join("Saved.m3u8");
    let source = tone("caller-off-thread.flac", "Late");

    // Each file appears after the command was taken: only work that runs
    // later, off this thread, finds it there.
    let mut callers = Callers::default();
    let mut begin = |window: &mut Window, line: String, then: &dyn Fn()| {
        let (call, answers) = Call::new(command(&line));
        window.update(|player, window, cx| {
            callers.serve(vec![call], player, window, cx);
            then();
        });
        heard(window, &mut callers, &answers)
    };
    let told = begin(&mut window, format!("add \"{}\"", song.display()), &|| {
        std::fs::copy(&source, &song).expect("a copy");
    });
    assert_eq!(told["added"], 1);
    let told = begin(
        &mut window,
        format!("open-list \"{}\"", list.display()),
        &|| {
            std::fs::write(&list, format!("{}\n", song.display())).expect("a list");
        },
    );
    assert_eq!(told["tracks"], 1);
    let told = begin(
        &mut window,
        format!("save-list \"{}\"", saved.display()),
        &|| {
            std::fs::write(&saved, "#EXTM3U\n").expect("a list");
        },
    );
    assert_eq!(told["old-file"], "in the Recycle Bin");
}

#[test]
fn numbers_that_count_from_nothing_are_refused_over_the_channel() {
    let mut window = Window::open("caller-zero", Window::silent());
    window.add(three_tones(), false);
    for sent in [
        commands::Command::Play(Some(commands::Track::Place(0))),
        commands::Command::Select(commands::Selection::Tracks(vec![commands::Which::Places(
            0, 2,
        )])),
        commands::Command::SetTags(commands::TagChange {
            tracks: vec![commands::Which::All],
            found: Some(0),
            ..commands::TagChange::default()
        }),
    ] {
        let (call, answers) = Call::new(sent.clone());
        serve_once(
            &mut window,
            &mut Callers::default(),
            Instant::now(),
            vec![call],
        );
        assert!(
            matches!(answers.try_recv(), Ok(Answer::Misunderstood(_))),
            "{sent:?}"
        );
    }
}

#[test]
fn quit_from_outside_leaves_typed_tags_alone() {
    let mut window = Window::open("caller-quit-typed", Window::silent());
    open_tags_for(
        &mut window,
        &[tagged("caller-quit.flac", "First Light", "Kalyna Drift")],
    );
    type_tag(&mut window, "Title", "Second Light");
    for line in ["quit", "update install"] {
        let (answer, wants) = tell_wanting(&mut window, line);
        let Answer::Failed(why) = answer else {
            panic!("{line}: {answer:?}");
        };
        assert!(why.contains("File info holds changes"), "{why}");
        assert!(!wants.quit);
    }
    assert_eq!(tag_text(&mut window, "Title"), "Second Light");
}

#[test]
fn exclusive_mode_is_refused_where_there_is_none() {
    let mut window = Window::open("caller-exclusive", Window::silent());
    if cfg!(windows) {
        assert_eq!(
            done(&mut window, "set exclusive-mode on")["exclusive-mode"],
            "on"
        );
    } else {
        assert_eq!(
            failed(&mut window, "set exclusive-mode on"),
            "Exclusive mode exists on Windows only."
        );
        assert!(!window.read(|player| player.settings.exclusive_mode));
    }
}

/// A call that comes while the system holds the window (its menu open, on
/// Windows its frame dragged) waits for the next look and is answered then,
/// instead of being dropped with its caller left to time out. Calling from
/// inside the window's own update makes the window unreachable the same way.
#[test]
fn a_call_that_finds_the_window_held_is_answered_at_the_next_look() {
    let mut window = Window::open("caller-held", Window::silent());
    let handle = window.cx.update(|window, _| window.window_handle());
    let player = window.player.clone();
    let (call, answers) = Call::new(command("volume 30"));
    let mut callers = Callers::default();
    let mut calls = vec![call];
    let wants = window
        .update(|_, _, cx| callers.serve_through(handle, &player, std::mem::take(&mut calls), cx));
    assert_eq!(wants, Wants::default());
    assert!(answers.try_recv().is_err(), "held: no answer yet");
    callers.serve_through(handle, &player, Vec::new(), &mut window.cx);
    window.settle();
    assert!(
        matches!(answers.try_recv(), Ok(Answer::Done(_))),
        "answered at the next look"
    );
    assert!((window.read(|player| player.settings.volume) - 0.3).abs() < 1e-6);
}

/// The same for a command that brings the window up: the main loop tries
/// again at its next look while the window can't be reached.
#[test]
fn bringing_up_a_held_window_says_so_and_works_once_it_is_free() {
    let mut window = Window::open("show-held", Window::silent());
    let handle = window.cx.update(|window, _| window.window_handle());
    assert!(!window.update(|_, _, cx| crate::ui::platform::bring_up(handle, cx)));
    assert!(crate::ui::platform::bring_up(handle, &mut window.cx));
}
