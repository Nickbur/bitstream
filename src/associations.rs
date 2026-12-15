//! File associations (spec 8, Windows): the installer registers Bitstream for
//! the formats of spec 10 and the playlist files with `bitstream
//! --register-file-types`, and the uninstaller takes it away with
//! `--remove-file-types`. Windows 10 and 11 let only the user choose the
//! default app, so registering makes Bitstream one of the choices: in Open
//! with for each type, and on a page of its own in Settings, Default apps,
//! which Make default player opens (spec 11).
//!
//! Everything sits under `HKEY_CURRENT_USER`, as the installer is per user:
//! - a ProgID per extension (`Bitstream.FLAC`) under `Software\Classes`, with
//!   the type's name, the app's icon and the command that opens the file;
//! - that ProgID as a value of `Software\Classes\.flac\OpenWithProgids`,
//!   which lists Bitstream in Open with without touching the type's default;
//! - `Software\Clients\Media\Bitstream\Capabilities` with every extension's
//!   ProgID, named in `Software\RegisteredApplications`, which gives
//!   Bitstream its page in Default apps.
//!
//! Debug builds use their own names ("Bitstream-Dev"), like the Explorer
//! menu, so developing never touches an installed copy's entries.

use crate::config::APP_NAME;
use crate::explorer::command;
use std::path::Path;

/// Playlist files and CUE sheets: a double click adds their tracks to the
/// end and plays the first, like an audio file (spec 6, 8).
pub const PLAYLISTS: [&str; 4] = ["cue", "m3u", "m3u8", "pls"];

/// Where ProgIDs and the extensions' Open with lists live.
const CLASSES: &str = r"Software\Classes";

/// The key `RegisteredApplications` points at.
fn capabilities() -> String {
    format!(r"Software\Clients\Media\{APP_NAME}\Capabilities")
}

/// The registry list of apps that have a Default apps page.
pub const REGISTERED_APPLICATIONS: &str = r"Software\RegisteredApplications";

/// Every extension registered: the audio formats, then the playlists.
pub fn extensions() -> Vec<&'static str> {
    crate::audio::extensions().chain(PLAYLISTS).collect()
}

/// The ProgID of one extension: `Bitstream.FLAC`.
pub fn prog_id(extension: &str) -> String {
    format!("{APP_NAME}.{}", extension.to_ascii_uppercase())
}

/// The type's name in Explorer's Type column while Bitstream opens it.
fn type_name(extension: &str) -> String {
    let upper = extension.to_ascii_uppercase();
    match extension {
        "cue" => "CUE sheet".to_string(),
        "m3u" | "m3u8" | "pls" => format!("{upper} playlist"),
        _ => format!("{upper} audio file"),
    }
}

/// A registry key to write, from `HKEY_CURRENT_USER`, with its string
/// values; the default value has the empty name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub path: String,
    pub values: Vec<(String, String)>,
}

fn key(path: String, values: &[(&str, String)]) -> Key {
    Key {
        path,
        values: values
            .iter()
            .map(|(name, value)| ((*name).to_string(), value.clone()))
            .collect(),
    }
}

/// Every key the registration writes for `exe`.
pub fn keys(exe: &Path) -> Vec<Key> {
    let icon = format!("\"{}\",0", exe.display());
    let open = command(exe, None);
    let mut keys = Vec::new();
    let mut associations = Vec::new();
    for extension in extensions() {
        let prog_id = prog_id(extension);
        let class = format!(r"{CLASSES}\{prog_id}");
        keys.push(key(class.clone(), &[("", type_name(extension))]));
        keys.push(key(format!(r"{class}\DefaultIcon"), &[("", icon.clone())]));
        keys.push(key(
            format!(r"{class}\shell\open\command"),
            &[("", open.clone())],
        ));
        keys.push(key(
            format!(r"{CLASSES}\.{extension}\OpenWithProgids"),
            &[(&prog_id, String::new())],
        ));
        associations.push((format!(".{extension}"), prog_id));
    }
    keys.push(key(
        capabilities(),
        &[
            ("ApplicationName", APP_NAME.to_string()),
            (
                "ApplicationDescription",
                "An audio player with a spectrum visualizer, a 10-band equalizer and a playlist."
                    .to_string(),
            ),
            ("ApplicationIcon", icon),
        ],
    ));
    keys.push(Key {
        path: format!(r"{}\FileAssociations", capabilities()),
        values: associations,
    });
    keys.push(key(
        REGISTERED_APPLICATIONS.to_string(),
        &[(APP_NAME, capabilities())],
    ));
    keys
}

