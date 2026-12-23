//! "Show in Explorer" (Finder on macOS), spec 6, Row menu: open a folder in
//! the system's file manager with some of its files selected.

use crate::playlist::Reveal;

/// What the menu item is called on this platform.
pub const LABEL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in Explorer"
};

/// Open each folder with its files selected: one call of the shell per
/// folder, so all its files are selected together.
#[cfg(windows)]
pub fn show(folders: &[Reveal]) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree,
    };
    use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows_sys::Win32::UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName};

    /// The shell's item id of a path; the caller frees it.
    fn item_id(path: &std::path::Path) -> Option<*mut ITEMIDLIST> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .map(|unit| {
                if unit == u16::from(b'/') {
                    u16::from(b'\\')
                } else {
                    unit
                }
            })
            .chain(Some(0))
            .collect();
        let mut id: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated and outlives the call; `id` receives
        // a pointer the shell allocated.
        let result = unsafe {
            SHParseDisplayName(
                wide.as_ptr(),
                std::ptr::null_mut(),
                &mut id,
                0,
                std::ptr::null_mut(),
            )
        };
        (result >= 0 && !id.is_null()).then_some(id)
    }

    // SAFETY: COM is made ready for this thread; a thread that has it
    // already answers with a status that is not an error here.
    unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
    for reveal in folders {
        let Some(folder) = item_id(&reveal.folder) else {
            log::warn!("cannot show {} in Explorer", reveal.folder.display());
            continue;
        };
        let items: Vec<*mut ITEMIDLIST> = reveal
            .files
            .iter()
            .filter_map(|file| item_id(file))
            .collect();
        let pointers: Vec<*const ITEMIDLIST> = items.iter().map(|id| id.cast_const()).collect();
        let count = u32::try_from(pointers.len()).unwrap_or(0);
        // SAFETY: `folder` and `pointers` are item ids from the shell, alive
        // until freed below; `count` is the length of `pointers`.
        let result = unsafe {
            SHOpenFolderAndSelectItems(
                folder.cast_const(),
                count,
                if count == 0 {
                    std::ptr::null()
                } else {
                    pointers.as_ptr()
                },
                0,
            )
        };
        if result < 0 {
            log::warn!(
                "Explorer can't show {}: {result:#x}",
                reveal.folder.display()
            );
        }
        // SAFETY: each id came from `SHParseDisplayName` and is freed once.
        unsafe {
            CoTaskMemFree(folder.cast_const().cast());
            for id in items {
                CoTaskMemFree(id.cast_const().cast());
            }
        }
    }
}

/// Open the folders in Finder with the files selected. `open -R` selects
/// only the last file it is given, so Finder is asked through NSWorkspace,
/// all the files of a folder at once.
#[cfg(target_os = "macos")]
pub fn show(folders: &[Reveal]) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::{NSString, NSURL};

    for reveal in folders {
        if reveal.files.is_empty() {
            if let Err(e) = std::process::Command::new("open")
                .arg(&reveal.folder)
                .spawn()
            {
                log::warn!("Finder can't show {}: {e}", reveal.folder.display());
            }
            continue;
        }
        let urls: Vec<_> = reveal
            .files
            .iter()
            .map(|file| NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy())))
            .collect();
        // SAFETY: an array of our own holding the URLs above, which outlive
        // it, handed to the shared workspace; on the main thread.
        unsafe {
            let list: *mut AnyObject =
                msg_send![class!(NSMutableArray), arrayWithCapacity: urls.len()];
            for url in &urls {
                let _: () = msg_send![list, addObject: &**url];
            }
            let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            let _: () = msg_send![workspace, activateFileViewerSelectingURLs: list];
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn show(_folders: &[Reveal]) {}
