//! The skill: a short guide to the app that AI agents read on their own
//! (ai-control.md §5). It goes into `~/.agents/skills/<program>`, the shared
//! folder of the Agent Skills standard, and into `~/.claude/skills/<program>`
//! for Claude Code, which reads only its own folder, when that folder is
//! there. Each is a plain copy, kept in step by the app.
//!
//! A folder of that name that the app didn't write is left alone: it is the
//! user's own skill.

use crate::App;
use std::io;
use std::path::{Path, PathBuf};

const FILE: &str = "SKILL.md";

/// The guide's text: the standard's frontmatter, then `body` with
/// `{program}` as the console program's full path.
pub fn text(app: &App, version: &str, program: &Path, description: &str, body: &str) -> String {
    let program = program.to_string_lossy();
    format!(
        "---\nname: {}\ndescription: {description}\nmetadata:\n  written-by: {}\n  version: \"{version}\"\n---\n\n{}",
        app.program,
        app.id,
        body.replace("{program}", &program)
    )
}

/// The folders the guide goes to under `home`.
pub fn folders(app: &App, home: &Path) -> Vec<PathBuf> {
    let mut folders = vec![home.join(".agents").join("skills").join(app.program)];
    let claude = home.join(".claude");
    if claude.is_dir() {
        folders.push(claude.join("skills").join(app.program));
    }
    folders
}

/// The user's home folder.
pub fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|home| home.is_dir())
}

/// What a write or a removal did, folder by folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Done {
    pub changed: Vec<PathBuf>,
    /// A folder of the same name that holds a skill of someone else's.
    pub left: Vec<PathBuf>,
}

/// Put the guide into every folder.
pub fn write(app: &App, text: &str, home: &Path) -> io::Result<Done> {
    let mut done = Done::default();
    for folder in folders(app, home) {
        if !is_ours_or_free(app, &folder) {
            done.left.push(folder);
            continue;
        }
        std::fs::create_dir_all(&folder)?;
        // Through a temporary file, so an agent never reads half a guide.
        let temp = folder.join(format!("{FILE}.tmp"));
        std::fs::write(&temp, text)?;
        std::fs::rename(&temp, folder.join(FILE))?;
        done.changed.push(folder);
    }
    Ok(done)
}

/// Take the guide away from every folder it is in.
pub fn remove(app: &App, home: &Path) -> io::Result<Done> {
    let mut done = Done::default();
    for folder in folders(app, home) {
        if !folder.join(FILE).exists() {
            continue;
        }
        if !is_ours_or_free(app, &folder) {
            done.left.push(folder);
            continue;
        }
        std::fs::remove_file(folder.join(FILE))?;
        // The folder only if nothing else is in it.
        let _ = std::fs::remove_dir(&folder);
        done.changed.push(folder);
    }
    Ok(done)
}

fn is_ours_or_free(app: &App, folder: &Path) -> bool {
    match std::fs::read_to_string(folder.join(FILE)) {
        Ok(text) => text.contains(&format!("written-by: {}\n", app.id)),
        Err(_) => {
            !folder.exists()
                || folder
                    .read_dir()
                    .is_ok_and(|mut entries| entries.next().is_none())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: App = App {
        name: "Kobza",
        id: "net.burakov.Kobza",
        program: "kobza",
        quiet: "--minimized",
    };

    fn home(test: &str) -> PathBuf {
        let home =
            std::env::temp_dir().join(format!("outside-skill-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a temp folder");
        home
    }

    #[test]
    fn the_guide_names_the_program_and_who_wrote_it() {
        let text = text(
            &APP,
            "1.2.0",
            Path::new("C:/Programs/Kobza/kobza-do.exe"),
            "Controls the Kobza player.",
            "Run \"{program}\" help.",
        );
        assert!(text.starts_with("---\nname: kobza\ndescription: Controls the Kobza player.\n"));
        assert!(text.contains("  written-by: net.burakov.Kobza\n  version: \"1.2.0\"\n---\n"));
        assert!(text.ends_with("Run \"C:/Programs/Kobza/kobza-do.exe\" help."));
    }

    #[test]
    fn the_guide_goes_to_claude_codes_folder_only_when_there_is_one() {
        let home = home("folders");
        assert_eq!(folders(&APP, &home), [home.join(".agents/skills/kobza")]);
        std::fs::create_dir_all(home.join(".claude")).expect("a folder");
        let written = write(&APP, "written-by: net.burakov.Kobza\n", &home).expect("written");
        assert_eq!(written.changed.len(), 2);
        assert!(home.join(".claude/skills/kobza/SKILL.md").exists());
        assert!(home.join(".agents/skills/kobza/SKILL.md").exists());
        let removed = remove(&APP, &home).expect("removed");
        assert_eq!(removed.changed.len(), 2);
        assert!(
            !home.join(".agents/skills/kobza").exists(),
            "the empty folder goes too"
        );
        assert_eq!(remove(&APP, &home).expect("nothing left"), Done::default());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_skill_of_the_same_name_that_someone_else_wrote_is_left_alone() {
        let home = home("someone-else");
        let theirs = home.join(".agents/skills/kobza");
        std::fs::create_dir_all(&theirs).expect("a folder");
        std::fs::write(theirs.join(FILE), "---\nname: kobza\n---\nMy own notes.").expect("a file");
        let written = write(&APP, "written-by: net.burakov.Kobza\n", &home).expect("no error");
        assert_eq!(written.left, std::slice::from_ref(&theirs));
        assert_eq!(
            remove(&APP, &home).expect("no error").left,
            std::slice::from_ref(&theirs)
        );
        assert_eq!(
            std::fs::read_to_string(theirs.join(FILE)).expect("still there"),
            "---\nname: kobza\n---\nMy own notes."
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_home_folder_is_where_the_user_is() {
        assert!(super::home().is_some_and(|home| home.is_absolute()));
    }
}
