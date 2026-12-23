//! The Explorer context menu (spec 8, Windows only): "Play in Bitstream" and
//! "Add to Bitstream" on audio files. Settings, File types turns it on and
//! off. The entries are this user's own, under
//! `HKCU\Software\Classes\SystemFileAssociations\.<ext>\shell`, which adds a
//! command to a file type whatever program opens it; on Windows 11 they sit
//! under "Show more options". The uninstaller takes them away with
//! `bitstream --remove-explorer-menu`.
//!
//! Debug builds use their own names ("Bitstream-Dev"), like their data
//! folder, so developing never touches an installed copy's entries.

use crate::config::APP_NAME;
use crate::instance::ADD_ARG;
use std::path::Path;

/// The extensions the player plays (spec 10).
fn audio() -> Vec<&'static str> {
    crate::audio::extensions().collect()
}

/// Where the entries live, under `HKEY_CURRENT_USER`.
pub const CLASSES: &str = r"Software\Classes";

/// The key under [`CLASSES`] that holds a command for a file type whatever
/// program opens it.
const ASSOCIATIONS: &str = "SystemFileAssociations";

/// A verb: its key name, the menu's words and the switch it passes.
struct Verb {
    key: &'static str,
    label: &'static str,
    switch: Option<&'static str>,
}

const VERBS: [Verb; 2] = [
    Verb {
        key: "Play",
        label: "Play in",
        switch: None,
    },
    Verb {
        key: "Add",
        label: "Add to",
        switch: Some(ADD_ARG),
    },
];

/// A registry key to write, from [`CLASSES`], with its values; the default
/// value has the empty name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub path: String,
    pub values: Vec<(&'static str, String)>,
}

/// The command line a verb runs: the executable and the file, quoted for
/// paths with spaces.
pub fn command(exe: &Path, switch: Option<&str>) -> String {
    let exe = exe.display();
    match switch {
        Some(switch) => format!("\"{exe}\" {switch} \"%1\""),
        None => format!("\"{exe}\" \"%1\""),
    }
}

/// The key of one verb on one extension.
fn verb_key(extension: &str, verb: &Verb) -> String {
    format!(r"{ASSOCIATIONS}\.{extension}\shell\{APP_NAME}.{}", verb.key)
}

/// Every key the menu needs for `exe`: each verb on each audio extension of
/// spec 10, with its words, the app's icon and its command.
pub fn keys(exe: &Path) -> Vec<Key> {
    let icon = format!("\"{}\",0", exe.display());
    let extensions = audio();
    let mut keys = Vec::with_capacity(extensions.len() * VERBS.len() * 2);
    for extension in extensions {
        for verb in &VERBS {
            let key = verb_key(extension, verb);
            keys.push(Key {
                path: key.clone(),
                values: vec![
                    ("", format!("{} {APP_NAME}", verb.label)),
                    ("Icon", icon.clone()),
                ],
            });
            keys.push(Key {
                path: format!(r"{key}\command"),
                values: vec![("", command(exe, verb.switch))],
            });
        }
    }
    keys
}

/// The verb keys to delete, each with its command under it.
pub fn verb_keys() -> Vec<String> {
    audio()
        .into_iter()
        .flat_map(|extension| VERBS.iter().map(move |verb| verb_key(extension, verb)))
        .collect()
}

/// The keys above the verbs that writing them creates, deepest first.
/// Removing takes away those left empty and keeps any that hold another
/// program's entries, so the registry ends as it was before the menu.
pub fn parent_keys() -> Vec<String> {
    let mut keys: Vec<String> = audio()
        .into_iter()
        .flat_map(|extension| {
            let extension = format!(r"{ASSOCIATIONS}\.{extension}");
            [format!(r"{extension}\shell"), extension]
        })
        .collect();
    keys.push(ASSOCIATIONS.to_string());
    keys
}

#[cfg(windows)]
mod platform {
    use super::{CLASSES, Key, command, keys, parent_keys, verb_keys};
    use anyhow::{Context, Result};
    use std::path::Path;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

    /// `Software\Classes` under `root` (`HKEY_CURRENT_USER` outside the
    /// tests).
    fn classes(root: &RegKey) -> Result<RegKey> {
        root.create_subkey(CLASSES)
            .map(|(key, _)| key)
            .context("cannot open HKCU\\Software\\Classes")
    }

    fn user() -> RegKey {
        RegKey::predef(HKEY_CURRENT_USER)
    }

