//! The help of a console program: an agent reads it once and knows every
//! command. The app lists its own topics; the ones every app has are here.

use crate::App;
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Topic {
    pub command: &'static str,
    pub usage: &'static str,
    pub does: &'static str,
    pub examples: &'static [&'static str],
}

/// The commands the console program itself has in every app.
pub const COMMON: [Topic; 3] = [
    Topic {
        command: "job",
        usage: "job <number>",
        does: "Asks about a command that was started with --no-wait: its answer once it is done.",
        examples: &["job 3"],
    },
    Topic {
        command: "mcp",
        usage: "mcp",
        does: "Serves the same commands over MCP on stdin and stdout, for chats and assistants without a terminal: add a server that runs this program with \"mcp\".",
        examples: &["mcp"],
    },
    Topic {
        command: "help",
        usage: "help [<command>]",
        does: "Lists the commands, or tells about one. Doesn't need the app.",
        examples: &["help", "help job"],
    },
];

/// A topic of the app, or one every app has.
pub fn topic(topics: &'static [Topic], command: &str) -> Option<&'static Topic> {
    topics
        .iter()
        .chain(&COMMON)
        .find(|topic| topic.command == command)
}

/// Everything about the app's commands.
pub fn all(app: &App, topics: &'static [Topic]) -> Value {
    let commands: Vec<&Topic> = topics.iter().chain(&COMMON).collect();
    json!({
        "usage": format!("{}-do <command>", app.program),
        "answers": "One line of JSON: done, failed or misunderstood. The exit code is 0, 1 or 2.",
        "options": {
            "--no-wait": "For long work: answers at once with a job number for \"job\".",
            "--show": "Brings the window up with the part the command is about.",
            "--slow": "The same, and the change happens step by step, to watch or to learn.",
        },
        "commands": commands,
    })
}

/// What is said to a command nobody knows.
pub fn unknown(topics: &'static [Topic], command: &str) -> String {
    let known: Vec<&str> = topics
        .iter()
        .chain(&COMMON)
        .map(|topic| topic.command)
        .collect();
    format!(
        "There is no command \"{command}\". Commands: {}.",
        known.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: App = App {
        name: "Kobza",
        id: "net.burakov.test-help",
        program: "kobza",
        quiet: "--minimized",
    };
    const TOPICS: [Topic; 1] = [Topic {
        command: "next",
        usage: "next",
        does: "Plays the next track.",
        examples: &["next"],
    }];

    #[test]
    fn the_help_has_the_apps_commands_and_the_common_ones() {
        let help = all(&APP, &TOPICS);
        assert_eq!(help["usage"], "kobza-do <command>");
        let names: Vec<&str> = help["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|topic| topic["command"].as_str())
            .collect();
        assert_eq!(names, ["next", "job", "mcp", "help"]);
    }

    #[test]
    fn a_topic_is_found_by_its_command_and_a_wrong_one_names_the_rest() {
        assert_eq!(topic(&TOPICS, "next"), Some(&TOPICS[0]));
        assert_eq!(topic(&TOPICS, "job"), Some(&COMMON[0]));
        assert_eq!(topic(&TOPICS, "dance"), None);
        assert_eq!(
            unknown(&TOPICS, "dance"),
            "There is no command \"dance\". Commands: next, job, mcp, help."
        );
    }
}
