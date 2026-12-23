//! Covers for Find info (spec 6.1, BS45): the front cover of a release
//! MusicBrainz named, from the Cover Art Archive, made the JPEG a file
//! stores. Only the release's id goes there. The archive keeps its pictures
//! on archive.org and sends each request on to it.

use super::{http, musicbrainz};
use crate::tags;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const ENDPOINT: &str = "https://coverartarchive.org/release";
/// The archive's size of at least a stored cover's 1000 x 1000.
const SIZE: &str = "front-1200";
/// No cover of that size comes near this many bytes.
const MOST_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The archive is out for a moment: how long it asks to wait.
    Busy(Option<Duration>),
    /// The request didn't get through, or the archive refused it.
    Offline(String),
    /// What came isn't a picture Bitstream can read.
    Unreadable(String),
    /// The load was called off before the request.
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Couldn't load the cover: ")?;
        match self {
            Error::Busy(_) => f.write_str("the Cover Art Archive is busy"),
            Error::Offline(why) | Error::Unreadable(why) => f.write_str(why),
            Error::Cancelled => f.write_str("it was stopped"),
        }
    }
}

impl std::error::Error for Error {}

/// Gets a release's front cover as the archive has it, or none when it has
/// none: the network, or a stand-in in a test.
pub trait Client: Send + Sync {
    fn front(&self, release: &str) -> Result<Option<Vec<u8>>, Error>;
}

/// A cover ready to show and to store.
#[derive(Debug, PartialEq, Eq)]
pub struct Cover {
    /// The JPEG that goes into the file.
    pub jpeg: Vec<u8>,
    /// A small one for the lists.
    pub small: Vec<u8>,
}

/// The front cover of `release`, or none when the archive has none. A busy
/// archive is asked again on MusicBrainz's schedule (BS55); `pause` does the
/// waiting. Once `cancel` is set the archive is asked no more.
pub fn fetch(
    client: &dyn Client,
    release: &str,
    cancel: &AtomicBool,
    pause: &dyn Fn(Duration),
) -> Result<Option<Arc<Cover>>, Error> {
    let mut attempt = 0;
    let picture = loop {
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        match client.front(release) {
            Err(Error::Busy(asked)) => match musicbrainz::retry_delay(attempt, asked) {
                Some(delay) => {
                    pause(delay);
                    attempt += 1;
                }
                None => return Err(Error::Busy(asked)),
            },
            other => break other?,
        }
    };
    let Some(picture) = picture else {
        return Ok(None);
    };
    let unreadable = |error: tags::Error| Error::Unreadable(error.to_string());
    let jpeg = tags::normalize_cover(&picture).map_err(unreadable)?;
    let small = tags::small_cover(&jpeg).map_err(unreadable)?;
    Ok(Some(Arc::new(Cover { jpeg, small })))
}

/// The Cover Art Archive over HTTPS.
pub struct Http {
    client: reqwest::blocking::Client,
    endpoint: String,
    most_bytes: u64,
}

impl Http {
    pub fn new() -> Result<Http, Error> {
        Http::at(ENDPOINT)
    }

    fn at(endpoint: &str) -> Result<Http, Error> {
        // archive.org takes its time over a picture nobody asked for lately.
        let client = http::client(Duration::from_secs(40))
            .map_err(|error| Error::Offline(error.to_string()))?;
        Ok(Http {
            client,
            endpoint: endpoint.to_string(),
            most_bytes: MOST_BYTES,
        })
    }
}

impl Client for Http {
    fn front(&self, release: &str) -> Result<Option<Vec<u8>>, Error> {
        let offline = |error: reqwest::Error| Error::Offline(http::describe(&error));
        let mut address = reqwest::Url::parse(&self.endpoint)
            .map_err(|error| Error::Offline(error.to_string()))?;
        if let Ok(mut path) = address.path_segments_mut() {
            path.push(release).push(SIZE);
        }
        let response = self.client.get(address).send().map_err(offline)?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if http::is_busy(status) {
            return Err(Error::Busy(http::retry_after(&response)));
        }
        if !status.is_success() {
            return Err(Error::Offline(format!("it answered {status}")));
        }
        match http::body(response, self.most_bytes) {
            Ok(picture) => Ok(Some(picture)),
            Err(http::Trouble::Broken(why)) => Err(Error::Offline(why)),
            Err(too_long @ http::Trouble::TooLong(_)) => {
                Err(Error::Unreadable(too_long.to_string()))
            }
        }
    }
}

/// What stands in for the archive when the network client can't even be made.
struct Unavailable(Error);

impl Client for Unavailable {
    fn front(&self, _: &str) -> Result<Option<Vec<u8>>, Error> {
        Err(self.0.clone())
    }
}