    /// Tell Explorer the file types changed, so its menus and Open with show
    /// it now.
    pub fn notify_explorer() {
        use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
        // SAFETY: SHCNE_ASSOCCHANGED takes no items; both pointers are null.
        unsafe {
            SHChangeNotify(
                SHCNE_ASSOCCHANGED as i32,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
    }

    pub fn write(root: &RegKey, exe: &Path) -> Result<()> {
        let classes = classes(root)?;
        for Key { path, values } in keys(exe) {
            let (key, _) = classes
                .create_subkey(&path)
                .with_context(|| format!("cannot create {path}"))?;
            for (name, value) in values {
                key.set_value(name, &value)
                    .with_context(|| format!("cannot write {path}"))?;
            }
        }
        Ok(())
    }

    pub fn install(exe: &Path) -> Result<()> {
        write(&user(), exe)?;
        notify_explorer();
        Ok(())
    }

    /// A deletion's outcome: a key that is already gone is fine.
    fn deleted(outcome: std::io::Result<()>, path: &str) -> Result<()> {
        match outcome {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("cannot delete {path}")),
        }
    }

    /// Whether a key holds nothing: no values and no keys under it.
    fn is_empty(classes: &RegKey, path: &str) -> bool {
        classes
            .open_subkey_with_flags(path, KEY_READ)
            .and_then(|key| key.query_info())
            .is_ok_and(|info| info.sub_keys == 0 && info.values == 0)
    }

    pub fn erase(root: &RegKey) -> Result<()> {
        let classes = classes(root)?;
        for path in verb_keys() {
            deleted(classes.delete_subkey_all(&path), &path)?;
        }
        for path in parent_keys() {
            if is_empty(&classes, &path) {
                deleted(classes.delete_subkey(&path), &path)?;
            }
        }
        Ok(())
    }

    pub fn remove() -> Result<()> {
        erase(&user())?;
        notify_explorer();
        Ok(())
    }

    /// The command of the first entry under `root`, whichever copy of
    /// Bitstream it runs.
    fn first_command(root: &RegKey) -> Option<String> {
        let first = keys(Path::new("")).into_iter().nth(1)?;
        root.open_subkey_with_flags(format!(r"{CLASSES}\{}", first.path), KEY_READ)
            .and_then(|key| key.get_value::<String, _>(""))
            .ok()
    }

    /// Whether the menu is there for this executable: the first entry's
    /// command runs it.
    pub fn is_installed_in(root: &RegKey, exe: &Path) -> bool {
        first_command(root).is_some_and(|value| value == command(exe, None))
    }

    pub fn is_installed(exe: &Path) -> bool {
        is_installed_in(&user(), exe)
    }

    /// The installer's part (spec 8): a menu the user turned on stays on
    /// through an update and runs the copy just installed, wherever the
    /// copy before it was; with the menu off nothing is written.
    pub fn refresh_in(root: &RegKey, exe: &Path) -> Result<bool> {
        if first_command(root).is_none() || is_complete_in(root, exe) {
            return Ok(false);
        }
        write(root, exe)?;
        Ok(true)
    }

    /// Whether every entry is there as this executable writes it. Checking
    /// the first alone would miss the extensions a newer version plays that
    /// the one before didn't.
    fn is_complete_in(root: &RegKey, exe: &Path) -> bool {
        let Ok(classes) = root.open_subkey_with_flags(CLASSES, KEY_READ) else {
            return false;
        };
        keys(exe).into_iter().all(|Key { path, values }| {
            classes
                .open_subkey_with_flags(&path, KEY_READ)
                .is_ok_and(|key| {
                    values.iter().all(|(name, value)| {
                        key.get_value::<String, _>(name)
                            .is_ok_and(|found| &found == value)
                    })
                })
        })
    }

    pub fn refresh(exe: &Path) -> Result<()> {
        if refresh_in(&user(), exe)? {
            notify_explorer();
        }
        Ok(())
    }
}

#[cfg(windows)]
pub use platform::{install, is_installed, notify_explorer, refresh, remove};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn exe() -> PathBuf {
        PathBuf::from(r"C:\Users\Olena Kovalenko\AppData\Local\Programs\Bitstream\bitstream.exe")
    }

