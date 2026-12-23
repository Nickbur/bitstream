//! What AI agents read about the player on their own (spec 8.1, BS64): the
//! skill the player puts into their folders, and the few lines an MCP client
//! gets when it connects.

/// The skill's description: agents decide by it whether the skill fits the
/// request.
pub const DESCRIPTION: &str = "Controls Bitstream, the music player on this computer: what plays, play, pause, next, volume, finding tracks by genre or by when they last played, playlists, tags and covers, the equalizer. Use it when the user asks about music or the player.";

/// What MCP clients are told when they connect.
pub const ABOUT: &str = "Bitstream is the music player on this computer. The run tool takes a command in the words of its command line; the help tool lists them. The window stays where it is unless the user wants to see something: then add --show, or --slow to show each step. There is no undo: save a playlist with save-list before remove, sort, mix or open-list.";

/// The skill's text after its frontmatter; `{program}` is the full path of
/// `bitstream-do`.
pub const BODY: &str = r#"# Bitstream

Bitstream is the music player on this computer. Control it with its console program:

    "{program}" <command>

In PowerShell a quoted path needs `&` before it: `& "{program}" <command>`.

Run `"{program}" help` once: it lists every command with its options and examples. Every command prints one line of
JSON, `{"done": ...}`, `{"failed": "why"}` or `{"misunderstood": "why"}`, and ends with 0, 1 or 2. A player that isn't
running starts by itself, hidden in the tray, with the user's own playlist.

## Examples

- What plays now: `state`
- Next track, louder: `next`, then `volume +10`
- Something calm: `genres`, then `list --genre ambient --order last-played --count 20`, then `play t123`
- Something not heard in a while: `list --order last-played --count 20`
- Add a folder and play it: `add "D:/Music/Album" --play`
- Fix a track's tags: `tags 12`, then `set-tags 12 --title "..." --year 2003`
- Look a track up online: `find-info 12`, then `set-tags 12 --found c1`
- Equalizer: `preset load Rock`, or `equalizer 60 +3`

## Rules

- The window stays where it is. Bring it up only when the user wants to see something: `show`, or `--show` with a
  command; `--slow` shows each step as it happens.
- There is no undo. Before `remove`, `sort`, `mix` or `open-list` on a playlist the user cares about, save it with
  `save-list <file>`.
- `delete-files` moves files to the Recycle Bin (the Trash on a Mac) without asking: only when the user asked for it.
- Track ids like t12 hold until the player quits; places change when the list changes.
- Adding a folder, `tags` and `find-info` can take minutes. With `--no-wait` the answer is a job number at once, and
  `job <number>` tells how it went.
- For chats without a terminal the same commands come as MCP: `"{program}" mcp`.
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_users_are_told_how_to_call_the_program() {
        assert!(BODY.contains("`& \"{program}\" <command>`"));
    }
}
