//! The channel between the console program and the app: a named pipe on
//! Windows, a Unix socket elsewhere, open to the same user only.
//!
//! Not files in the app's data folder: they carry no answer, and a program
//! started by an app in a container (the Claude app is one) has a private
//! copy of that folder, so the files would never arrive.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(crate) use unix::{Listener, connect};
#[cfg(windows)]
pub(crate) use windows::{Listener, connect};

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Read, Write};

    fn id(test: &str) -> String {
        format!("net.burakov.test-{}-{test}", std::process::id())
    }

    #[test]
    fn nobody_listening_reads_as_not_found() {
        let error = connect(&id("silence")).expect_err("no listener");
        assert_eq!(error.kind(), ErrorKind::NotFound);
    }

    #[test]
    fn callers_are_heard_one_after_another_and_at_once() {
        let id = id("callers");
        let mut listener = Listener::open(&id).expect("a listener");
        let echo = std::thread::spawn(move || {
            let mut served = Vec::new();
            for _ in 0..12 {
                let mut stream = listener.accept().expect("a caller");
                served.push(std::thread::spawn(move || {
                    let mut byte = [0];
                    while stream.read_exact(&mut byte).is_ok() {
                        stream.write_all(&[byte[0] + 1]).expect("the caller waits");
                    }
                }));
            }
            for thread in served {
                thread.join().expect("an echo");
            }
        });
        let callers: Vec<_> = (0..12u8)
            .map(|n| {
                let id = id.clone();
                std::thread::spawn(move || {
                    let mut stream = connect(&id).expect("the listener");
                    stream.write_all(&[n]).expect("the listener reads");
                    let mut byte = [0];
                    stream.read_exact(&mut byte).expect("an echo");
                    assert_eq!(byte[0], n + 1);
                })
            })
            .collect();
        for caller in callers {
            caller.join().expect("a caller");
        }
        echo.join().expect("the listener");
    }

    #[test]
    fn a_second_listener_is_refused_while_the_first_one_listens() {
        let id = id("second");
        let first = Listener::open(&id).expect("the first");
        assert!(Listener::open(&id).is_err());
        drop(first);
        assert!(Listener::open(&id).is_ok(), "the name is free again");
    }
}
