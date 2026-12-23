//! From the words of the command line to a command.

use crate::help::{NAMING, TOPICS};
use crate::words::{self, Given};
use crate::{
    APP, BANDS, Command, Cover, Curve, Listing, Order, Part, Preset, Removal, Repeat, SETTINGS,
    Section, Selection, SortBy, TAGS, TagChange, Update,
};
use outside::{Request, help};
use serde_json::json;
use std::path::{Path, PathBuf};

/// How many tracks "list" tells when it isn't said.
const LISTED: usize = 100;

/// What the words ask for, or what is wrong with them.
pub fn read(words: &[String]) -> Result<Request<Command>, String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let topic = |name: &str| help::topic(&TOPICS, name).ok_or_else(|| help::unknown(&TOPICS, name));
    let command = match words[..] {
        [] | ["help" | "--help" | "-h"] => {
            let mut all = help::all(&APP, &TOPICS);
            all["tracks"] = NAMING.into();
            return Ok(Request::Known(all));
        }
        ["help", name] => {
            let mut about = json!(topic(name)?);
            if topic(name)?.usage.contains("<tracks>") {
                about["tracks"] = NAMING.into();
            }
            return Ok(Request::Known(about));
        }
        [name, ref rest @ ..] => {
            let topic = topic(name)?;
            command(name, rest).ok_or_else(|| {
                format!(
                    "Usage: {}. Example: {}.",
                    topic.usage,
                    topic.examples[topic.examples.len() - 1]
                )
            })?
        }
    };
    Ok(Request::Command {
        start: command.starts(),
        long: command.is_long(),
        command,
    })
}

/// None when the words after the name make no sense for it.
fn command(name: &str, rest: &[&str]) -> Option<Command> {
    Some(match (name, rest) {
        ("state", []) => Command::State,
        ("play", []) => Command::Play(None),
        ("play", [track]) => Command::Play(Some(words::track(track)?)),
        ("pause", []) => Command::Pause,
        ("stop", []) => Command::Stop,
        ("next", []) => Command::Next,
        ("previous", []) => Command::Previous,
        ("seek", [to]) => Command::Seek(words::seek(to)?),
        ("volume", [to]) => Command::Volume(words::volume(to)?),
        ("balance", ["center"]) => Command::Balance(0.),
        ("balance", ["left", percent]) => Command::Balance(-side(percent)?),
        ("balance", ["right", percent]) => Command::Balance(side(percent)?),
        ("shuffle", [on]) => Command::Shuffle(words::on_off(on)?),
        ("repeat", ["off"]) => Command::Repeat(Repeat::Off),
        ("repeat", ["all"]) => Command::Repeat(Repeat::All),
        ("repeat", ["one"]) => Command::Repeat(Repeat::One),
        ("list", rest) => Command::List(listing(rest)?),
        ("genres", []) => Command::Genres,
        ("add", rest) => add(rest)?,
        ("remove", ["--missing"]) => Command::Remove(Removal::Missing),
        ("remove", ["--all-but", tracks @ ..]) => {
            Command::Remove(Removal::AllBut(words::tracks(tracks)?))
        }
        ("remove", tracks) => Command::Remove(Removal::Tracks(words::tracks(tracks)?)),
        ("move", rest) => {
            let given = Given::read(rest, &[], &["before"])?;
            Command::Move {
                tracks: words::tracks(&given.plain)?,
                before: given.read_value("before", words::track)?,
            }
        }
        ("sort", ["title"]) => Command::Sort(SortBy::Title),
        ("sort", ["file-name"]) => Command::Sort(SortBy::FileName),
        ("sort", ["path"]) => Command::Sort(SortBy::Path),
        ("mix", []) => Command::Mix,
        ("reverse", []) => Command::Reverse,
        ("select", ["none"]) => Command::Select(Selection::None),
        ("select", ["invert"]) => Command::Select(Selection::Invert),
        ("select", tracks) => Command::Select(Selection::Tracks(words::tracks(tracks)?)),
        ("queue", rest) => {
            let given = Given::read(rest, &["off"], &[])?;
            Command::Queue {
                tracks: words::tracks(&given.plain)?,
                on: !given.has("off"),
            }
        }
        ("open-list", [file]) => Command::OpenList(full(file)?),
        ("save-list", [file]) => Command::SaveList(full(file)?),
        ("delete-files", tracks) => Command::DeleteFiles(words::tracks(tracks)?),
        ("reveal", tracks) => Command::Reveal(words::tracks(tracks)?),
        ("tags", rest) => {
            let given = Given::read(rest, &[], &["cover"])?;
            Command::Tags {
                tracks: words::tracks(&given.plain)?,
                cover: given.read_value("cover", full)?,
            }
        }
        ("set-tags", rest) => Command::SetTags(tag_change(rest)?),
        ("find-info", tracks) => Command::FindInfo(words::tracks(tracks)?),
        ("equalizer", []) => Command::Equalizer(None),
        ("equalizer", rest) => Command::Equalizer(Some(curve(rest)?)),
        ("preset", rest) => Command::Preset(preset(rest)?),
        ("settings", []) => Command::Settings,
        ("set", ["default-player"]) => Command::Set {
            name: "default-player".into(),
            value: String::new(),
        },
        ("set", [name, value @ ..]) if !value.is_empty() => Command::Set {
            name: SETTINGS
                .iter()
                .find(|(known, _)| known == name)?
                .0
                .to_string(),
            value: value.join(" "),
        },
        ("show", []) => Command::Show(None),
        ("show", ["playlist"]) => Command::Show(Some(Part::Playlist)),
        ("show", ["equalizer"]) => Command::Show(Some(Part::Equalizer)),
        ("show", ["settings"]) => Command::Show(Some(Part::Settings)),
        ("show", ["info", tracks @ ..]) => Command::Show(Some(Part::Info(words::tracks(tracks)?))),
        ("show", ["search", words @ ..]) if !words.is_empty() => {
            Command::Show(Some(Part::Search(words.join(" "))))
        }
        ("hide", []) => Command::Hide(None),
        ("hide", ["playlist"]) => Command::Hide(Some(Section::Playlist)),
        ("hide", ["equalizer"]) => Command::Hide(Some(Section::Equalizer)),
        ("minimize", []) => Command::Minimize,
        ("quit", []) => Command::Quit,
        ("update", ["check"]) => Command::Update(Update::Check),
        ("update", ["install"]) => Command::Update(Update::Install),
        _ => return None,
    })
}

