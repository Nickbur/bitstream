//! The words of a command line, taken apart: options with their values, and
//! the rest; and the small things written in one word: a track, a time, a
//! percentage, a level in dB.

use crate::{Seek, Track, Volume, Which};

/// What was given to a command.
#[derive(Debug, Default)]
pub struct Given<'a> {
    /// The words that belong to no option.
    pub plain: Vec<&'a str>,
    flags: Vec<&'a str>,
    values: Vec<(&'a str, &'a str)>,
}

impl<'a> Given<'a> {
    /// Take `words` apart for a command with these options: `flags` stand
    /// alone, `values` take the next word, whatever it is. None for an
    /// option the command hasn't, one given twice, or a value left out.
    pub fn read(words: &[&'a str], flags: &[&str], values: &[&str]) -> Option<Given<'a>> {
        let mut given = Given::default();
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            let Some(name) = word.strip_prefix("--") else {
                given.plain.push(word);
                continue;
            };
            if given.has(name) || given.value(name).is_some() {
                return None;
            }
            if flags.contains(&name) {
                given.flags.push(name);
            } else if values.contains(&name) {
                given.values.push((name, words.next()?));
            } else {
                return None;
            }
        }
        Some(given)
    }

    pub fn has(&self, flag: &str) -> bool {
        self.flags.contains(&flag)
    }

    pub fn value(&self, name: &str) -> Option<&'a str> {
        self.values
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, value)| *value)
    }

    /// The value read by `read`: an inner none when it isn't given, an outer
    /// one when it makes no sense.
    pub fn read_value<T>(
        &self,
        name: &str,
        read: impl FnOnce(&'a str) -> Option<T>,
    ) -> Option<Option<T>> {
        match self.value(name) {
            None => Some(None),
            Some(value) => read(value).map(Some),
        }
    }
}

pub fn on_off(word: &str) -> Option<bool> {
    match word {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// "current", "257" or "t12".
pub fn track(word: &str) -> Option<Track> {
    if word == "current" {
        return Some(Track::Current);
    }
    if let Some(id) = word.strip_prefix('t') {
        return number(id).map(Track::Id);
    }
    number(word).filter(|place| *place > 0).map(Track::Place)
}

/// One track, "10-20", "selected" or "all"; several with commas between.
/// None for no words at all.
pub fn tracks(words: &[&str]) -> Option<Vec<Which>> {
    let named: Option<Vec<Which>> = words
        .iter()
        .flat_map(|word| word.split(','))
        .map(|word| match word {
            "selected" => Some(Which::Selected),
            "all" => Some(Which::All),
            _ => match word.split_once('-') {
                Some((from, to)) => {
                    let (from, to): (usize, usize) = (number(from)?, number(to)?);
                    (0 < from && from <= to).then_some(Which::Places(from, to))
                }
                None => track(word).map(Which::One),
            },
        })
        .collect();
    named.filter(|named| !named.is_empty())
}

pub fn seek(word: &str) -> Option<Seek> {
    if let Some(ahead) = word.strip_prefix('+') {
        return time(ahead).map(Seek::By);
    }
    if let Some(back) = word.strip_prefix('-') {
        return time(back).map(|secs| Seek::By(-secs));
    }
    time(word).map(Seek::To)
}

/// "83", "1:23" or "1:02:03" in seconds.
fn time(word: &str) -> Option<f64> {
    let mut parts = word.split(':');
    let mut secs = f64::from(number::<u32>(parts.next()?)?);
    for (at, part) in parts.enumerate() {
        let part: u32 = number(part)?;
        if at > 1 || part > 59 {
            return None;
        }
        secs = secs * 60. + f64::from(part);
    }
    Some(secs)
}

pub fn volume(word: &str) -> Option<Volume> {
    if let Some(louder) = word.strip_prefix('+') {
        return percent(louder).map(|step| Volume::By(step.into()));
    }
    if let Some(quieter) = word.strip_prefix('-') {
        return percent(quieter).map(|step| Volume::By(-i16::from(step)));
    }
    percent(word).map(Volume::To)
}

/// "35" or "35%".
pub fn percent(word: &str) -> Option<u8> {
    number(word.strip_suffix('%').unwrap_or(word)).filter(|percent| *percent <= 100)
}

/// A level the equalizer has: "-3", "+4.5".
pub fn decibels(word: &str) -> Option<f32> {
    word.parse()
        .ok()
        .filter(|level: &f32| (-12. ..=12.).contains(level))
}

/// Digits only: `parse` alone takes "+5" too.
pub fn number<T: std::str::FromStr>(word: &str) -> Option<T> {
    if word.is_empty() || !word.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    word.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_told_from_the_words_around_them() {
        let words = ["12", "--title", "--Gloria--", "--replace", "t7"];
        let given = Given::read(&words, &["replace"], &["title", "album"]).expect("it reads");
        assert_eq!(given.plain, ["12", "t7"]);
        assert!(given.has("replace") && !given.has("title"));
        assert_eq!(given.value("title"), Some("--Gloria--"));
        assert_eq!(given.value("album"), None);
        for wrong in [
            &["--dance"][..],
            &["--title"],
            &["--replace", "--replace"],
            &["--title", "a", "--title", "b"],
        ] {
            assert!(
                Given::read(wrong, &["replace"], &["title"]).is_none(),
                "{wrong:?}"
            );
        }
    }

    #[test]
    fn a_value_left_out_is_not_one_that_makes_no_sense() {
        let words = ["--from", "ten"];
        let given = Given::read(&words, &[], &["from", "count"]).expect("it reads");
        assert_eq!(given.read_value("count", number::<usize>), Some(None));
        assert_eq!(given.read_value("from", number::<usize>), None);
    }

    #[test]
    fn tracks_are_named_one_by_one_in_ranges_or_all_together() {
        assert_eq!(
            tracks(&["1,3", "10-20", "t7", "current"]),
            Some(vec![
                Which::One(Track::Place(1)),
                Which::One(Track::Place(3)),
                Which::Places(10, 20),
                Which::One(Track::Id(7)),
                Which::One(Track::Current),
            ])
        );
        assert_eq!(
            tracks(&["selected", "all"]),
            Some(vec![Which::Selected, Which::All])
        );
        for wrong in ["", "0", "20-10", "0-3", "1,", "Metric", "-5", "t"] {
            assert_eq!(tracks(&[wrong]), None, "{wrong}");
        }
        assert_eq!(tracks(&[]), None);
    }

    #[test]
    fn a_level_stays_within_the_equalizers_twelve_decibels() {
        assert_eq!(decibels("+4.5"), Some(4.5));
        assert_eq!(decibels("-12"), Some(-12.));
        for wrong in ["12.5", "loud", "", "NaN", "inf"] {
            assert_eq!(decibels(wrong), None, "{wrong}");
        }
    }
}
