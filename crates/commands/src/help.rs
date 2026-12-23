//! What the help says about each command.

use outside::Topic;

const fn topic(
    command: &'static str,
    usage: &'static str,
    does: &'static str,
    examples: &'static [&'static str],
) -> Topic {
    Topic {
        command,
        usage,
        does,
        examples,
    }
}

/// How `<tracks>` is written, for every command that takes it.
pub const NAMING: &str = "<tracks> are places (257), ranges (10-20), ids from an answer (t12), \"current\", \"selected\" or \"all\", with spaces or commas between. Ids hold until the player quits.";

pub const TOPICS: [Topic; 37] = [
    topic(
        "state",
        "state",
        "Tells what plays and the time in it, volume, balance, shuffle, repeat, equalizer, output device, how many tracks are listed, and whether the window shows. Doesn't start the player.",
        &["state"],
    ),
    topic(
        "play",
        "play [current | <place> | <id>]",
        "Goes on with a paused track, or starts the current one. With a track, plays that one from its start: \"current\", its place in the playlist, or the id from an answer (t12).",
        &["play", "play 257", "play t12", "play current"],
    ),
    topic(
        "pause",
        "pause",
        "Pauses the track. \"play\" goes on.",
        &["pause"],
    ),
    topic(
        "stop",
        "stop",
        "Stops the track. \"play\" starts it from the beginning.",
        &["stop"],
    ),
    topic(
        "next",
        "next",
        "Plays the next track, from the queue or as shuffle says; the first one after the last.",
        &["next"],
    ),
    topic(
        "previous",
        "previous",
        "Plays the track before this one; with shuffle on, the one that played before.",
        &["previous"],
    ),
    topic(
        "seek",
        "seek <time> | +<seconds> | -<seconds>",
        "Goes to a time in the track, or by seconds from where it is.",
        &["seek 1:23", "seek 1:02:03", "seek +30", "seek -5"],
    ),
    topic(
        "volume",
        "volume <0 to 100> | +<step> | -<step>",
        "Sets the player's own volume in percent, or changes it by a step. The computer's volume stays.",
        &["volume 35", "volume +10", "volume -10"],
    ),
    topic(
        "balance",
        "balance center | left <1 to 100> | right <1 to 100>",
        "Moves the sound to one side, in percent. Less than 8 counts as the center.",
        &["balance center", "balance left 20"],
    ),
    topic(
        "shuffle",
        "shuffle on | off",
        "Turns shuffle on or off.",
        &["shuffle on", "shuffle off"],
    ),
    topic(
        "repeat",
        "repeat off | all | one",
        "Repeats nothing, the whole playlist or one track.",
        &["repeat all", "repeat one", "repeat off"],
    ),
    topic(
        "list",
        "list [--search <words>] [--genre <words>] [--selected] [--queue] [--order list | last-played | plays] [--from <n>] [--count <n>]",
        "Tells the tracks of the playlist: id, place, tags, length, file, queue number, how many times it played and when it last did (UTC). 100 at a time unless --count says otherwise. --search looks in the name and the file name. --order last-played begins with what never played, then with what played longest ago; --order plays with what played least. An old track without plays may have been heard before the player began to count.",
        &[
            "list --count 20",
            "list --search \"okean elzy\"",
            "list --genre jazz --order last-played --count 10",
            "list --from 101",
        ],
    ),
    topic(
        "genres",
        "genres",
        "Tells the genres in the playlist and how many tracks have each: a short way to choose before \"list --genre\".",
        &["genres"],
    ),
    topic(
        "add",
        "add <files, folders or addresses> [--before <track>] [--play]",
        "Adds to the end of the playlist, or before a track. With --play the first of them plays. What the playlist has already is not added twice. An address is internet radio.",
        &[
            "add D:/Music/Gloria",
            "add D:/Music/Obijmy.mp3 --play",
            "add http://radio.example.com/live --before 1",
        ],
    ),
    topic(
        "remove",
        "remove <tracks> | --all-but <tracks> | --missing",
        "Takes tracks out of the playlist; the files stay on the disk. --missing takes those whose file is gone. There is no undo: save the playlist with \"save-list\" before removing many.",
        &[
            "remove 12",
            "remove 10-20,35",
            "remove --missing",
            "remove --all-but selected",
        ],
    ),
    topic(
        "move",
        "move <tracks> [--before <track>]",
        "Moves tracks before another one, or to the end.",
        &["move 12", "move selected --before 1"],
    ),
    topic(
        "sort",
        "sort title | file-name | path",
        "Sorts the whole playlist. There is no undo: save it with \"save-list\" first.",
        &["sort title", "sort path"],
    ),
    topic(
        "mix",
        "mix",
        "Puts the whole playlist in a random order. There is no undo: save it with \"save-list\" first. To play in a random order without changing the list, use \"shuffle on\".",
        &["mix"],
    ),
    topic(
        "reverse",
        "reverse",
        "Turns the playlist's order around.",
        &["reverse"],
    ),
    topic(
        "select",
        "select <tracks> | none | invert",
        "Selects these tracks and no others.",
        &["select 10-20", "select all", "select none", "select invert"],
    ),
    topic(
        "queue",
        "queue <tracks> [--off]",
        "Puts tracks into the queue, which plays before everything else, or takes them out.",
        &["queue 12 40 7", "queue all --off"],
    ),
    topic(
        "open-list",
        "open-list <file>",
        "Opens an M3U, M3U8 or PLS playlist in place of the current one. There is no undo: save the current one with \"save-list\" first.",
        &["open-list D:/Music/Evening.m3u8"],
    ),
    topic(
        "save-list",
        "save-list <file>",
        "Saves the playlist as M3U8, M3U or PLS, by the file's ending. A file that is there already goes to the Recycle Bin.",
        &["save-list D:/Music/Evening.m3u8"],
    ),
    topic(
        "delete-files",
        "delete-files <tracks>",
        "Moves the files of these tracks to the Recycle Bin, without a question, and takes them out of the playlist. CUE tracks and stations are left alone; a file that can't go to the Recycle Bin stays.",
        &["delete-files 12", "delete-files selected"],
    ),
    topic(
        "reveal",
        "reveal <tracks>",
        "Opens the tracks' folders in Explorer or Finder with the files selected.",
        &["reveal current"],
    ),
    topic(
        "tags",
        "tags <tracks> [--cover <file>]",
        "Tells everything the files say: all tags, lyrics, format, bitrate, size, ReplayGain, whether there is a cover. --cover puts the first track's cover into a file, to look at it.",
        &[
            "tags current",
            "tags 10-20",
            "tags current --cover D:/cover.jpg",
        ],
    ),
    topic(
        "set-tags",
        "set-tags <tracks> [--title <text>] [--artist ...] [--album ...] [--album-artist ...] [--track ...] [--disc ...] [--year ...] [--genre ...] [--bpm ...] [--comment ...] [--composer ...] [--publisher ...] [--lyrics ...] [--cover <file> | none] [--found <candidate>] [--replace]",
        "Writes tags into the files; an empty text clears a tag. --found writes a candidate of \"find-info\": it fills the empty tags and adds a cover where there is none, and with --replace takes the place of the others too. The answer has the values from before. A file that is playing is written when it ends.",
        &[
            "set-tags 12 --title \"Obijmy\" --year 2003",
            "set-tags 10-20 --genre Rock",
            "set-tags current --cover D:/cover.jpg",
            "set-tags 12 --found c3 --replace",
        ],
    ),
    topic(
        "find-info",
        "find-info <tracks>",
        "Looks tracks up online, by their sound (AcoustID) and by name (MusicBrainz), and tells the candidates; \"sure\" marks the ones to trust. Writes nothing: \"set-tags --found\" does. About a second a track.",
        &["find-info current", "find-info 10-20"],
    ),
    topic(
        "equalizer",
        "equalizer [on | off | auto on | auto off | preamp <dB> | bands <10 levels> | <band> <dB>]",
        "Tells or sets the equalizer. Levels go from -12 to +12 dB. The bands are 60, 170, 310, 600, 1k, 3k, 6k, 12k, 14k and 16k Hz. With auto on, the preset chosen while a track plays comes back with that track.",
        &[
            "equalizer",
            "equalizer off",
            "equalizer 60 -4.5",
            "equalizer preamp -3",
            "equalizer bands 6 5 3 1 0 0 0 0 0 0",
        ],
    ),
    topic(
        "preset",
        "preset list | load <name> | save <name> | rename <name> --to <name> | delete <name> | reset",
        "The equalizer's presets: the built-in ones and the user's own. \"save\" keeps the curve as it is now; \"reset\" makes it flat.",
        &[
            "preset list",
            "preset load Rock",
            "preset save \"Late night\"",
            "preset rename \"Late night\" --to Night",
            "preset delete Night",
            "preset reset",
        ],
    ),
    topic(
        "settings",
        "settings",
        "Tells every setting, its value and what it can be.",
        &["settings"],
    ),
    topic(
        "set",
        "set <setting> <value>",
        "Changes a setting; \"settings\" lists them.",
        &[
            "set default-player",
            "set replay-gain album",
            "set visualization oscilloscope",
            "set hotkey-next Ctrl+Alt+N",
        ],
    ),
    topic(
        "show",
        "show [playlist | equalizer | settings | info <tracks> | search <words>]",
        "Brings the player's window to the front, with a part of it open. Use it when the user asks to see something: nothing else brings the window up.",
        &[
            "show",
            "show equalizer",
            "show info current",
            "show search metric",
        ],
    ),
    topic(
        "hide",
        "hide [playlist | equalizer]",
        "Hides the window to the tray, the music plays on; or closes a part of it.",
        &["hide", "hide equalizer"],
    ),
    topic(
        "minimize",
        "minimize",
        "Minimizes the window.",
        &["minimize"],
    ),
    topic(
        "quit",
        "quit",
        "Quits the player. Refused while File info holds changes that aren't saved.",
        &["quit"],
    ),
    topic(
        "update",
        "update check | install",
        "Asks GitHub for a newer version, or installs it: the player quits and starts again.",
        &["update check"],
    ),
];
