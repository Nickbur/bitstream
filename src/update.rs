//! Updates, only when the user allows them. Bitstream asks the latest GitHub
//! release for its `latest.json`, downloads the installer it names, checks the
//! download against the signing key built into Bitstream and only then starts
//! it. This is the only code that goes online, and it runs only with the
//! launch check switched on in Settings or after Check now there.

use cargo_packager_updater::semver::Version;
use cargo_packager_updater::url::Url;
use cargo_packager_updater::{Config, Update, UpdaterBuilder};
use std::path::Path;
use std::time::Duration;

/// The manifest the release workflow attaches to every published release.
const ENDPOINT: &str = "https://github.com/Nickbur/bitstream/releases/latest/download/latest.json";
const RELEASES_URL: &str = "https://github.com/Nickbur/bitstream/releases";

/// The public half of the key the release workflow signs installers with
/// (`cargo packager signer`). A download that doesn't match it is rejected.
const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEU5RkI5ODEzNEI1MDFEMTYKUldRV0hWQkxFNWo3NlcySHhVMlh6MVM1MXJDaGViL0ptemZKVGVCdXVlNFEwTWpBV2x1MkVQVDAK";

/// The question to GitHub: an answer of a few kilobytes.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// The download as a whole: about 20 MB with the decoders and the MIDI bank,
/// which takes minutes on a slow line.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Where updates come from: the release feed, or a test server in tests.
#[derive(Clone)]
pub struct Feed {
    endpoint: Url,
    public_key: String,
}

impl Feed {
    /// A feed at `endpoint` with the official key: a test points it at a
    /// server that isn't there.
    #[cfg(test)]
    pub fn at(endpoint: &str) -> Feed {
        Feed {
            endpoint: endpoint.parse().expect("an address"),
            ..Feed::official()
        }
    }

    pub fn official() -> Feed {
        Feed {
            endpoint: ENDPOINT.parse().expect("valid update endpoint"),
            public_key: PUBLIC_KEY.into(),
        }
    }
}

/// A newer version, ready to download.
#[derive(Clone, Debug)]
pub struct Available {
    pub version: String,
    update: Update,
}

/// The GitHub release page of `version`, with its notes and downloads.
pub fn release_page(version: &str) -> String {
    format!("{RELEASES_URL}/tag/v{version}")
}

/// Ask the feed whether a version newer than `current` is out.
pub fn check(feed: &Feed, current: &str) -> Result<Option<Available>, String> {
    let version: Version = current
        .parse()
        .map_err(|e| format!("invalid version {current}: {e}"))?;
    let config = Config {
        endpoints: vec![feed.endpoint.clone()],
        pubkey: feed.public_key.clone(),
        windows: None,
    };
    let updater = UpdaterBuilder::new(version, config)
        .header("User-Agent", format!("Bitstream/{current}"))
        .map_err(|e| e.to_string())?
        .timeout(CHECK_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;
    let update = updater.check().map_err(|e| describe(&e))?;
    Ok(update.map(|mut update| {
        update.timeout = Some(DOWNLOAD_TIMEOUT);
        Available {
            version: update.version.clone(),
            update,
        }
    }))
}

/// The launch check (spec 12): with the switch on, ask the feed once and
/// return the newer version it found. A failure is logged, never shown: the
/// player works the same without it.
pub fn check_at_launch(feed: &Feed, enabled: bool, current: &str) -> Option<Available> {
    if !enabled {
        return None;
    }
    match check(feed, current) {
        Ok(found) => found,
        Err(e) => {
            log::warn!("update check failed: {e}");
            None
        }
    }
}

/// Download the installer. The bytes come back only when their signature
/// matches the built-in key.
pub fn download(available: &Available) -> Result<Vec<u8>, String> {
    available.update.download().map_err(|e| describe(&e))
}

/// The library's error in words for the Settings line: the cases people
/// meet get plain text, anything else keeps the library's message.
fn describe(error: &cargo_packager_updater::Error) -> String {
    use cargo_packager_updater::Error;
    match error {
        Error::ReleaseNotFound => "GitHub has no release of Bitstream to compare with".into(),
        Error::Reqwest(e) if e.is_timeout() => "GitHub took too long to answer".into(),
        Error::Reqwest(e) if e.is_connect() => "no connection to GitHub".into(),
        Error::Minisign(_) => {
            "the download doesn't match Bitstream's signing key, so it was not installed".into()
        }
        other => other.to_string(),
    }
}

/// How this copy of Bitstream was installed decides whether it can update
/// itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    /// By Bitstream's installer on Windows, or as `Bitstream.app` on macOS:
    /// an update replaces it in place.
    Installer,
    /// A portable copy, a package manager's folder or a build from source:
    /// it updates the way it was installed.
    Elsewhere,
}

/// Whether `exe` sits directly in `dir`. Windows paths compare without case.
#[cfg(any(windows, test))]
fn exe_in_dir(exe: &Path, dir: &Path) -> bool {
    let Some(parent) = exe.parent() else {
        return false;
    };
    let normalize = |p: &Path| {
        let text = p.to_string_lossy().replace('\\', "/");
        let text = text.trim_end_matches('/').to_string();
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text
        }
    };
    normalize(parent) == normalize(dir)
}