/// What removing takes away: the ProgID keys whole, the ProgIDs' values in
/// the extensions' Open with lists, the app's Clients key whole and its
/// value in `RegisteredApplications`.
pub struct Removal {
    pub keys: Vec<String>,
    /// A key and the value to delete from it.
    pub values: Vec<(String, String)>,
    /// Keys deleted only when nothing else is left in them, child before
    /// parent, so the registry ends as it was before.
    pub if_empty: Vec<String>,
}

pub fn removal() -> Removal {
    let mut removal = Removal {
        keys: Vec::new(),
        values: Vec::new(),
        if_empty: Vec::new(),
    };
    for extension in extensions() {
        removal
            .keys
            .push(format!(r"{CLASSES}\{}", prog_id(extension)));
        let open_with = format!(r"{CLASSES}\.{extension}\OpenWithProgids");
        removal.values.push((open_with.clone(), prog_id(extension)));
        removal.if_empty.push(open_with);
        removal.if_empty.push(format!(r"{CLASSES}\.{extension}"));
    }
    let clients = format!(r"Software\Clients\Media\{APP_NAME}");
    removal.keys.push(clients);
    removal.if_empty.push(r"Software\Clients\Media".to_string());
    removal.if_empty.push(r"Software\Clients".to_string());
    removal
}

/// The Settings page Make default player opens (spec 8, 11): Bitstream's own
/// Default apps page once the installer has registered it (Windows 11; Windows
/// 10 opens the list of defaults), the list otherwise (a portable copy).
pub fn default_apps_page(registered: bool) -> String {
    if registered {
        format!("ms-settings:defaultapps?registeredAppUser={APP_NAME}")
    } else {
        "ms-settings:defaultapps".to_string()
    }
}

#[cfg(windows)]
mod platform {
    use super::{Key, REGISTERED_APPLICATIONS, capabilities, keys, removal};
    use anyhow::{Context, Result};
    use std::path::Path;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

    /// Write every key under `root` (`HKEY_CURRENT_USER` outside the tests).
    pub fn write(root: &RegKey, exe: &Path) -> Result<()> {
        for Key { path, values } in keys(exe) {
            let (key, _) = root
                .create_subkey(&path)
                .with_context(|| format!("cannot create {path}"))?;
            for (name, value) in values {
                key.set_value(&name, &value)
                    .with_context(|| format!("cannot write {path}"))?;
            }
        }
        Ok(())
    }

    fn gone(outcome: std::io::Result<()>, what: &str) -> Result<()> {
        match outcome {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("cannot delete {what}")),
        }
    }

    fn is_empty(root: &RegKey, path: &str) -> bool {
        root.open_subkey_with_flags(path, KEY_READ)
            .and_then(|key| key.query_info())
            .is_ok_and(|info| info.sub_keys == 0 && info.values == 0)
    }

    /// Take away what [`write`] wrote under `root`, and the keys above it
    /// that are left empty. The `RegisteredApplications` value goes only
    /// while it still points at Bitstream's key.
    pub fn erase(root: &RegKey) -> Result<()> {
        let removal = removal();
        for path in &removal.keys {
            gone(root.delete_subkey_all(path), path)?;
        }
        for (path, name) in &removal.values {
            if let Ok(key) = root.open_subkey_with_flags(path, KEY_SET_VALUE) {
                gone(key.delete_value(name), path)?;
            }
        }
        for path in &removal.if_empty {
            if is_empty(root, path) {
                gone(root.delete_subkey(path), path)?;
            }
        }
        if is_registered_in(root)
            && let Ok(key) =
                root.open_subkey_with_flags(REGISTERED_APPLICATIONS, KEY_SET_VALUE | KEY_READ)
        {
            gone(
                key.delete_value(crate::config::APP_NAME),
                REGISTERED_APPLICATIONS,
            )?;
        }
        Ok(())
    }

    /// Whether `RegisteredApplications` under `root` names Bitstream's key.
    pub fn is_registered_in(root: &RegKey) -> bool {
        root.open_subkey_with_flags(REGISTERED_APPLICATIONS, KEY_READ)
            .and_then(|key| key.get_value::<String, _>(crate::config::APP_NAME))
            .is_ok_and(|value| value == capabilities())
    }

    pub fn install(exe: &Path) -> Result<()> {
        write(&RegKey::predef(HKEY_CURRENT_USER), exe)?;
        crate::explorer::notify_explorer();
        Ok(())
    }

    pub fn remove() -> Result<()> {
        erase(&RegKey::predef(HKEY_CURRENT_USER))?;
        crate::explorer::notify_explorer();
        Ok(())
    }

    pub fn is_registered() -> bool {
        is_registered_in(&RegKey::predef(HKEY_CURRENT_USER))
    }
}