fn listing(rest: &[&str]) -> Option<Listing> {
    let given = Given::read(
        rest,
        &["selected", "queue"],
        &["search", "genre", "order", "from", "count"],
    )?;
    if !given.plain.is_empty() {
        return None;
    }
    let order = |word: &str| match word {
        "list" => Some(Order::List),
        "last-played" => Some(Order::LastPlayed),
        "plays" => Some(Order::Plays),
        _ => None,
    };
    let positive = |word: &str| words::number(word).filter(|n: &usize| *n > 0);
    Some(Listing {
        search: given.value("search").map(str::to_string),
        genre: given.value("genre").map(str::to_string),
        selected: given.has("selected"),
        queued: given.has("queue"),
        order: given.read_value("order", order)?.unwrap_or_default(),
        from: given.read_value("from", positive)?.unwrap_or(1),
        count: given.read_value("count", positive)?.unwrap_or(LISTED),
    })
}

fn add(rest: &[&str]) -> Option<Command> {
    let given = Given::read(rest, &["play"], &["before"])?;
    let what: Option<Vec<String>> = given
        .plain
        .iter()
        .map(|word| {
            if word.contains("://") {
                Some(word.to_string())
            } else {
                full(word).map(|path| path.to_string_lossy().into_owned())
            }
        })
        .collect();
    Some(Command::Add {
        what: what.filter(|what| !what.is_empty())?,
        before: given.read_value("before", words::track)?,
        play: given.has("play"),
    })
}

fn tag_change(rest: &[&str]) -> Option<TagChange> {
    let mut values = TAGS.to_vec();
    values.extend(["cover", "found"]);
    let given = Given::read(rest, &["replace"], &values)?;
    let tags: Vec<(String, String)> = TAGS
        .iter()
        .filter_map(|tag| Some((tag.to_string(), given.value(tag)?.to_string())))
        .collect();
    let cover = given.read_value("cover", |word| {
        if word == "none" {
            Some(Cover::Remove)
        } else {
            full(word).map(Cover::From)
        }
    })?;
    let found = given.read_value("found", |word| {
        words::number(word.strip_prefix('c')?).filter(|number| *number > 0)
    })?;
    // Nothing to write, or a "replace" with nothing found to replace by.
    if (tags.is_empty() && cover.is_none() && found.is_none())
        || (given.has("replace") && found.is_none())
    {
        return None;
    }
    Some(TagChange {
        tracks: words::tracks(&given.plain)?,
        tags,
        cover,
        found,
        replace: given.has("replace"),
    })
}

