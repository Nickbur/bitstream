//! Text that older programs wrote in the system's code page rather than
//! UTF-8: playlist and CUE files, and the titles some internet radio
//! stations send. It is read as UTF-8 (with or without a byte order mark),
//! UTF-16 when it has one, and otherwise as a Windows code page: 1251 for
//! Cyrillic names, 1252 for accented Latin ones. The two are told apart by
//! how the non-ASCII bytes sit: Cyrillic words are runs of them, while an
//! accented Latin word has one inside ASCII letters.

use encoding_rs::{Encoding, WINDOWS_1251, WINDOWS_1252};

pub fn decode(bytes: &[u8]) -> String {
    if let Some((encoding, bom)) = Encoding::for_bom(bytes) {
        return encoding
            .decode_without_bom_handling(&bytes[bom..])
            .0
            .into_owned();
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }
    let encoding = if looks_cyrillic(bytes) {
        WINDOWS_1251
    } else {
        WINDOWS_1252
    };
    encoding.decode_without_bom_handling(bytes).0.into_owned()
}

/// More non-ASCII bytes stand next to another one than alone.
fn looks_cyrillic(bytes: &[u8]) -> bool {
    let high = |i: usize| bytes.get(i).is_some_and(|&b| b >= 0x80);
    let (mut together, mut alone) = (0usize, 0usize);
    for i in (0..bytes.len()).filter(|&i| high(i)) {
        if (i > 0 && high(i - 1)) || high(i + 1) {
            together += 1;
        } else {
            alone += 1;
        }
    }
    together > alone
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_with_or_without_a_bom() {
        assert_eq!(decode("Океан Ельзи".as_bytes()), "Океан Ельзи");
        let mut with_bom = vec![0xEF, 0xBB, 0xBF];
        with_bom.extend_from_slice("TITLE \"Обійми\"".as_bytes());
        assert_eq!(decode(&with_bom), "TITLE \"Обійми\"");
    }

    #[test]
    fn utf16_with_a_bom() {
        let mut bytes = vec![0xFF, 0xFE];
        for unit in "Жовтень".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode(&bytes), "Жовтень");
    }

    #[test]
    fn cyrillic_and_latin_code_pages_are_told_apart() {
        let (cyrillic, _, _) = WINDOWS_1251.encode("PERFORMER \"Океан Ельзи\"");
        assert_eq!(decode(&cyrillic), "PERFORMER \"Океан Ельзи\"");
        let (latin, _, _) = WINDOWS_1252.encode("TITLE \"Café del Mar\"");
        assert_eq!(decode(&latin), "TITLE \"Café del Mar\"");
    }
}
