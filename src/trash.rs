//! Delete from disk (spec 6, BS32): files go to the Recycle Bin on Windows
//! and to the Trash on macOS, where they can be brought back. Nothing is
//! deleted for good without a word: Windows asks first about a file it can't
//! recycle (one on a network drive, say), and the user can say no.

use anyhow::Result;
use std::path::PathBuf;

/// Where the files go, as the confirmation and the notices name it.
fn place() -> &'static str {
    if cfg!(target_os = "macos") {
        "the Trash"
    } else {
        "the Recycle Bin"
    }
}

/// The confirmation's question, naming how many files go, and the button
/// that goes ahead (spec 6, BS32).
pub fn question(files: usize) -> (String, &'static str) {
    let count = if files == 1 {
        "1 file".to_string()
    } else {
        format!("{files} files")
    };
    let button = if cfg!(target_os = "macos") {
        "Move to Trash"
    } else {
        "Move to Recycle Bin"
    };
    (format!("Move {count} to {}?", place()), button)
}

/// The line under the question: what else happens.
pub fn detail(files: usize) -> String {
    let (they, them) = if files == 1 {
        ("It leaves", "it")
    } else {
        ("They leave", "them")
    };
    format!(
        "{they} the playlist too, and {} can bring {them} back.",
        place()
    )
}

/// The notice when the move failed, after `moved` of the files had gone.
pub fn failed(why: &anyhow::Error, moved: usize) -> String {
    let place = place();
    match moved {
        0 => format!("Couldn't move the files to {place}: {why:#}. The playlist keeps them"),
        1 => format!(
            "Couldn't move all the files to {place}: {why:#}. 1 file went there and left \
             the playlist"
        ),
        moved => format!(
            "Couldn't move all the files to {place}: {why:#}. {moved} files went there and \
             left the playlist"
        ),
    }
}

/// The file list as SHFileOperation takes it: each path ends with a NUL, and
/// one more NUL ends the list. A path from a playlist file can carry "/",
/// which the shell doesn't take reliably, so it gets "\" (as `reveal` does).
#[cfg(any(windows, test))]
fn shell_list(files: &[PathBuf]) -> Vec<u16> {
    let mut list = Vec::new();
    for file in files {
        list.extend(
            file.as_os_str()
                .to_string_lossy()
                .replace('/', "\\")
                .encode_utf16(),
        );
        list.push(0);
    }
    list.push(0);
    list
}

/// Move `files` to the Recycle Bin.
#[cfg(windows)]
pub fn move_to_bin(files: &[PathBuf]) -> Result<()> {
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    if files.is_empty() {
        return Ok(());
    }
    let from = shell_list(files);
    // Our own confirmation has asked already; the warning about a file that
    // can't be recycled stays.
    let flags =
        FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI;
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        fFlags: flags as u16,
        ..Default::default()
    };
    // SAFETY: `from` is a list ended by two NULs and outlives the call; the
    // other pointers are null, which FO_DELETE allows.
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 {
        anyhow::bail!("the system answered {code:#x}");
    }
    if operation.fAnyOperationsAborted != 0 {
        anyhow::bail!("it was cancelled");
    }
    Ok(())
}

/// Move `files` to the Trash.
#[cfg(target_os = "macos")]
pub fn move_to_bin(files: &[PathBuf]) -> Result<()> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let manager = NSFileManager::defaultManager();
    for file in files {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
        manager
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|error| anyhow::anyhow!("{}", error.localizedDescription()))?;
    }
    Ok(())
}

/// Whether a file can go to the Recycle Bin at all: one on a network drive or
/// a removable one would be deleted for good, after a question nobody sees
/// when a program from outside asks (spec 8.1). Windows keeps a bin on its
/// fixed drives only.
#[cfg(windows)]
pub fn recyclable(file: &std::path::Path) -> bool {
    use std::path::Component;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;
    let Some(Component::Prefix(prefix)) = file.components().next() else {
        return false;
    };
    let root: Vec<u16> = format!("{}\\", prefix.as_os_str().to_string_lossy())
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: `root` ends with a zero and outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

/// The Trash takes a file from any disk the user can write to.
#[cfg(not(windows))]
pub fn recyclable(_file: &std::path::Path) -> bool {
    true
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn move_to_bin(_files: &[PathBuf]) -> Result<()> {
    anyhow::bail!("this system has no bin Bitstream knows")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn a_file_on_the_system_drive_can_go_to_the_bin_and_one_on_a_share_cannot() {
        assert!(recyclable(&std::env::temp_dir().join("Obijmy.mp3")));
        assert!(!recyclable(std::path::Path::new(
            r"\\nas.example.com\music\Obijmy.mp3"
        )));
        assert!(!recyclable(std::path::Path::new("Obijmy.mp3")));
    }

    #[test]
    fn the_question_names_how_many_files_go_and_where() {
        let (one, button) = question(1);
        let (three, _) = question(3);
        if cfg!(target_os = "macos") {
            assert_eq!(one, "Move 1 file to the Trash?");
            assert_eq!(three, "Move 3 files to the Trash?");
            assert_eq!(button, "Move to Trash");
        } else {
            assert_eq!(one, "Move 1 file to the Recycle Bin?");
            assert_eq!(three, "Move 3 files to the Recycle Bin?");
            assert_eq!(button, "Move to Recycle Bin");
        }
        assert!(detail(1).starts_with("It leaves the playlist too"));
        assert!(detail(1).ends_with("can bring it back."));
        assert!(detail(3).starts_with("They leave the playlist too"));
        assert!(detail(3).ends_with("can bring them back."));
        let why = anyhow::anyhow!("access denied");
        assert!(failed(&why, 0).contains("access denied. The playlist keeps them"));
        assert!(failed(&why, 1).contains("1 file went there"));
        assert!(failed(&why, 2).contains("2 files went there"));
    }

    #[test]
    fn the_shell_gets_each_path_ended_by_a_nul_and_the_list_by_two() {
        let list = shell_list(&[PathBuf::from(r"D:\Music\a.mp3"), PathBuf::from("b")]);
        let text: Vec<u16> = r"D:\Music\a.mp3"
            .encode_utf16()
            .chain([0])
            .chain("b".encode_utf16())
            .chain([0, 0])
            .collect();
        assert_eq!(list, text);
        assert_eq!(shell_list(&[]), [0]);
        let from_a_playlist = shell_list(&[PathBuf::from("D:/Music/sub/a.mp3")]);
        let shell: Vec<u16> = r"D:\Music\sub\a.mp3".encode_utf16().chain([0, 0]).collect();
        assert_eq!(from_a_playlist, shell, "the shell gets backslashes");
    }
}
