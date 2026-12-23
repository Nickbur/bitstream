//! What reaches the player from outside its window: the tray, the global
//! hotkeys, the media keys, a click on the track-change card, files from a
//! second launch or from Finder. Some of it arrives on other threads, so it
//! goes into one queue the main loop empties on each look.

use crate::instance::Open;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{LazyLock, Mutex};

/// A playback command from the tray, a hotkey or the media keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playback {
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    VolumeUp,
    VolumeDown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Bring the window up.
    Show,
    Quit,
    Playback(Playback),
    /// The system media panel's slider: seconds into the track.
    Seek(f64),
    Open(Open),
}

static INBOX: LazyLock<(Sender<Request>, Mutex<Receiver<Request>>)> = LazyLock::new(|| {
    let (sender, receiver) = channel();
    (sender, Mutex::new(receiver))
});

/// Leave a request for the main loop. Any thread may call it.
pub fn send(request: Request) {
    // The receiver lives as long as the process, so this can't fail.
    let _ = INBOX.0.send(request);
}

/// Everything sent since the last look, in order.
pub fn take() -> Vec<Request> {
    match INBOX.1.lock() {
        Ok(receiver) => receiver.try_iter().collect(),
        Err(poisoned) => poisoned.into_inner().try_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The only test that sends: the queue is shared by the whole process.
    #[test]
    fn requests_from_any_thread_come_out_in_order_once() {
        send(Request::Show);
        std::thread::spawn(|| send(Request::Playback(Playback::Next)))
            .join()
            .unwrap();
        send(Request::Quit);
        assert_eq!(
            take(),
            [
                Request::Show,
                Request::Playback(Playback::Next),
                Request::Quit
            ]
        );
        assert!(take().is_empty());
    }
}