/// Whether `exe` is the binary inside an `.app` bundle.
#[cfg(any(target_os = "macos", test))]
fn exe_in_app_bundle(exe: &Path) -> bool {
    exe.to_string_lossy()
        .replace('\\', "/")
        .contains(".app/Contents/MacOS/")
}

/// How the running copy was installed. A debug build never updates itself.
pub fn install_kind() -> Install {
    if cfg!(debug_assertions) {
        return Install::Elsewhere;
    }
    let Ok(exe) = std::env::current_exe() else {
        return Install::Elsewhere;
    };
    // A copy started from the disk image (or moved aside by Gatekeeper's
    // translocation) can't replace itself: the update would fail on a
    // read-only disk. It gets the download page instead.
    if crate::autostart::runs_from_read_only_place() {
        return Install::Elsewhere;
    }
    if platform::installed_by_installer(&exe) {
        Install::Installer
    } else {
        Install::Elsewhere
    }
}

/// Start the verified installer; the caller then quits Bitstream the normal
/// way.
///
/// Windows: the installer runs in passive mode (`/P`) and starts Bitstream
/// again when it's done (`/R`). Before it copies anything it runs
/// `bitstream --quit`, which waits for this copy to finish quitting.
/// macOS: the new `Bitstream.app` replaces this one right away, and a helper
/// opens it as soon as this process has exited.
pub fn start_install(available: &Available, bytes: Vec<u8>) -> Result<(), String> {
    platform::start_install(available, bytes)
}

#[cfg(windows)]
mod platform {
    use super::{Available, exe_in_dir};
    use std::path::Path;
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    /// The installer records where it put Bitstream as the default value of
    /// this key; a copy running from anywhere else wasn't installed by it.
    const INSTALL_KEY: &str = r"Software\burakov\Bitstream";

