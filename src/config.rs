//! Filesystem locations and app identity.
//!
//! Debug builds run as a separate "Bitstream-Dev" app, with their own data
//! folder, settings, log, login item and single-instance lock, so developing
//! never touches an installed Bitstream.

use anyhow::{Context, Result};
use directories::ProjectDirs;
use std::path::{Path, PathBuf};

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

#[cfg(test)]
mod tests {
    use super::*;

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