fn curve(rest: &[&str]) -> Option<Curve> {
    Some(match rest {
        ["auto", on] => Curve::Auto(words::on_off(on)?),
        ["preamp", level] => Curve::Preamp(words::decibels(level)?),
        ["bands", levels @ ..] => {
            let levels: Option<Vec<f32>> = levels.iter().map(|l| words::decibels(l)).collect();
            Curve::Bands(levels?.try_into().ok()?)
        }
        [on] => Curve::On(words::on_off(on)?),
        [band, level] => Curve::Band(
            BANDS.iter().position(|known| known == band)?,
            words::decibels(level)?,
        ),
        _ => return None,
    })
}

fn preset(rest: &[&str]) -> Option<Preset> {
    let name = |words: &[&str]| Some(words.join(" ")).filter(|name| !name.is_empty());
    Some(match rest {
        [] | ["list"] => Preset::List,
        ["load", rest @ ..] => Preset::Load(name(rest)?),
        ["save", rest @ ..] => Preset::Save(name(rest)?),
        ["delete", rest @ ..] => Preset::Delete(name(rest)?),
        ["rename", rest @ ..] => {
            let given = Given::read(rest, &[], &["to"])?;
            Preset::Rename {
                old: name(&given.plain)?,
                new: given.value("to")?.to_string(),
            }
        }
        ["reset"] => Preset::Reset,
        _ => return None,
    })
}

/// How far to one side, from 0 to 1.
fn side(word: &str) -> Option<f32> {
    words::percent(word)
        .filter(|percent| *percent > 0)
        .map(|percent| f32::from(percent) / 100.)
}