/// The real archive.
pub fn real() -> Arc<dyn Client> {
    match Http::new() {
        Ok(http) => Arc::new(http),
        Err(error) => Arc::new(Unavailable(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::Mutex;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(width, height, image::Rgb([200, 40, 10]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    /// Gives its answers one after another.
    struct Answers(Mutex<Vec<Result<Option<Vec<u8>>, Error>>>);

    impl Client for Answers {
        fn front(&self, _: &str) -> Result<Option<Vec<u8>>, Error> {
            self.0.lock().unwrap().remove(0)
        }
    }

    fn answers(list: Vec<Result<Option<Vec<u8>>, Error>>) -> Answers {
        Answers(Mutex::new(list))
    }

    #[test]
    fn a_cover_comes_as_the_jpeg_to_store_and_a_small_one() {
        let client = answers(vec![Ok(Some(png(1200, 600)))]);
        let cover = fetch(&client, "rel", &AtomicBool::new(false), &|_| {})
            .unwrap()
            .expect("a cover");
        let size = |bytes: &[u8]| {
            let picture = image::load_from_memory(bytes).unwrap();
            (picture.width(), picture.height())
        };
        assert_eq!(size(&cover.jpeg), (1000, 500));
        assert_eq!(size(&cover.small), (256, 128));
        assert_eq!(
            image::guess_format(&cover.jpeg).unwrap(),
            image::ImageFormat::Jpeg
        );
    }

    #[test]
    fn a_busy_archive_is_asked_again_after_the_wait_it_names() {
        let waited = RefCell::new(Vec::new());
        let pause = |time: Duration| waited.borrow_mut().push(time.as_secs());
        let client = answers(vec![
            Err(Error::Busy(None)),
            Err(Error::Busy(Some(Duration::from_secs(9)))),
            Ok(None),
        ]);
        assert_eq!(
            fetch(&client, "rel", &AtomicBool::new(false), &pause),
            Ok(None)
        );
        assert_eq!(*waited.borrow(), [1, 9]);
        let client = answers(vec![Err(Error::Busy(None)); 5]);
        let error = fetch(&client, "rel", &AtomicBool::new(false), &pause).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Couldn't load the cover: the Cover Art Archive is busy"
        );
    }

    #[test]
    fn an_error_and_a_broken_picture_say_why() {
        let client = answers(vec![
            Err(Error::Offline("no connection".into())),
            Ok(Some(b"not a picture".to_vec())),
        ]);
        let error = fetch(&client, "rel", &AtomicBool::new(false), &|_| {}).unwrap_err();
        assert_eq!(error.to_string(), "Couldn't load the cover: no connection");
        let error = fetch(&client, "rel", &AtomicBool::new(false), &|_| {}).unwrap_err();
        assert!(matches!(error, Error::Unreadable(_)), "{error:?}");
    }

    fn answer(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut answer = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        answer.extend_from_slice(body);
        answer
    }

    #[test]
    fn the_archive_is_asked_by_the_release_and_followed_where_it_sends() {
        let (address, served) = http::serve(vec![
            answer("307 Temporary Redirect", "Location: /items/1.jpg\r\n", b""),
            answer("200 OK", "", b"picture"),
            answer("404 Not Found", "", b"nothing"),
            answer("503 Busy", "Retry-After: 3\r\n", b""),
            answer("403 Forbidden", "", b""),
        ]);
        let http = Http::at(&format!("{address}/release")).unwrap();
        assert_eq!(http.front("a/b").unwrap().as_deref(), Some(&b"picture"[..]));
        assert_eq!(http.front("rel").unwrap(), None, "no cover");
        assert_eq!(
            http.front("rel"),
            Err(Error::Busy(Some(Duration::from_secs(3))))
        );
        assert_eq!(
            http.front("rel"),
            Err(Error::Offline("it answered 403 Forbidden".into()))
        );
        let asked = served.join().unwrap();
        assert_eq!(
            asked[0], "GET /release/a%2Fb/front-1200 HTTP/1.1",
            "an id can't lead elsewhere"
        );
        assert_eq!(asked[1], "GET /items/1.jpg HTTP/1.1");
    }

    #[test]
    fn a_cover_past_the_limit_is_an_error_and_not_a_cut_picture() {
        let (address, served) = http::serve(vec![answer("200 OK", "", b"picture")]);
        let mut http = Http::at(&format!("{address}/release")).unwrap();
        http.most_bytes = 6;
        let refused = http.front("rel");
        assert!(
            matches!(&refused, Err(Error::Unreadable(why)) if why.starts_with("it is larger than")),
            "{refused:?}"
        );
        served.join().unwrap();
    }

    #[test]
    fn a_load_called_off_while_the_archive_is_busy_asks_no_more() {
        let cancel = AtomicBool::new(false);
        let client = answers(vec![Err(Error::Busy(None))]);
        let pause = |_| cancel.store(true, Ordering::Release);
        assert_eq!(
            fetch(&client, "rel", &cancel, &pause),
            Err(Error::Cancelled)
        );
    }

    #[test]
    fn without_a_network_client_every_cover_says_why() {
        let client = Unavailable(Error::Offline("no TLS".into()));
        assert_eq!(client.front("rel"), Err(Error::Offline("no TLS".into())));
    }
}
