//! `bitstream-do <command>`: controls the player from a terminal, a script or
//! an AI agent (spec 8.1). It is small and starts at once, since it holds
//! none of the player: the command goes to the running one.

use std::process::ExitCode;

fn main() -> ExitCode {
    outside::console::run(&commands::APP, commands::read, commands::guide::ABOUT)
}
