//! The command line, and a second launch handing its files to the copy that
//! runs (spec 8, BS25). Only one Bitstream runs at a time: `bitstream a.mp3`,
//! a double click on a file or "Play in Bitstream" in Explorer started while
//! it runs writes the files into a request in the data folder and exits; the
//! running copy takes the request on its next look and treats the files like
//! a double click.
//!
//! Explorer starts one process per selected file, at almost the same moment,
//! so requests that arrive close together are gathered into one: the files
//! go to the playlist in the order they came and only the first plays.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Started at login: stay hidden in the tray.
pub const MINIMIZED_ARG: &str = crate::autostart::MINIMIZED_ARG;
/// Asks a running Bitstream to quit and waits for it to exit: the installer
/// and the uninstaller run it before they replace or remove the executable.
pub const QUIT_ARG: &str = "--quit";
/// "Add to Bitstream": the files go to the end of the playlist and nothing
/// else changes.
pub const ADD_ARG: &str = "--add";
/// The uninstaller takes Bitstream's Explorer menu entries away with it.
pub const REMOVE_EXPLORER_MENU_ARG: &str = "--remove-explorer-menu";
/// The installer registers the file types (spec 8) and moves an Explorer
/// menu the user turned on to the copy it installed.
pub const REGISTER_FILE_TYPES_ARG: &str = "--register-file-types";
/// The uninstaller takes the file types away.
pub const REMOVE_FILE_TYPES_ARG: &str = "--remove-file-types";
/// The installer puts the guide for AI agents into their folders, unless the
/// user switched it off (spec 8.1, BS64).
pub const REGISTER_SKILL_ARG: &str = "--register-skill";
/// The uninstaller takes it away.
pub const REMOVE_SKILL_ARG: &str = "--remove-skill";

/// What this launch was asked for.
#[derive(Debug, Default, PartialEq)]
pub struct Launch {
    pub minimized: bool,
    pub quit: bool,
    pub remove_explorer_menu: bool,
    pub register_file_types: bool,
    pub remove_file_types: bool,
    pub register_skill: bool,
    pub remove_skill: bool,
    /// Files and folders named on the command line.
    pub open: Open,
}

/// Files for the playlist: added to the end, the first of them playing when
/// `play` (a double click, "Play in Bitstream"), or only added.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Open {
    pub files: Vec<PathBuf>,
    pub play: bool,
}

/// Read the command line, without the program name. Words starting with
/// "--" are switches; one Bitstream doesn't know is ignored.
pub fn parse_args(args: impl IntoIterator<Item = OsString>) -> Launch {
    let mut launch = Launch {
        open: Open {
            files: Vec::new(),
            play: true,
        },
        ..Launch::default()
    };
    for arg in args {
        match arg.to_str() {
            Some(MINIMIZED_ARG) => launch.minimized = true,
            Some(QUIT_ARG) => launch.quit = true,
            Some(ADD_ARG) => launch.open.play = false,
            Some(REMOVE_EXPLORER_MENU_ARG) => launch.remove_explorer_menu = true,
            Some(REGISTER_FILE_TYPES_ARG) => launch.register_file_types = true,
            Some(REMOVE_FILE_TYPES_ARG) => launch.remove_file_types = true,
            Some(REGISTER_SKILL_ARG) => launch.register_skill = true,
            Some(REMOVE_SKILL_ARG) => launch.remove_skill = true,
            Some(switch) if switch.starts_with("--") => {}
            // Against this process's folder: the running copy that gets the
            // request, and the saved playlist, know nothing about it. Only
            // an empty word has no absolute form.
            _ => {
                let path = PathBuf::from(arg);
                launch
                    .open
                    .files
                    .push(std::path::absolute(&path).unwrap_or(path));
            }
        }
    }
    launch
}

/// The files of a macOS open-documents event, which come as `file://`
/// addresses. Anything else (a web address) is not a file to add.
pub fn files_from_urls(urls: &[String]) -> Vec<PathBuf> {
    urls.iter()
        .filter(|url| url.starts_with("file://"))
        .filter_map(|url| match crate::playlist::Location::parse(url) {
            crate::playlist::Location::File(path) => Some(path),
            crate::playlist::Location::Url(_) => None,
        })
        .collect()
}