/// The full path: the player's current folder is not the caller's.
fn full(word: &str) -> Option<PathBuf> {
    std::path::absolute(Path::new(word)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Seek, Track, Volume, Which};

    /// The words of a line as a shell takes them apart, with double quotes.
    fn words(line: &str) -> Vec<String> {
        let mut words = Vec::new();
        for (at, part) in line.split('"').enumerate() {
            if at % 2 == 1 {
                words.push(part.to_string());
            } else {
                words.extend(part.split_whitespace().map(str::to_string));
            }
        }
        words
    }

    fn told(line: &str) -> Command {
        match read(&words(line)) {
            Ok(Request::Command { command, .. }) => command,
            Ok(Request::Known(help)) => panic!("{line}: only help: {help}"),
            Err(reason) => panic!("{line}: {reason}"),
        }
    }

    fn refused(line: &str) -> String {
        match read(&words(line)) {
            Err(reason) => reason,
            Ok(_) => panic!("{line}: not refused"),
        }
    }

    fn one(track: Track) -> Vec<Which> {
        vec![Which::One(track)]
    }

    #[test]
    fn every_example_of_the_help_is_a_command_of_its_topic() {
        for topic in TOPICS {
            assert!(!topic.examples.is_empty(), "{}", topic.command);
            for example in topic.examples {
                assert!(example.starts_with(topic.command), "{example}");
                assert!(read(&words(example)).is_ok(), "{example}");
            }
        }
    }

    #[test]
    fn a_command_reaches_the_player_as_it_was_written() {
        for topic in TOPICS {
            for example in topic.examples {
                if let Ok(Request::Command { command, .. }) = read(&words(example)) {
                    let sent = serde_json::to_string(&command).expect("plain data");
                    let taken: Command = serde_json::from_str(&sent).expect("the same data");
                    assert_eq!(taken, command, "{sent}");
                }
            }
        }
    }

    #[test]
    fn a_track_is_named_by_its_place_its_id_or_as_the_current_one() {
        assert_eq!(told("play"), Command::Play(None));
        assert_eq!(told("play 257"), Command::Play(Some(Track::Place(257))));
        assert_eq!(told("play t12"), Command::Play(Some(Track::Id(12))));
        assert_eq!(told("play current"), Command::Play(Some(Track::Current)));
        for wrong in ["play 0", "play -1", "play t", "play Metric", "play 1 2"] {
            assert!(refused(wrong).starts_with("Usage: play "), "{wrong}");
        }
    }

    #[test]
    fn a_seek_goes_to_a_time_or_by_seconds() {
        assert_eq!(told("seek 83"), Command::Seek(Seek::To(83.)));
        assert_eq!(told("seek 1:23"), Command::Seek(Seek::To(83.)));
        assert_eq!(told("seek 90:00"), Command::Seek(Seek::To(5400.)));
        assert_eq!(told("seek 1:02:03"), Command::Seek(Seek::To(3723.)));
        assert_eq!(told("seek +30"), Command::Seek(Seek::By(30.)));
        assert_eq!(told("seek -1:00"), Command::Seek(Seek::By(-60.)));
        for wrong in ["seek", "seek 1:75", "seek 1:2:3:4", "seek :", "seek ++5"] {
            assert!(refused(wrong).starts_with("Usage: seek "), "{wrong}");
        }
    }

    #[test]
    fn volume_and_balance_take_percent() {
        assert_eq!(told("volume 35"), Command::Volume(Volume::To(35)));
        assert_eq!(told("volume 100%"), Command::Volume(Volume::To(100)));
        assert_eq!(told("volume +10"), Command::Volume(Volume::By(10)));
        assert_eq!(told("volume -10%"), Command::Volume(Volume::By(-10)));
        assert_eq!(told("balance left 20"), Command::Balance(-0.2));
        assert_eq!(told("balance right 100%"), Command::Balance(1.));
        assert_eq!(told("balance center"), Command::Balance(0.));
        for wrong in ["volume 101", "volume loud", "volume", "volume 999"] {
            assert!(refused(wrong).starts_with("Usage: volume "), "{wrong}");
        }
        for wrong in ["balance left", "balance left 0", "balance up 5"] {
            assert!(refused(wrong).starts_with("Usage: balance "), "{wrong}");
        }
    }

    #[test]
    fn switches_take_their_own_words_only() {
        assert_eq!(told("shuffle on"), Command::Shuffle(true));
        assert_eq!(told("repeat one"), Command::Repeat(Repeat::One));
        assert_eq!(
            refused("shuffle maybe"),
            "Usage: shuffle on | off. Example: shuffle off."
        );
        assert!(refused("next now").starts_with("Usage: next."));
    }

    #[test]
    fn a_listing_is_narrowed_ordered_and_told_in_parts() {
        let Command::List(plain) = told("list") else {
            panic!("a listing");
        };
        assert_eq!((plain.from, plain.count), (1, LISTED));
        assert_eq!(plain.order, Order::List);
        let line = "list --search \"okean elzy\" --genre rock --selected --queue --order last-played --from 101 --count 20";
        assert_eq!(
            told(line),
            Command::List(Listing {
                search: Some("okean elzy".into()),
                genre: Some("rock".into()),
                selected: true,
                queued: true,
                order: Order::LastPlayed,
                from: 101,
                count: 20,
            })
        );
        for wrong in [
            "list all",
            "list --count 0",
            "list --order loud",
            "list --from",
        ] {
            assert!(refused(wrong).starts_with("Usage: list "), "{wrong}");
        }
    }

    #[test]
    fn what_is_added_has_full_paths_and_addresses_as_they_are() {
        let Command::Add { what, before, play } =
            told("add Gloria http://radio.example.com/live --before 3 --play")
        else {
            panic!("an add");
        };
        assert!(Path::new(&what[0]).is_absolute(), "{}", what[0]);
        assert!(what[0].ends_with("Gloria"));
        assert_eq!(what[1], "http://radio.example.com/live");
        assert_eq!(before, Some(Track::Place(3)));
        assert!(play);
        for wrong in ["add", "add --play", "add a --before Metric"] {
            assert!(refused(wrong).starts_with("Usage: add "), "{wrong}");
        }
    }

    #[test]
    fn tracks_leave_move_and_queue() {
        assert_eq!(
            told("remove 10-20 t3"),
            Command::Remove(Removal::Tracks(vec![
                Which::Places(10, 20),
                Which::One(Track::Id(3))
            ]))
        );
        assert_eq!(
            told("remove --all-but selected"),
            Command::Remove(Removal::AllBut(vec![Which::Selected]))
        );
        assert_eq!(told("remove --missing"), Command::Remove(Removal::Missing));
        assert_eq!(
            told("move 5 --before 1"),
            Command::Move {
                tracks: one(Track::Place(5)),
                before: Some(Track::Place(1)),
            }
        );
        assert_eq!(
            told("queue 5 --off"),
            Command::Queue {
                tracks: one(Track::Place(5)),
                on: false,
            }
        );
        for wrong in [
            "remove",
            "move --before 1",
            "queue",
            "delete-files",
            "reveal",
        ] {
            assert!(refused(wrong).starts_with("Usage: "), "{wrong}");
        }
    }

    #[test]
    fn tags_are_named_by_their_options() {
        let Command::SetTags(change) = told(
            "set-tags 1-3 --album-artist \"\" --title Obijmy --cover none --found c12 --replace",
        ) else {
            panic!("a tag change");
        };
        assert_eq!(change.tracks, vec![Which::Places(1, 3)]);
        assert_eq!(
            change.tags,
            [
                ("title".to_string(), "Obijmy".to_string()),
                ("album-artist".to_string(), String::new())
            ]
        );
        assert_eq!(change.cover, Some(Cover::Remove));
        assert_eq!((change.found, change.replace), (Some(12), true));
        for wrong in [
            "set-tags 1",
            "set-tags --title a",
            "set-tags 1 --found 12",
            "set-tags 1 --title a --replace",
            "set-tags 1 --mood calm",
        ] {
            assert!(refused(wrong).starts_with("Usage: set-tags "), "{wrong}");
        }
    }

    #[test]
    fn the_equalizer_takes_one_band_or_all_and_presets_have_names_of_several_words() {
        assert_eq!(told("equalizer"), Command::Equalizer(None));
        assert_eq!(
            told("equalizer 16k +4.5"),
            Command::Equalizer(Some(Curve::Band(9, 4.5)))
        );
        assert_eq!(
            told("equalizer bands 1 2 3 4 5 6 7 8 9 10"),
            Command::Equalizer(Some(Curve::Bands([
                1., 2., 3., 4., 5., 6., 7., 8., 9., 10.
            ])))
        );
        assert_eq!(
            told("equalizer auto on"),
            Command::Equalizer(Some(Curve::Auto(true)))
        );
        for wrong in [
            "equalizer 61 3",
            "equalizer 60 13",
            "equalizer bands 1 2",
            "equalizer a b c",
        ] {
            assert!(refused(wrong).starts_with("Usage: equalizer "), "{wrong}");
        }
        assert_eq!(told("preset"), Command::Preset(Preset::List));
        assert_eq!(
            told("preset load Laptop speakers"),
            Command::Preset(Preset::Load("Laptop speakers".into()))
        );
        assert_eq!(
            told("preset rename Late night --to Night"),
            Command::Preset(Preset::Rename {
                old: "Late night".into(),
                new: "Night".into()
            })
        );
        for wrong in ["preset load", "preset rename Night", "preset dance"] {
            assert!(refused(wrong).starts_with("Usage: preset "), "{wrong}");
        }
    }

    #[test]
    fn a_setting_has_a_known_name_and_a_value() {
        assert_eq!(
            told("set output-device Realtek Digital Output"),
            Command::Set {
                name: "output-device".into(),
                value: "Realtek Digital Output".into()
            }
        );
        for wrong in ["set", "set scale", "set mood calm"] {
            assert!(refused(wrong).starts_with("Usage: set "), "{wrong}");
        }
        assert_eq!(
            told("show search metric gold"),
            Command::Show(Some(Part::Search("metric gold".into())))
        );
        assert!(refused("show search").starts_with("Usage: show "));
    }

    #[test]
    fn an_unknown_command_is_answered_with_the_known_ones() {
        for line in ["dance", "help dance"] {
            let reason = refused(line);
            assert!(reason.starts_with("There is no command \"dance\"."));
            assert!(reason.contains("next, previous, seek"), "{reason}");
        }
    }

    #[test]
    fn help_comes_whole_or_about_one_command() {
        for line in ["", "help", "--help", "-h"] {
            let Ok(Request::Known(help)) = read(&words(line)) else {
                panic!("{line}: no help");
            };
            let commands = help["commands"].as_array().map(Vec::len);
            assert_eq!(commands, Some(TOPICS.len() + 3));
            assert_eq!(help["tracks"], NAMING);
        }
        let about = |line: &str| match read(&words(line)) {
            Ok(Request::Known(about)) => about,
            _ => panic!("{line}: no help"),
        };
        assert_eq!(about("help seek")["command"], "seek");
        assert!(about("help seek").get("tracks").is_none());
        assert_eq!(about("help remove")["tracks"], NAMING);
        assert_eq!(about("help job")["usage"], "job <number>");
    }

    #[test]
    fn a_look_at_the_state_and_quit_dont_start_the_player_and_files_take_a_while() {
        let kind = |line: &str| match read(&words(line)) {
            Ok(Request::Command { start, long, .. }) => (start, long),
            _ => panic!("{line}: no command"),
        };
        assert_eq!(kind("state"), (false, false));
        assert_eq!(kind("quit"), (false, false));
        assert_eq!(kind("play"), (true, false));
        assert_eq!(kind("find-info all"), (true, true));
        assert_eq!(kind("add D:/Music"), (true, true));
    }
}
