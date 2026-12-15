//! Launch at login via the OS mechanism (Run registry key on Windows,
//! LaunchAgent on macOS). Off by default (spec BS18); the switch is in
//! Settings, General.

use anyhow::{Context, Result, bail};
use auto_launch::{AutoLaunch, AutoLaunchBuilder, WindowsEnableMode};
use std::path::Path;

/// Passed when Bitstream is launched at login so it starts hidden in the tray.
pub const MINIMIZED_ARG: &str = "--minimized";

/// Where Windows keeps each login item's on/off switch (the one Task Manager
/// and Settings show), under `HKEY_CURRENT_USER`. auto-launch writes this
/// item's value there when it turns the item on and leaves it when it turns
/// it off, so `disable` takes it away too (spec BS31).
#[cfg(any(windows, test))]
const STARTUP_APPROVED: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

fn builder() -> Result<AutoLaunch> {
    let exe = std::env::current_exe().context("resolve current exe path")?;
    let exe = exe.to_string_lossy().to_string();
    // The Run value is a whole command line (path, then arguments): quote the
    // path so one with spaces, like under Program Files, still launches.
    #[cfg(windows)]
    let exe = format!("\"{exe}\"");
    let mut b = AutoLaunchBuilder::new();
    b.set_app_name(crate::config::APP_NAME);
    b.set_app_path(&exe);
    b.set_args(&[MINIMIZED_ARG]);
    // Always this user's own Run key: the default would register for every
    // user of the machine (HKLM) whenever Bitstream happens to run elevated.
    b.set_windows_enable_mode(WindowsEnableMode::CurrentUser);
    #[cfg(target_os = "macos")]
    {
        b.set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent);
        // Names Bitstream.app as the agent's owner, so Login Items and the
        // background-activity notice show Bitstream rather than the developer.
        b.set_bundle_identifiers(&[crate::config::BUNDLE_ID]);
    }
    b.build().context("build auto-launch config")
}

/// Whether this copy can't be a login item because it runs from a read-only
/// place that is gone by the next login: on macOS, a downloaded app opened
/// from its disk image runs from that image, or from a temporary copy macOS
/// makes of it (App Translocation).
pub fn runs_from_read_only_place() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_translocated(&exe) || on_read_only_volume(&exe))
}

fn is_translocated(exe: &Path) -> bool {
    cfg!(target_os = "macos")
        && exe
            .components()
            .any(|c| c.as_os_str() == "AppTranslocation")
}

/// Whether `path` is on a volume mounted read-only, such as a disk image.
#[cfg(unix)]
fn on_read_only_volume(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is NUL-terminated, and `stat` is read only after
    // statvfs succeeded, which means it filled it in.
    unsafe {
        libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) == 0
            && stat.assume_init().f_flag & libc::ST_RDONLY != 0
    }
}

#[cfg(not(unix))]
fn on_read_only_volume(_path: &Path) -> bool {
    false
}

pub fn enable() -> Result<()> {
    if runs_from_read_only_place() {
        bail!(
            "Bitstream runs from its disk image or from a temporary copy macOS made of it, and neither is there at the next login. Move Bitstream to Applications, open it from there and try again."
        );
    }
    builder()?.enable().context("enable login autostart")
}

pub fn disable() -> Result<()> {
    let item = builder()?;
    item.disable().context("disable login autostart")?;
    #[cfg(windows)]
    forget_approval(approval_value(&item)).context("remove the login item's switch")?;
    Ok(())
}

/// The name of this item's value under [`STARTUP_APPROVED`]: auto-launch
/// names it like the Run value.
#[cfg(any(windows, test))]
fn approval_value(item: &AutoLaunch) -> &str {
    item.get_app_name()
}

/// Take `name` out of [`STARTUP_APPROVED`]; a key or value that isn't there
/// is fine.
#[cfg(windows)]
fn forget_approval(name: &str) -> std::io::Result<()> {
    use std::io::ErrorKind;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
    let key = match RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(STARTUP_APPROVED, KEY_SET_VALUE)
    {
        Ok(key) => key,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    match key.delete_value(name) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        outcome => outcome,
    }
}

pub fn is_enabled() -> bool {
    builder()
        .and_then(|a| a.is_enabled().map_err(Into::into))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{builder, is_translocated, on_read_only_volume};
    use std::path::Path;

    #[test]
    fn a_translocated_copy_is_recognised_on_macos_only() {
        let translocated = Path::new(
            "/private/var/folders/f3/xyz/T/AppTranslocation/899FDDC2-8A26/d/Bitstream.app/Contents/MacOS/bitstream",
        );
        assert_eq!(is_translocated(translocated), cfg!(target_os = "macos"));
        assert!(!is_translocated(Path::new(
            "/Applications/Bitstream.app/Contents/MacOS/bitstream"
        )));
        assert!(!is_translocated(Path::new(
            "/Users/olena/AppTranslocationNotes/bitstream"
        )));
    }

    #[test]
    fn a_writable_folder_is_not_a_read_only_place() {
        assert!(!on_read_only_volume(&std::env::temp_dir()));
        assert!(!on_read_only_volume(Path::new("/no/such/place")));
    }

    #[test]
    fn turning_off_clears_the_switch_auto_launch_wrote_for_this_item() {
        // The key auto-launch writes the switch under, and the name it gives
        // the value: the Run value's.
        assert!(super::STARTUP_APPROVED.eq_ignore_ascii_case(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
        ));
        let item = builder().unwrap();
        assert_eq!(super::approval_value(&item), crate::config::APP_NAME);
    }

    #[test]
    fn the_login_item_starts_this_executable_hidden() {
        let item = builder().unwrap();
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().into_owned();
        assert!(item.get_app_path().contains(&name));
        assert_eq!(item.get_args(), [super::MINIMIZED_ARG]);
        assert_eq!(item.get_app_name(), crate::config::APP_NAME);
    }

    /// The macOS system volume is sealed read-only, like a mounted disk image.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_sealed_system_volume_is_read_only() {
        assert!(on_read_only_volume(Path::new("/usr/bin/true")));
    }
}
