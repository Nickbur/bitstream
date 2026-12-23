//! A named pipe. Its name carries the user's SID, because all users of a
//! computer share one list of pipes, and its access list has that user alone.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const BUFFER: u32 = 64 * 1024;
/// How long a caller waits for a free instance while others are being let in.
const CROWDED: Duration = Duration::from_secs(5);

pub(crate) struct Listener {
    path: Vec<u16>,
    access: Access,
    /// The instance the next caller gets. There is always one, so nobody
    /// finds the pipe missing while the app runs.
    free: File,
}

impl Listener {
    /// Fails when the name is taken already: by a second copy of the app, or
    /// by a program that wants to be taken for it.
    pub fn open(id: &str) -> io::Result<Listener> {
        let user = user_sid()?;
        let path = wide(&path(id, &user));
        let access = Access::only(&user)?;
        let free = instance(&path, &access, FILE_FLAG_FIRST_PIPE_INSTANCE)?;
        Ok(Listener { path, access, free })
    }

    /// Wait for the next caller.
    pub fn accept(&mut self) -> io::Result<File> {
        loop {
            let pipe = self.free.as_raw_handle();
            // SAFETY: the handle is this listener's own open pipe instance.
            let connected = unsafe { ConnectNamedPipe(pipe, null_mut()) } != 0;
            let error = io::Error::last_os_error();
            let code = error.raw_os_error().map(|code| code as u32);
            // A caller that came before the wait is a caller all the same; one
            // that came and left before it (no data) used the instance up.
            let gone = !connected && code == Some(ERROR_NO_DATA);
            if !connected && !gone && code != Some(ERROR_PIPE_CONNECTED) {
                return Err(error);
            }
            let next = instance(&self.path, &self.access, 0)?;
            let taken = std::mem::replace(&mut self.free, next);
            if !gone {
                return Ok(taken);
            }
        }
    }
}

/// A connection to the app; `NotFound` when nobody listens.
pub(crate) fn connect(id: &str) -> io::Result<File> {
    let user = user_sid()?;
    let path = path(id, &user);
    let since = Instant::now();
    loop {
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            // Whoever holds the other end learns who calls, and can't act as
            // the caller.
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&path);
        match opened {
            Err(e)
                if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                    && since.elapsed() < CROWDED =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            opened => {
                let pipe = opened?;
                // Another user can make a pipe of this name while the app is
                // closed, to be sent the commands.
                expect_owner(&pipe, &user)?;
                return Ok(pipe);
            }
        }
    }
}

fn path(id: &str, user: &str) -> String {
    format!(r"\\.\pipe\{id}.{user}")
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn instance(path: &[u16], access: &Access, flags: u32) -> io::Result<File> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: access.0,
        bInheritHandle: 0,
    };
    // SAFETY: `path` ends with a zero and `attributes` outlives the call.
    let pipe = unsafe {
        CreateNamedPipeW(
            path.as_ptr(),
            PIPE_ACCESS_DUPLEX | flags,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            &attributes,
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the pipe was just made and nothing else owns it.
    Ok(unsafe { File::from_raw_handle(pipe) })
}

/// Who may open the pipe.
struct Access(PSECURITY_DESCRIPTOR);

// SAFETY: the descriptor is only read once it is made.
unsafe impl Send for Access {}

impl Access {
    /// One user, and nobody inherits anything.
    fn only(user: &str) -> io::Result<Access> {
        // The owner is named too: a process run as administrator would
        // otherwise leave the pipe to the Administrators group, and the
        // caller checks who owns it.
        let text = wide(&format!("O:{user}D:P(A;;GA;;;{user})"));
        let mut descriptor = null_mut();
        // SAFETY: `text` ends with a zero; the descriptor is freed by Drop.
        let made = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if made == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Access(descriptor))
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        // SAFETY: the system allocated the descriptor for `only`.
        unsafe { LocalFree(self.0) };
    }
}

/// The SID of the user this process runs as, like "S-1-5-21-...-1001".
fn user_sid() -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the pseudo handle of this process is always valid.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the token was just opened and nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0;
    // SAFETY: the first call only asks for the size.
    unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
    // Words, so the structure inside is aligned.
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    // SAFETY: the buffer has at least `size` bytes.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful call left a TOKEN_USER at the start of the buffer,
    // whose SID points into it.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    sid_text(sid)
}

/// Refuse a pipe that `user` doesn't own.
fn expect_owner(pipe: &File, user: &str) -> io::Result<()> {
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the handle is open; the descriptor, which `owner` points into,
    // is freed below.
    let failed = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if failed != 0 {
        return Err(io::Error::from_raw_os_error(failed as i32));
    }
    let owner = sid_text(owner);
    // SAFETY: the system allocated the descriptor for this call.
    unsafe { LocalFree(descriptor) };
    if owner? != user {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the pipe of this name belongs to another user, so nothing was sent to it",
        ));
    }
    Ok(())
}

/// A SID in its written form.
fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: the caller's `sid` is valid; the text is freed below.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the system returned a text that ends with a zero.
    let read = unsafe {
        let length = (0..).take_while(|at| *text.add(*at) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, length))
    };
    // SAFETY: the system allocated the text for this call.
    unsafe { LocalFree(text.cast()) };
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pipe_is_named_after_the_app_and_the_user() {
        let user = user_sid().expect("this process has a user");
        assert!(user.starts_with("S-1-5-"), "{user}");
        assert_eq!(
            path("net.burakov.Bitstream", "S-1-5-21-7"),
            r"\\.\pipe\net.burakov.Bitstream.S-1-5-21-7"
        );
    }

    #[test]
    fn a_pipe_of_another_owner_is_refused() {
        let id = format!("net.burakov.test-{}-owner", std::process::id());
        let _listener = Listener::open(&id).expect("a listener");
        let user = user_sid().expect("this process has a user");
        let pipe = connect(&id).expect("our own pipe");
        let error = expect_owner(&pipe, "S-1-5-18").expect_err("not the system's");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(expect_owner(&pipe, &user).is_ok());
    }

    #[test]
    fn an_access_list_needs_a_real_user() {
        assert!(Access::only("nobody at all").is_err());
    }
}
