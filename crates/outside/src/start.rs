//! Starting the app out of sight.
//!
//! Never as a child of this program: what an agent starts ends with the
//! agent's command, and inside an app in a container (the Claude app is one)
//! it sees a private copy of the user's data folder, so a player would open
//! with an empty playlist. Explorer starts it on Windows, and `open` on
//! macOS, as if the user had.

use crate::App;
use std::io;

#[cfg(windows)]
pub(crate) fn start(app: &App) -> io::Result<()> {
    let folder = folder()?;
    let program = folder.join(format!("{}.exe", app.program));
    if !program.is_file() {
        return Err(io::Error::other(format!("no {}", program.display())));
    }
    through_explorer(&program, app.quiet, &folder).map_err(io::Error::other)
}

/// The folder this program is in: the app is beside it.
fn folder() -> io::Result<std::path::PathBuf> {
    let program = std::env::current_exe()?;
    let folder = program
        .parent()
        .ok_or_else(|| io::Error::other("this program is in no folder"))?;
    Ok(folder.to_path_buf())
}

/// Ask the running Explorer to start a program: the desktop is one of its
/// windows, and the object that window hands out runs inside Explorer.
#[cfg(windows)]
fn through_explorer(
    program: &std::path::Path,
    words: &str,
    folder: &std::path::Path,
) -> windows::core::Result<()> {
    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IDispatch,
        IServiceProvider,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows,
        SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{BSTR, Interface};

    // SAFETY: plain COM calls on interfaces this function holds; the process
    // ends soon after, so COM is never closed.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let mut handle = 0;
        let desktop = windows.FindWindowSW(
            &VARIANT::from(CSIDL_DESKTOP as i32),
            &VARIANT::default(),
            SWC_DESKTOP,
            &mut handle,
            SWFO_NEEDDISPATCH,
        )?;
        let browser: IShellBrowser = desktop
            .cast::<IServiceProvider>()?
            .QueryService(&SID_STopLevelBrowser)?;
        let view: IDispatch = browser
            .QueryActiveShellView()?
            .GetItemObject(SVGIO_BACKGROUND)?;
        let explorer: IShellDispatch2 =
            view.cast::<IShellFolderViewDual>()?.Application()?.cast()?;
        explorer.ShellExecute(
            &BSTR::from(program.as_os_str().to_string_lossy().as_ref()),
            &VARIANT::from(words),
            &VARIANT::from(folder.as_os_str().to_string_lossy().as_ref()),
            &VARIANT::from("open"),
            &VARIANT::from(SW_SHOWNORMAL.0),
        )
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn start(app: &App) -> io::Result<()> {
    use std::process::{Command, Stdio};
    let folder = folder()?;
    // Bitstream.app/Contents/MacOS: the bundle is two folders up.
    let bundle = folder
        .ancestors()
        .nth(2)
        .filter(|bundle| bundle.extension().is_some_and(|name| name == "app"));
    let mut command = match bundle {
        // -g: not brought to the front, -j: hidden.
        Some(bundle) => {
            let mut open = Command::new("/usr/bin/open");
            open.args(["-g", "-j", "-a"]).arg(bundle).arg("--args");
            open
        }
        // A build that was never packaged.
        None => Command::new(folder.join(app.program)),
    };
    let child = command
        .arg(app.quiet)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if bundle.is_none() {
        return Ok(());
    }
    let done = child.wait_with_output()?;
    if done.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("open ended with {}", done.status)))
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn start(app: &App) -> io::Result<()> {
    let program = folder()?.join(app.program);
    std::process::Command::new(program).arg(app.quiet).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_isnt_beside_this_one_is_named() {
        let app = App {
            name: "Kobza",
            id: "net.burakov.test-start",
            program: "no-such-kobza",
            quiet: "--minimized",
        };
        let error = start(&app).expect_err("no such program");
        if cfg!(windows) {
            assert!(error.to_string().contains("no-such-kobza.exe"), "{error}");
        }
    }
}