/// The ending of a request's file name.
const REQUEST_SUFFIX: &str = ".open-request";

/// Hand `open` to the running copy: written under a temporary name and then
/// renamed, so the running copy never reads half a request. The name starts
/// with the time, so requests are taken in the order they were made.
pub fn send(dir: &Path, open: &Open) -> Result<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!("{nanos:024}-{}{REQUEST_SUFFIX}", std::process::id());
    let text = serde_json::to_string(open).context("serialize the request")?;
    let temp = dir.join(format!("{name}.tmp"));
    std::fs::write(&temp, text).with_context(|| format!("cannot write {}", temp.display()))?;
    std::fs::rename(&temp, dir.join(&name))
        .with_context(|| format!("cannot hand the files over in {}", dir.display()))
}

/// Remove the requests written before `started`: left from a run that ended
/// before it took them. One written since is a process Explorer started
/// beside this one, and it stays for the main loop to take.
pub fn drop_stale(dir: &Path, started: SystemTime) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let started = started
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    for path in read.filter_map(|entry| entry.ok().map(|entry| entry.path())) {
        let written = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| name.ends_with(REQUEST_SUFFIX))
            .and_then(|name| name.split('-').next())
            .and_then(|nanos| nanos.parse::<u128>().ok());
        if written.is_some_and(|written| written < started) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Every request waiting in `dir`, oldest first; each is taken once. A file
/// that can't be read is dropped with a log line.
pub fn take(dir: &Path) -> Vec<Open> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<PathBuf> = read
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(REQUEST_SUFFIX))
        })
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path);
            let _ = std::fs::remove_file(&path);
            match text.map(|text| serde_json::from_str::<Open>(&text)) {
                Ok(Ok(open)) => Some(open),
                Ok(Err(e)) => {
                    log::warn!("cannot read the request {}: {e}", path.display());
                    None
                }
                Err(e) => {
                    log::warn!("cannot read the request {}: {e}", path.display());
                    None
                }
            }
        })
        .collect()
}

/// How long the running copy waits after a request for more of the same
/// batch: Explorer starts its processes within a few tenths of a second.
pub const SETTLE: Duration = Duration::from_millis(300);

/// Requests gathered until they stop coming.
#[derive(Debug, Default)]
pub struct Batch {
    files: Vec<PathBuf>,
    play: bool,
    last: Option<Instant>,
}

impl Batch {
    pub fn push(&mut self, open: Open, now: Instant) {
        self.files.extend(open.files);
        self.play |= open.play;
        self.last = Some(now);
    }

