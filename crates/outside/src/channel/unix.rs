//! A Unix socket in the app's folder of the user's Library, not in the temp
//! folder: some agents give the programs they run a temp folder of their own.

use std::io::{self, ErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

pub(crate) struct Listener {
    socket: UnixListener,
    path: PathBuf,
}

impl Listener {
    /// Fails when a running copy of the app listens already.
    pub fn open(id: &str) -> io::Result<Listener> {
        let path = path(id)?;
        if connect(id).is_ok() {
            return Err(ErrorKind::AddrInUse.into());
        }
        // What a copy that crashed left behind.
        let _ = std::fs::remove_file(&path);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let socket = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Listener { socket, path })
    }

    /// Wait for the next caller.
    pub fn accept(&mut self) -> io::Result<UnixStream> {
        self.socket.accept().map(|(stream, _)| stream)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A connection to the app; `NotFound` when nobody listens.
pub(crate) fn connect(id: &str) -> io::Result<UnixStream> {
    UnixStream::connect(path(id)?).map_err(|e| match e.kind() {
        // The socket of a copy that crashed: the file is there, nobody is
        // behind it.
        ErrorKind::ConnectionRefused => ErrorKind::NotFound.into(),
        _ => e,
    })
}

fn path(id: &str) -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or(ErrorKind::NotFound)?;
    Ok(PathBuf::from(home)
        .join("Library/Application Support")
        .join(id)
        .join("door.sock"))
}