#[cfg(windows)]
pub use platform::{install, is_registered, remove};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn exe() -> PathBuf {
        PathBuf::from(r"C:\Users\Taras Melnyk\AppData\Local\Programs\Bitstream\bitstream.exe")
    }

    fn find(keys: &[Key], path: &str) -> Key {
        keys.iter()
            .find(|key| key.path == path)
            .unwrap_or_else(|| panic!("no key {path}"))
            .clone()
    }

    #[test]
    fn every_audio_format_and_playlist_gets_a_prog_id_with_icon_and_command() {
        let keys = keys(&exe());
        let flac = format!(r"Software\Classes\{APP_NAME}.FLAC");
        assert_eq!(
            find(&keys, &flac).values,
            [(String::new(), "FLAC audio file".to_string())]
        );
        assert_eq!(
            find(&keys, &format!(r"{flac}\DefaultIcon")).values[0].1,
            format!("\"{}\",0", exe().display())
        );
        assert_eq!(
            find(&keys, &format!(r"{flac}\shell\open\command")).values[0].1,
            command(&exe(), None)
        );
        let pls = format!(r"Software\Classes\{APP_NAME}.PLS");
        assert_eq!(find(&keys, &pls).values[0].1, "PLS playlist");
        let cue = format!(r"Software\Classes\{APP_NAME}.CUE");
        assert_eq!(find(&keys, &cue).values[0].1, "CUE sheet");
        // Four keys per extension, then the capabilities, their file
        // associations and the RegisteredApplications value.
        assert_eq!(keys.len(), extensions().len() * 4 + 3);
        assert_eq!(
            extensions().len(),
            crate::audio::extensions().count() + PLAYLISTS.len()
        );
    }

    #[test]
    fn open_with_lists_bitstream_without_taking_the_default() {
        let keys = keys(&exe());
        let open_with = find(&keys, r"Software\Classes\.mp3\OpenWithProgids");
        assert_eq!(open_with.values, [(prog_id("mp3"), String::new())]);
        // Nothing writes the default value of an extension's own key.
        assert!(!keys.iter().any(|key| key.path == r"Software\Classes\.mp3"));
    }

    #[test]
    fn the_default_apps_page_lists_every_extension_under_its_prog_id() {
        let keys = keys(&exe());
        let capabilities = find(&keys, &capabilities());
        assert!(
            capabilities
                .values
                .contains(&("ApplicationName".to_string(), APP_NAME.to_string()))
        );
        let associations = find(
            &keys,
            &format!(r"{}\FileAssociations", super::capabilities()),
        );
        assert_eq!(associations.values.len(), extensions().len());
        assert!(
            associations
                .values
                .contains(&(".m3u8".to_string(), prog_id("m3u8")))
        );
        assert_eq!(
            find(&keys, REGISTERED_APPLICATIONS).values,
            [(APP_NAME.to_string(), super::capabilities())]
        );
    }

    #[test]
    fn removing_names_every_prog_id_and_open_with_value_written() {
        let removal = removal();
        let written = keys(&exe());
        for extension in extensions() {
            let class = format!(r"Software\Classes\{}", prog_id(extension));
            assert!(removal.keys.contains(&class));
            let open_with = format!(r"Software\Classes\.{extension}\OpenWithProgids");
            assert!(written.iter().any(|key| key.path == open_with));
            assert!(
                removal
                    .values
                    .contains(&(open_with.clone(), prog_id(extension)))
            );
            let place = |path: &str| removal.if_empty.iter().position(|p| p == path).unwrap();
            assert!(place(&open_with) < place(&format!(r"Software\Classes\.{extension}")));
        }
        assert!(
            removal
                .keys
                .contains(&format!(r"Software\Clients\Media\{APP_NAME}"))
        );
        assert_eq!(
            removal.if_empty[removal.if_empty.len() - 2..],
            [
                r"Software\Clients\Media".to_string(),
                r"Software\Clients".to_string()
            ]
        );
    }

    #[test]
    fn make_default_player_opens_bitstreams_own_page_once_registered() {
        assert_eq!(
            default_apps_page(true),
            format!("ms-settings:defaultapps?registeredAppUser={APP_NAME}")
        );
        assert_eq!(default_apps_page(false), "ms-settings:defaultapps");
    }

    /// The extensions of one `file-associations` entry of Cargo.toml, the
    /// macOS Info.plist's document types.
    fn cargo_toml_extensions(name: &str) -> Vec<String> {
        let manifest = include_str!("../Cargo.toml");
        let start = manifest
            .find(&format!("{{ name = \"{name}\""))
            .unwrap_or_else(|| panic!("no file association {name} in Cargo.toml"));
        let list = &manifest[start..];
        let list = &list[list.find("extensions = [").unwrap() + "extensions = [".len()..];
        let list = &list[..list.find(']').unwrap()];
        list.split(',')
            .map(|item| item.trim().trim_matches('"').to_string())
            .filter(|item| !item.is_empty())
            .collect()
    }

    #[test]
    fn the_macos_document_types_are_the_same_lists() {
        let audio: Vec<String> = crate::audio::extensions().map(str::to_string).collect();
        assert_eq!(cargo_toml_extensions("Audio file"), audio);
        assert_eq!(cargo_toml_extensions("Playlist"), PLAYLISTS);
    }

    #[test]
    fn prog_ids_name_the_app_and_the_extension() {
        assert_eq!(prog_id("m4a"), format!("{APP_NAME}.M4A"));
        assert_eq!(type_name("nsfe"), "NSFE audio file");
        assert_eq!(type_name("m3u"), "M3U playlist");
    }

    #[cfg(windows)]
    use crate::scratch_registry::Scratch;

    #[cfg(windows)]
    #[test]
    fn writing_and_erasing_leaves_the_registry_as_it_was() {
        use winreg::enums::KEY_READ;
        let scratch = Scratch::new("round-trip");
        platform::write(&scratch.root, &exe()).unwrap();
        assert!(platform::is_registered_in(&scratch.root));
        let command: String = scratch
            .root
            .open_subkey_with_flags(
                format!(r"Software\Classes\{}\shell\open\command", prog_id("ogg")),
                KEY_READ,
            )
            .unwrap()
            .get_value("")
            .unwrap();
        assert_eq!(command, super::command(&exe(), None));
        platform::erase(&scratch.root).unwrap();
        assert!(!platform::is_registered_in(&scratch.root));
        // Software\Classes and Software\RegisteredApplications stay (the
        // system's own keys); nothing of Bitstream is left in them.
        let classes = scratch
            .root
            .open_subkey_with_flags(r"Software\Classes", KEY_READ)
            .unwrap();
        assert_eq!(classes.query_info().unwrap().sub_keys, 0);
        let software = scratch
            .root
            .open_subkey_with_flags("Software", KEY_READ)
            .unwrap();
        assert!(software.open_subkey("Clients").is_err());
        assert_eq!(scratch.subkeys(), 1);
        // Erasing again finds nothing and is fine.
        platform::erase(&scratch.root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn erasing_keeps_other_programs_entries() {
        use winreg::enums::KEY_READ;
        let scratch = Scratch::new("others");
        let (mp3, _) = scratch
            .root
            .create_subkey(r"Software\Classes\.mp3\OpenWithProgids")
            .unwrap();
        mp3.set_value("Winamp.File.MP3", &"").unwrap();
        let (registered, _) = scratch.root.create_subkey(REGISTERED_APPLICATIONS).unwrap();
        registered
            .set_value("Other Player", &r"Software\Other\Capabilities")
            .unwrap();
        scratch
            .root
            .create_subkey(r"Software\Clients\Media\Other Player")
            .unwrap();
        platform::write(&scratch.root, &exe()).unwrap();
        platform::erase(&scratch.root).unwrap();
        let open_with = scratch
            .root
            .open_subkey_with_flags(r"Software\Classes\.mp3\OpenWithProgids", KEY_READ)
            .unwrap();
        let names: Vec<String> = open_with.enum_values().map(|v| v.unwrap().0).collect();
        assert_eq!(names, ["Winamp.File.MP3"]);
        let registered = scratch
            .root
            .open_subkey_with_flags(REGISTERED_APPLICATIONS, KEY_READ)
            .unwrap();
        assert!(registered.get_value::<String, _>(APP_NAME).is_err());
        assert!(registered.get_value::<String, _>("Other Player").is_ok());
        assert!(
            scratch
                .root
                .open_subkey(r"Software\Clients\Media\Other Player")
                .is_ok()
        );
    }

    #[cfg(windows)]
    #[test]
    fn another_apps_registered_value_under_the_same_name_stays() {
        let scratch = Scratch::new("same-name");
        let (registered, _) = scratch.root.create_subkey(REGISTERED_APPLICATIONS).unwrap();
        registered
            .set_value(APP_NAME, &r"Software\Elsewhere\Capabilities")
            .unwrap();
        assert!(!platform::is_registered_in(&scratch.root));
        platform::erase(&scratch.root).unwrap();
        assert_eq!(
            registered.get_value::<String, _>(APP_NAME).unwrap(),
            r"Software\Elsewhere\Capabilities"
        );
    }
}