    pub fn installed_by_installer(exe: &Path) -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(INSTALL_KEY)
            .and_then(|key| key.get_value::<String, _>(""))
            .is_ok_and(|dir| exe_in_dir(exe, Path::new(&dir)))
    }

    pub fn start_install(available: &Available, bytes: Vec<u8>) -> Result<(), String> {
        let path = std::env::temp_dir().join(format!("Bitstream-{}-setup.exe", available.version));
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        std::process::Command::new(&path)
            .args(["/P", "/R"])
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Available, exe_in_app_bundle};
    use std::path::Path;

    pub fn installed_by_installer(exe: &Path) -> bool {
        exe_in_app_bundle(exe)
    }

    pub fn start_install(available: &Available, bytes: Vec<u8>) -> Result<(), String> {
        available.update.install(bytes).map_err(|e| e.to_string())?;
        // `$0` is the bundle path, passed as an argument so no quoting can break it.
        let script = format!(
            "while kill -0 {} 2>/dev/null; do sleep 0.2; done; open \"$0\"",
            std::process::id()
        );
        std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .arg(&available.update.extract_path)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Bitstream is built for Windows and macOS only; elsewhere it doesn't update.
#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::Available;
    use std::path::Path;

    pub fn installed_by_installer(_exe: &Path) -> bool {
        false
    }

    pub fn start_install(_available: &Available, _bytes: Vec<u8>) -> Result<(), String> {
        Err("Bitstream can't update itself on this system".into())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// A key made for these tests only (`cargo packager signer generate`, no
    /// password), the signature of [`SAMPLE`] made with it, and the sample.
    const TEST_PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDk2OTExQTA5MkNBMEQxRkYKUldULzBhQXNDUnFSbGdhSlhzOVpkZERteUd5WC9CRzNhbUp2WGVsL1Y1ZVoyU3l3S1dyUzBtS0QK";
    const TEST_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIGNhcmdvLXBhY2thZ2VyIHNlY3JldCBrZXkKUlVULzBhQXNDUnFSbHRaaGdMVGxkYzcwb29Fc1FrenVqVkMxYWUzR2I4WXUrOWdkVTVzam90UmpQMzR6TjU1ODJXWnFkMHNJU0krSzRVQW4xRWlnVGh5ZUdCNTA0MEw1YXdZPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3MTYzMzI4CWZpbGU6c2FtcGxlLmJpbgpaZnBFaGNIZFA2UEowYWNBYmp6QmY3aHd2RThEeGFvSEFTM080STZWRE1zbjBId3NyekpLcllZYlZQZjF4Y2dlWGdQRmF5dXV4TWFuZDBnMENiUE9DZz09Cg==";
    const SAMPLE: &[u8] = b"Bitstream test installer 1.2.0";

    /// Version 1.2.0, as a check against a test feed finds it.
    pub(crate) fn found() -> Available {
        check(&serve(SAMPLE), "1.0.0")
            .unwrap()
            .expect("1.2.0 is newer")
    }

    /// Serve `latest.json` for version 1.2.0 and `installer` as its download,
    /// for as many requests as the test makes. Returns the feed.
    fn serve(installer: &'static [u8]) -> Feed {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let target = cargo_packager_updater::target().unwrap();
        let manifest = format!(
            r#"{{"version":"1.2.0","notes":"Gapless playback","pub_date":"2026-12-13T00:00:00Z","platforms":{{"{target}":{{"url":"{base}/Bitstream-setup.exe","signature":"{TEST_SIGNATURE}","format":"nsis"}}}}}}"#
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut request_line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                reader.read_line(&mut request_line).unwrap();
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap() <= 2 {
                        break;
                    }
                }
                let body: &[u8] = if request_line.contains("latest.json") {
                    manifest.as_bytes()
                } else {
                    installer
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
            }
        });
        Feed {
            endpoint: format!("{base}/latest.json").parse().unwrap(),
            public_key: TEST_PUBLIC_KEY.into(),
        }
    }

    #[test]
    fn a_newer_release_is_found_and_its_download_verified() {
        let feed = serve(SAMPLE);
        let available = check(&feed, "1.0.0").unwrap().expect("1.2.0 is newer");
        assert_eq!(available.version, "1.2.0");
        assert_eq!(
            available.update.timeout,
            Some(DOWNLOAD_TIMEOUT),
            "the download has minutes, the question seconds"
        );
        assert_eq!(download(&available).unwrap(), SAMPLE);
    }

    #[test]
    fn the_same_version_is_not_an_update() {
        let feed = serve(SAMPLE);
        assert!(check(&feed, "1.2.0").unwrap().is_none());
        assert!(
            check(&feed, "1.3.0").unwrap().is_none(),
            "never a downgrade"
        );
    }

    #[test]
    fn a_tampered_download_is_rejected() {
        let feed = serve(b"Bitstream test installer 1.2.0, with something added");
        let available = check(&feed, "1.0.0").unwrap().unwrap();
        assert_eq!(
            download(&available).unwrap_err(),
            "the download doesn't match Bitstream's signing key, so it was not installed"
        );
    }

    #[test]
    fn a_feed_without_a_release_says_so() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut line = String::new();
                let _ = BufReader::new(stream.try_clone().unwrap()).read_line(&mut line);
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        let feed = Feed {
            endpoint: format!("{base}/latest.json").parse().unwrap(),
            public_key: TEST_PUBLIC_KEY.into(),
        };
        assert_eq!(
            check(&feed, "1.0.0").unwrap_err(),
            "GitHub has no release of Bitstream to compare with"
        );
    }

    #[test]
    fn an_unreachable_feed_is_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let feed = Feed {
            endpoint: format!("http://{address}/latest.json").parse().unwrap(),
            public_key: TEST_PUBLIC_KEY.into(),
        };
        assert_eq!(
            check(&feed, "1.0.0").unwrap_err(),
            "no connection to GitHub"
        );
        assert!(check(&feed, "not a version").is_err());
        assert!(
            check_at_launch(&feed, true, "1.0.0").is_none(),
            "a failed launch check is only logged"
        );
    }

    #[test]
    fn the_launch_check_asks_only_when_switched_on() {
        let feed = serve(SAMPLE);
        assert!(check_at_launch(&feed, false, "1.0.0").is_none());
        let found = check_at_launch(&feed, true, "1.0.0").expect("1.2.0 is newer");
        assert_eq!(found.version, "1.2.0");
    }

    #[test]
    fn the_official_feed_and_release_pages_point_at_github() {
        let feed = Feed::official();
        assert!(
            feed.endpoint
                .as_str()
                .ends_with("/releases/latest/download/latest.json")
        );
        assert_eq!(
            release_page("1.2.0"),
            "https://github.com/Nickbur/bitstream/releases/tag/v1.2.0"
        );
    }

    #[test]
    fn an_installed_copy_is_recognised_by_its_folder() {
        if cfg!(windows) {
            let exe = Path::new(r"C:\Users\olena\AppData\Local\Programs\Bitstream\bitstream.exe");
            assert!(exe_in_dir(
                exe,
                Path::new(r"c:\users\olena\appdata\local\programs\bitstream\")
            ));
            assert!(!exe_in_dir(
                exe,
                Path::new(r"C:\Users\olena\scoop\apps\bitstream\current")
            ));
        } else {
            let exe = Path::new("/Users/olena/bin/bitstream");
            assert!(exe_in_dir(exe, Path::new("/Users/olena/bin/")));
            assert!(!exe_in_dir(exe, Path::new("/Users/olena/Bin")));
        }
        assert!(!exe_in_dir(Path::new(""), Path::new("/")));
        assert!(exe_in_app_bundle(Path::new(
            "/Applications/Bitstream.app/Contents/MacOS/bitstream"
        )));
        assert!(!exe_in_app_bundle(Path::new("/usr/local/bin/bitstream")));
        assert_eq!(
            install_kind(),
            Install::Elsewhere,
            "a test build never updates itself"
        );
    }
}
