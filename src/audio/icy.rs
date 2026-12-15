//! What an internet radio station says about itself over ICY (spec 3): the
//! headers it answers with (its name, its bitrate) and the metadata it puts
//! into the sound every few kilobytes, whose `StreamTitle` names what plays.

/// The title in one metadata block: `StreamTitle='Artist - Title';...`.
/// Stations write it in UTF-8 or in a Windows code page; a title that is
/// empty, or only the dash between an artist and a title, is none.
pub fn stream_title(block: &[u8]) -> Option<String> {
    const KEY: &[u8] = b"StreamTitle='";
    let start = find(block, KEY)? + KEY.len();
    let rest = &block[start..];
    // A title may hold an apostrophe ("Don't Stop"); it ends at "';" or at
    // the last quote of the block.
    let end = find(rest, b"';")
        .or_else(|| rest.iter().rposition(|&b| b == b'\''))
        .unwrap_or(rest.len());
    let text = crate::text::decode(&rest[..end]);
    let title = text
        .trim()
        .trim_start_matches("- ")
        .trim_end_matches(" -")
        .trim();
    (!title.is_empty() && title != "-").then(|| title.to_string())
}

/// A header's value from the ICY headers FFmpeg keeps ("icy-name: Night
/// Jazz\r\nicy-br: 128\r\n"), by its name in any case.
pub fn header(headers: &str, name: &str) -> Option<String> {
    headers.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        let value = value.trim();
        (key.trim().eq_ignore_ascii_case(name) && !value.is_empty()).then(|| value.to_string())
    })
}

/// The station's bitrate in kbps from its `icy-br` header: "128", or
/// "128,128" from servers that repeat it.
pub fn bitrate(headers: &str) -> Option<u32> {
    header(headers, "icy-br")?
        .split(',')
        .next()?
        .trim()
        .parse()
        .ok()
        .filter(|&kbps| kbps > 0)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_comes_out_of_the_block() {
        assert_eq!(
            stream_title(b"StreamTitle='Okean Elzy - Obijmy';StreamUrl='';").as_deref(),
            Some("Okean Elzy - Obijmy")
        );
        assert_eq!(
            stream_title(b"StreamUrl='http://a';StreamTitle='Night Jazz';").as_deref(),
            Some("Night Jazz"),
            "the title needn't come first"
        );
    }

    #[test]
    fn an_apostrophe_inside_the_title_stays() {
        assert_eq!(
            stream_title(b"StreamTitle='Hromada Brass - Kyiv's Rockin'';").as_deref(),
            Some("Hromada Brass - Kyiv's Rockin'")
        );
        assert_eq!(
            stream_title(b"StreamTitle='Can't Stop'\0\0\0").as_deref(),
            Some("Can't Stop"),
            "no closing semicolon: up to the last quote"
        );
    }

    #[test]
    fn empty_titles_and_lone_dashes_are_none() {
        assert_eq!(stream_title(b"StreamTitle='';"), None);
        assert_eq!(stream_title(b"StreamTitle=' - ';"), None);
        assert_eq!(stream_title(b"StreamUrl='http://a';"), None);
        assert_eq!(
            stream_title(b"StreamTitle='Kalyna Drift - ';").as_deref(),
            Some("Kalyna Drift"),
            "an artist with no title yet"
        );
    }

    #[test]
    fn titles_in_a_windows_code_page_are_read() {
        let (cp1251, _, _) =
            encoding_rs::WINDOWS_1251.encode("StreamTitle='Океан Ельзи - Обійми';");
        assert_eq!(
            stream_title(&cp1251).as_deref(),
            Some("Океан Ельзи - Обійми")
        );
        assert_eq!(
            stream_title("StreamTitle='Бумбокс - Хобі';".as_bytes()).as_deref(),
            Some("Бумбокс - Хобі")
        );
    }

    #[test]
    fn headers_give_the_name_and_bitrate() {
        let headers = "icy-name: Night Jazz\r\nICY-BR: 128,128\r\nicy-genre:\r\n";
        assert_eq!(header(headers, "icy-name").as_deref(), Some("Night Jazz"));
        assert_eq!(header(headers, "icy-genre"), None, "empty");
        assert_eq!(header(headers, "icy-url"), None);
        assert_eq!(bitrate(headers), Some(128));
        assert_eq!(bitrate("icy-br: 0\r\n"), None);
        assert_eq!(bitrate("icy-br: fast\r\n"), None);
    }
}
