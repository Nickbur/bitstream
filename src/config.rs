//! Filesystem locations and app identity.
//!
//! Debug builds run as a separate "Bitstream-Dev" app, with their own data
//! folder, settings, log, login item and single-instance lock, so developing
//! never touches an installed Bitstream.

use anyhow::{Context, Result};
use directories::ProjectDirs;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[cfg(not(debug_assertions))]
pub const APP_NAME: &str = "Bitstream";
#[cfg(debug_assertions)]
pub const APP_NAME: &str = "Bitstream-Dev";

/// The product name the window shows, the same in debug builds: the title
/// strip is part of the design the owner reviews.
pub const PRODUCT_NAME: &str = "Bitstream";

pub const QUALIFIER: &str = "net";
pub const ORGANIZATION: &str = "burakov";

/// Stable id used for the single-instance guard (see [`single_instance_id`]).
#[cfg(not(debug_assertions))]
const SINGLE_INSTANCE_ID: &str = "net.burakov.bitstream.instance";
#[cfg(debug_assertions)]
const SINGLE_INSTANCE_ID: &str = "net.burakov.bitstream-dev.instance";

/// The app bundle's id on macOS (`identifier` in `Cargo.toml`).
#[cfg(target_os = "macos")]
pub const BUNDLE_ID: &str = "net.burakov.Bitstream";

pub fn project_dirs() -> Result<ProjectDirs> {
    ProjectDirs::from(QUALIFIER, ORGANIZATION, APP_NAME)
        .context("cannot resolve platform project directories")
}

/// The per-user data folder (settings, log), created if missing. A debug
/// scenario has a folder of its own (spec 13).
pub fn data_dir(dirs: &ProjectDirs) -> Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(stage) = crate::scenario::running() {
        return Ok(stage.data_dir.clone());
    }
    let dir = dirs.data_dir();
    std::fs::create_dir_all(dir)
        .with_context(|| format!("cannot create data dir {}", dir.display()))?;
    Ok(dir.to_path_buf())
}

/// Whether this run is a debug scenario (spec 13), which leaves the system
/// alone: no single-instance lock, global hotkeys or media keys, and no
/// change to the login item or the Explorer menu.
#[cfg(debug_assertions)]
pub fn sandboxed() -> bool {
    crate::scenario::running().is_some()
}

#[cfg(not(debug_assertions))]
pub fn sandboxed() -> bool {
    false
}

/// The single-instance guard's name. On macOS the guard locks a *file* at this
/// path, so it must be absolute: a bare name would land in the current
/// directory, which is the read-only `/` when Bitstream is started at login or
/// from Finder. Elsewhere it names a mutex (Windows) or an abstract socket
/// (Linux), where a plain id is required.
pub fn single_instance_id(data_dir: &Path) -> String {
    if cfg!(target_os = "macos") {
        data_dir
            .join("bitstream.instance")
            .to_string_lossy()
            .into_owned()
    } else {
        SINGLE_INSTANCE_ID.to_string()
    }
}

pub fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

/// The playlist, saved after every change (spec 6).
pub fn playlist_path(data_dir: &Path) -> PathBuf {
    data_dir.join("playlist.json")
}

/// The equalizer: its curve, own presets and AUTO's choices (spec 5).
pub fn equalizer_path(data_dir: &Path) -> PathBuf {
    data_dir.join("equalizer.json")
}

/// How often and when each track played (spec 9, BS61).
pub fn plays_path(data_dir: &Path) -> PathBuf {
    data_dir.join("plays.json")
}

/// The track and position to open at the next launch (spec 9).
pub fn resume_path(data_dir: &Path) -> PathBuf {
    data_dir.join("resume.json")
}

/// Log file written by release builds (debug builds log to the console).
pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("bitstream.log")
}

/// Flag file a second launch creates to ask the running instance to show its
/// window.
pub fn show_request_path(data_dir: &Path) -> PathBuf {
    data_dir.join("show-window.request")
}

/// Flag file `bitstream --quit` creates to ask the running instance to quit,
/// so an installer or uninstaller can replace or remove the executable.
pub fn quit_request_path(data_dir: &Path) -> PathBuf {
    data_dir.join("quit.request")
}

/// `path` with `ending` after its whole name: "settings.json.tmp".
fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ending);
    PathBuf::from(name)
}

/// The data files of this run that couldn't be used, each with whether it
/// could be moved aside. Kept here because they are read before there is a
/// window to say it in.
static DAMAGED: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());

fn damaged_files() -> MutexGuard<'static, BTreeMap<PathBuf, bool>> {
    DAMAGED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the file at `path` couldn't be used when it was read: `Some(true)`
/// when it is kept as `.damaged`, `Some(false)` when it couldn't be moved and
/// stays where it was.
pub fn damaged(path: &Path) -> Option<bool> {
    damaged_files().get(path).copied()
}

