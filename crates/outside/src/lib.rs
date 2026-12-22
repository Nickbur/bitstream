//! How a program from outside uses a desktop app: an AI agent, a script,
//! another app. The app opens a [`Door`] and takes [`Call`]s from it. The
//! small console program beside the app runs [`console::run`]: it hands a
//! command over, starts the app when it isn't running, and prints the answer.
//!
//! The commands are the app's own type; nothing here knows what they do. The
//! folder is the same in every app that has it, so a change made in one is
//! copied to the others.

mod ask;
mod channel;
pub mod console;
mod door;
pub mod help;
pub mod mcp;
pub mod skill;
mod start;
mod wire;

pub use console::Request;
pub use door::{Call, Door};
pub use help::Topic;
pub use wire::{Answer, Show};

/// The app behind the door.
#[derive(Clone, Copy, Debug)]
pub struct App {
    /// As messages name it: "Bitstream".
    pub name: &'static str,
    /// Names the channel, so a debug build has one of its own:
    /// "net.burakov.Bitstream".
    pub id: &'static str,
    /// The app's program without ".exe", in the folder of the console program.
    pub program: &'static str,
    /// The switch that starts the app out of sight.
    pub quiet: &'static str,
}
