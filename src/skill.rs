//! The guide AI agents read about the player (spec 8.1, BS64): the
//! installer puts it into their folders, and a copy without an installer
//! puts it there on its first start. A deleted guide comes back only when
//! the version changes, so a user who deleted it isn't fought; one that is
//! there is rewritten as soon as it says something else, so it never names a
//! program that has moved. The switch in Settings, General takes it away and keeps it away.

use crate::settings::Settings;
use commands::guide::{BODY, DESCRIPTION};
use outside::skill::{self, Done};
use std::io;
use std::path::{Path, PathBuf};

/// The version the guide describes.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The console program beside this one, which the guide names.
pub fn program() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "bitstream-do.exe"
    } else {
        "bitstream-do"
    };
    Some(std::env::current_exe().ok()?.with_file_name(name))
}

/// Put the guide in, or take it away.
pub fn put(on: bool, home: &Path, program: &Path) -> io::Result<Done> {
    if on {
        let text = skill::text(&commands::APP, VERSION, program, DESCRIPTION, BODY);
        skill::write(&commands::APP, &text, home)
    } else {
        skill::remove(&commands::APP, home)
    }
}

/// At a start, and for the installer (`always`): write the guide when the
/// switch is on and this version hasn't written it yet, else bring the one
/// that is there up to date. Whether the settings changed and want saving.
pub fn keep(settings: &mut Settings, home: &Path, program: &Path, always: bool) -> bool {
    let written = settings.skill_version.as_deref() == Some(VERSION);
    if !settings.tell_ai_agents {
        return false;
    }
    if written && !always {
        let text = skill::text(&commands::APP, VERSION, program, DESCRIPTION, BODY);
        if let Err(e) = skill::refresh(&commands::APP, &text, home) {
            log::warn!("cannot bring the guide for AI agents up to date: {e}");
        }
        return false;
    }
    match put(true, home, program) {
        Ok(done) => {
            for folder in done.left {
                log::info!(
                    "{} holds a skill of someone else's; left alone",
                    folder.display()
                );
            }
            settings.skill_version = Some(VERSION.to_string());
            !written
        }
        Err(e) => {
            log::warn!("cannot write the guide for AI agents: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(test: &str) -> PathBuf {
        let home =
            std::env::temp_dir().join(format!("bitstream-skill-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a temp folder");
        home
    }

    fn guide(home: &Path) -> PathBuf {
        home.join(".agents/skills/bitstream/SKILL.md")
    }

    #[test]
    fn the_guide_is_written_once_a_version_and_names_the_console_program() {
        let home = home("once");
        let program = Path::new("C:/Programs/Bitstream/bitstream-do.exe");
        let mut settings = Settings::default();
        assert!(
            keep(&mut settings, &home, program, false),
            "written and kept"
        );
        assert_eq!(settings.skill_version.as_deref(), Some(VERSION));
        let text = std::fs::read_to_string(guide(&home)).expect("the guide");
        assert!(text.starts_with("---\nname: bitstream\n"));
        assert!(text.contains("\"C:/Programs/Bitstream/bitstream-do.exe\" help"));
        // The user deleted it: this version leaves it deleted.
        std::fs::remove_file(guide(&home)).expect("deleted");
        assert!(!keep(&mut settings, &home, program, false));
        assert!(!guide(&home).exists());
        // The installer of the next version, or this one again, writes it.
        assert!(!keep(&mut settings, &home, program, true));
        assert!(guide(&home).exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_guide_that_names_a_program_that_moved_is_rewritten_at_a_start() {
        let home = home("moved");
        let mut settings = Settings::default();
        keep(
            &mut settings,
            &home,
            Path::new("/Volumes/Bitstream/bitstream-do"),
            false,
        );
        let moved = Path::new("/Applications/Bitstream.app/bitstream-do");
        assert!(!keep(&mut settings, &home, moved, false));
        let text = std::fs::read_to_string(guide(&home)).expect("the guide");
        assert!(text.contains("\"/Applications/Bitstream.app/bitstream-do\" help"));
        assert!(!text.contains("/Volumes/"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_switch_off_keeps_the_guide_away() {
        let home = home("off");
        let program = Path::new("bitstream-do");
        let mut settings = Settings {
            tell_ai_agents: false,
            ..Settings::default()
        };
        assert!(!keep(&mut settings, &home, program, true));
        assert!(!guide(&home).exists());
        put(true, &home, program).expect("written");
        assert!(guide(&home).exists());
        put(false, &home, program).expect("removed");
        assert!(!guide(&home).exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_console_program_is_beside_the_player() {
        let program = program().expect("this program has a path");
        assert!(program.to_string_lossy().contains("bitstream-do"));
    }
}