    /// The gathered files, once [`SETTLE`] has passed without a new request.
    pub fn ready(&mut self, now: Instant) -> Option<Open> {
        let last = self.last?;
        if now.duration_since(last) < SETTLE {
            return None;
        }
        let batch = std::mem::take(self);
        (!batch.files.is_empty()).then_some(Open {
            files: batch.files,
            play: batch.play,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Launch {
        parse_args(words.iter().map(OsString::from))
    }

    fn absolute(path: &str) -> PathBuf {
        std::path::absolute(path).unwrap()
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir()
                .join(format!("bitstream-instance-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn files_on_the_command_line_play_like_a_double_click() {
        let launch = args(&[r"D:\Music\Okean Elzy\Obijmy.flac", "D:/Music/Gloria"]);
        assert_eq!(
            launch.open.files,
            [
                absolute(r"D:\Music\Okean Elzy\Obijmy.flac"),
                absolute("D:/Music/Gloria")
            ]
        );
        assert!(launch.open.play);
        assert!(!launch.minimized && !launch.quit);
    }

    #[test]
    fn a_relative_path_is_taken_from_the_launching_folder() {
        let file = &args(&["Music/song.mp3"]).open.files[0];
        assert!(file.is_absolute());
        assert_eq!(
            *file,
            std::env::current_dir().unwrap().join("Music/song.mp3")
        );
    }

    #[test]
    fn switches_are_told_apart_from_files() {
        let launch = args(&["--add", "a.mp3", "--minimized", "--future-switch"]);
        assert_eq!(launch.open.files, [absolute("a.mp3")]);
        assert!(!launch.open.play, "Add to Bitstream only adds");
        assert!(launch.minimized);
        assert!(args(&["--quit"]).quit);
        assert!(args(&["--remove-explorer-menu"]).remove_explorer_menu);
        assert!(args(&["--register-file-types"]).register_file_types);
        assert!(args(&["--remove-file-types"]).remove_file_types);
        assert!(args(&["--register-skill"]).register_skill);
        assert!(args(&["--remove-skill"]).remove_skill);
        assert_eq!(args(&[]).open.files, Vec::<PathBuf>::new());
    }

    #[test]
    fn a_request_reaches_the_running_copy_once_and_in_order() {
        let dir = TempDir::new("requests");
        let first = Open {
            files: vec![PathBuf::from("D:/Music/Їжак.mp3")],
            play: true,
        };
        let second = Open {
            files: vec![PathBuf::from("D:/Music/b.flac"), PathBuf::from("c.wav")],
            play: false,
        };
        send(&dir.0, &first).unwrap();
        send(&dir.0, &second).unwrap();
        std::fs::write(dir.0.join("settings.json"), "{}").unwrap();
        assert_eq!(take(&dir.0), [first, second]);
        assert!(take(&dir.0).is_empty(), "taken once");
        assert!(dir.0.join("settings.json").exists(), "other files stay");
    }

    /// A start drops what an earlier run left, not what the processes
    /// Explorer started beside it have written since.
    #[test]
    fn a_start_drops_only_the_requests_from_before_it() {
        let dir = TempDir::new("stale");
        let old = Open {
            files: vec![PathBuf::from("D:/Music/old.mp3")],
            play: true,
        };
        let new = Open {
            files: vec![PathBuf::from("D:/Music/new.mp3")],
            play: true,
        };
        send(&dir.0, &old).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let started = SystemTime::now();
        send(&dir.0, &new).unwrap();
        std::fs::write(dir.0.join("settings.json"), "{}").unwrap();
        drop_stale(&dir.0, started);
        assert_eq!(take(&dir.0), [new]);
        assert!(dir.0.join("settings.json").exists(), "other files stay");
    }

    #[test]
    fn a_half_written_or_broken_request_is_not_taken() {
        let dir = TempDir::new("broken");
        std::fs::write(dir.0.join("1-2.open-request.tmp"), "{\"files\":[").unwrap();
        std::fs::write(dir.0.join("1-3.open-request"), "not json").unwrap();
        assert!(take(&dir.0).is_empty());
        assert!(
            dir.0.join("1-2.open-request.tmp").exists(),
            "still being written"
        );
        assert!(!dir.0.join("1-3.open-request").exists(), "dropped");
        assert!(take(&std::env::temp_dir().join("no-such-bitstream-dir")).is_empty());
    }

    #[test]
    fn finder_s_file_addresses_become_paths() {
        let urls = [
            "file:///Users/olena/Music/Okean%20Elzy/Obijmy.flac".to_string(),
            "https://example.com/stream".to_string(),
        ];
        assert_eq!(
            files_from_urls(&urls),
            [PathBuf::from("/Users/olena/Music/Okean Elzy/Obijmy.flac")]
        );
    }

    #[test]
    fn requests_close_together_are_one_batch() {
        let start = Instant::now();
        let mut batch = Batch::default();
        assert_eq!(batch.ready(start), None, "nothing waits");
        let open = |name: &str, play: bool| Open {
            files: vec![PathBuf::from(name)],
            play,
        };
        batch.push(open("1.mp3", true), start);
        batch.push(open("2.mp3", true), start + Duration::from_millis(120));
        assert_eq!(batch.ready(start + Duration::from_millis(300)), None);
        let ready = batch
            .ready(start + Duration::from_millis(120) + SETTLE)
            .unwrap();
        assert_eq!(
            ready.files,
            [PathBuf::from("1.mp3"), PathBuf::from("2.mp3")]
        );
        assert!(ready.play);
        assert_eq!(batch.ready(start + SETTLE * 4), None, "taken once");
        batch.push(open("3.mp3", false), start);
        assert!(!batch.ready(start + SETTLE).unwrap().play, "only added");
    }
}