/// A data file as `parse` reads it; none when there is no file yet or it
/// can't be used. An unusable file is moved aside to `<name>.damaged`, so the
/// next save doesn't destroy what the user had in it.
pub fn read_data<T, E: std::fmt::Display>(
    path: &Path,
    parse: impl FnOnce(&str) -> Result<T, E>,
) -> Option<T> {
    let problem = match std::fs::read_to_string(path) {
        Ok(text) => match parse(&text) {
            Ok(value) => {
                damaged_files().remove(path);
                return Some(value);
            }
            Err(e) => format!("cannot parse {}: {e}", path.display()),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => return None,
        Err(e) => format!("cannot read {}: {e}", path.display()),
    };
    let aside = beside(path, ".damaged");
    let moved = std::fs::rename(path, &aside);
    match &moved {
        Ok(()) => log::warn!("{problem}; kept as {}", aside.display()),
        Err(e) => log::warn!("{problem}; cannot move it aside: {e}"),
    }
    damaged_files().insert(path.to_path_buf(), moved.is_ok());
    None
}

/// Replace the file at `path` with `text` through a temporary file that is on
/// the disk before it takes the name, so a crash, a full disk or a power cut
/// leaves the previous file whole. A damaged file that couldn't be moved
/// aside is never written over.
pub fn write_atomic(path: &Path, text: &str) -> Result<()> {
    if damaged(path) == Some(false) {
        anyhow::bail!(
            "{} couldn't be read or moved aside, so it is not written over",
            path.display()
        );
    }
    let temp = beside(path, ".tmp");
    let written = File::create(&temp)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .with_context(|| format!("cannot write {}", temp.display()))
        .and_then(|()| {
            std::fs::rename(&temp, path)
                .with_context(|| format!("cannot replace {}", path.display()))
        });
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
        return written;
    }
    // The new name is on the disk only once its folder is; Windows has no
    // way to ask for that.
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        let _ = File::open(folder).and_then(|folder| folder.sync_all());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("bitstream-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn number(path: &Path) -> Option<u32> {
        read_data(path, |text| text.parse::<u32>())
    }

    #[test]
    fn a_damaged_file_is_moved_aside_and_a_later_save_leaves_it_alone() {
        let dir = folder("damaged");
        let path = dir.join("plays.json");
        let aside = dir.join("plays.json.damaged");
        std::fs::write(&aside, "an older one").unwrap();
        std::fs::write(&path, "seven").unwrap();
        assert_eq!(number(&path), None);
        assert_eq!(damaged(&path), Some(true));
        assert!(!path.exists());
        write_atomic(&path, "8").unwrap();
        assert_eq!(number(&path), Some(8));
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "seven");
        assert_eq!(damaged(&path), None, "read well since");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_path_is_moved_aside_and_a_missing_one_is_not_damaged() {
        let dir = folder("unreadable");
        let path = dir.join("resume.json");
        assert_eq!(number(&path), None);
        assert_eq!(damaged(&path), None);
        // A folder where the file should be can't be read as one.
        std::fs::create_dir(&path).unwrap();
        assert_eq!(number(&path), None);
        assert!(dir.join("resume.json.damaged").is_dir());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_moved_aside_is_never_written_over() {
        let dir = folder("stuck");
        let path = dir.join("settings.json");
        std::fs::write(&path, "seven").unwrap();
        // A file can't be renamed onto a folder.
        std::fs::create_dir_all(dir.join("settings.json.damaged/full")).unwrap();
        assert_eq!(number(&path), None);
        assert_eq!(damaged(&path), Some(false));
        assert!(write_atomic(&path, "8").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "seven");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_write_replaces_the_file_and_leaves_no_temporary_one() {
        let dir = folder("atomic");
        let path = dir.join("list.json");
        write_atomic(&path, "old").unwrap();
        write_atomic(&path, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert!(!dir.join("list.json.tmp").exists());
        // Onto a folder that holds something the rename fails.
        std::fs::create_dir_all(dir.join("taken/full")).unwrap();
        assert!(write_atomic(&dir.join("taken"), "x").is_err());
        assert!(!dir.join("taken.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_instance_id_never_depends_on_the_working_directory() {
        let data_dir = std::env::temp_dir().join("bitstream-test-data");
        let id = single_instance_id(&data_dir);
        if cfg!(target_os = "macos") {
            assert!(
                Path::new(&id).is_absolute(),
                "the lock file must not land in the current directory: {id}"
            );
        } else {
            assert!(
                !id.contains(['/', '\\']),
                "mutex/socket names must be plain ids: {id}"
            );
        }
    }

    #[test]
    fn every_file_lives_in_the_data_folder() {
        let dir = Path::new("data");
        for path in [
            settings_path(dir),
            playlist_path(dir),
            equalizer_path(dir),
            resume_path(dir),
            plays_path(dir),
            log_path(dir),
            show_request_path(dir),
            quit_request_path(dir),
        ] {
            assert_eq!(path.parent(), Some(dir));
        }
    }
}