    #[test]
    fn commands_quote_the_program_and_the_file() {
        assert_eq!(
            command(&exe(), None),
            r#""C:\Users\Olena Kovalenko\AppData\Local\Programs\Bitstream\bitstream.exe" "%1""#
        );
        assert!(command(&exe(), Some("--add")).ends_with(r#"bitstream.exe" --add "%1""#));
    }

    #[test]
    fn both_verbs_go_on_every_audio_extension() {
        let keys = keys(&exe());
        assert_eq!(keys.len(), audio().len() * 2 * 2);
        let play = format!(r"SystemFileAssociations\.flac\shell\{APP_NAME}.Play");
        let add = format!(r"SystemFileAssociations\.mp3\shell\{APP_NAME}.Add");
        let find = |path: &str| keys.iter().find(|key| key.path == path).unwrap();
        assert_eq!(find(&play).values[0], ("", format!("Play in {APP_NAME}")));
        assert_eq!(find(&play).values[1].0, "Icon");
        assert_eq!(find(&add).values[0], ("", format!("Add to {APP_NAME}")));
        assert_eq!(
            find(&format!(r"{add}\command")).values,
            [("", command(&exe(), Some(ADD_ARG)))]
        );
        assert!(
            keys.iter()
                .all(|key| key.path.starts_with(r"SystemFileAssociations\."))
        );
    }

    #[test]
    fn removing_deletes_exactly_the_verbs_written() {
        let written: Vec<String> = keys(&exe())
            .into_iter()
            .map(|key| key.path)
            .filter(|path| !path.ends_with(r"\command"))
            .collect();
        assert_eq!(verb_keys(), written);
        assert!(
            verb_keys()
                .iter()
                .all(|key| key.contains(&format!(r"\shell\{APP_NAME}.")))
        );
    }

    #[test]
    fn removing_also_offers_every_key_above_the_verbs_child_before_parent() {
        let parents = parent_keys();
        assert_eq!(parents.len(), audio().len() * 2 + 1);
        assert_eq!(parents.last().map(String::as_str), Some(ASSOCIATIONS));
        let place = |path: &str| parents.iter().position(|key| key == path).unwrap();
        for verb in verb_keys() {
            let (shell, _) = verb.rsplit_once('\\').unwrap();
            let (extension, _) = shell.rsplit_once('\\').unwrap();
            assert_eq!(extension.rsplit_once('\\').unwrap().0, ASSOCIATIONS);
            assert!(place(shell) < place(extension));
            assert!(place(extension) < place(ASSOCIATIONS));
        }
        assert!(parents.contains(&format!(r"{ASSOCIATIONS}\.mp3\shell")));
        assert!(parents.contains(&format!(r"{ASSOCIATIONS}\.mp3")));
    }

    #[cfg(windows)]
    #[test]
    fn the_menu_goes_on_and_comes_off_leaving_the_registry_as_it_was() {
        use crate::scratch_registry::Scratch;
        let scratch = Scratch::new("explorer-menu");
        assert!(!platform::is_installed_in(&scratch.root, &exe()));
        platform::write(&scratch.root, &exe()).unwrap();
        assert!(platform::is_installed_in(&scratch.root, &exe()));
        assert!(!platform::is_installed_in(
            &scratch.root,
            Path::new(r"D:\Portable\bitstream.exe")
        ));
        platform::erase(&scratch.root).unwrap();
        assert!(!platform::is_installed_in(&scratch.root, &exe()));
        let classes = scratch.root.open_subkey(CLASSES).unwrap();
        assert_eq!(classes.query_info().unwrap().sub_keys, 0);
        assert_eq!(scratch.subkeys(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn removing_the_menu_keeps_other_programs_entries_on_the_same_types() {
        use crate::scratch_registry::Scratch;
        let scratch = Scratch::new("explorer-others");
        let other = format!(r"{CLASSES}\{ASSOCIATIONS}\.mp3\shell\Enqueue");
        scratch.root.create_subkey(&other).unwrap();
        platform::write(&scratch.root, &exe()).unwrap();
        platform::erase(&scratch.root).unwrap();
        assert!(scratch.root.open_subkey(&other).is_ok());
        assert!(
            scratch
                .root
                .open_subkey(format!(r"{CLASSES}\{ASSOCIATIONS}\.flac"))
                .is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_update_moves_a_menu_that_was_on_to_the_new_copy_and_leaves_one_that_was_off() {
        use crate::scratch_registry::Scratch;
        let scratch = Scratch::new("explorer-refresh");
        let new = PathBuf::from(r"E:\Apps\Bitstream\bitstream.exe");
        // Off: nothing to move.
        assert!(!platform::refresh_in(&scratch.root, &new).unwrap());
        assert!(!platform::is_installed_in(&scratch.root, &new));
        // On for the old copy: it now runs the new one.
        platform::write(&scratch.root, &exe()).unwrap();
        assert!(platform::refresh_in(&scratch.root, &new).unwrap());
        assert!(platform::is_installed_in(&scratch.root, &new));
        // Already right: nothing written.
        assert!(!platform::refresh_in(&scratch.root, &new).unwrap());
        // An extension the copy before didn't have gets its entries.
        let last = verb_keys().pop().unwrap();
        scratch
            .root
            .delete_subkey_all(format!(r"{CLASSES}\{last}"))
            .unwrap();
        assert!(platform::refresh_in(&scratch.root, &new).unwrap());
        assert!(!platform::refresh_in(&scratch.root, &new).unwrap());
    }
}
