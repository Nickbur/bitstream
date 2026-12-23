//! The console program beside the app: reads a command from its words, hands
//! it to the app and prints the answer as one line of JSON. It ends with 0
//! when the command was done, 1 when it wasn't, 2 when the words were no
//! command.

use crate::App;
use crate::ask::ask;
use crate::start::start;
use crate::wire::{Answer, Message, Order, Show};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{self, ErrorKind};
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// What the words of the command line ask for.
pub enum Request<C> {
    /// Something the console program knows itself: the help.
    Known(Value),
    /// A command for the app.
    Command {
        command: C,
        /// An app that isn't running is started for it; without, the answer
        /// says that it isn't running.
        start: bool,
        /// It works through files or asks the network: the caller waits as
        /// long as it takes.
        long: bool,
    },
}

/// How long to wait for the app.
struct Patience {
    /// For an answer.
    answer: Duration,
    /// For the answer to a long command.
    long: Duration,
    /// For an app that was just started to open its door.
    start: Duration,
    /// Between two looks at the door.
    look: Duration,
}

const PATIENCE: Patience = Patience {
    answer: Duration::from_secs(30),
    long: Duration::from_secs(60 * 60),
    start: Duration::from_secs(30),
    look: Duration::from_millis(50),
};

/// Do what the command line says. `read` turns its words into a request, or
/// says what is wrong with them.
/// `about` is what an MCP client is told when it connects: "mcp" alone serves
/// the commands over MCP on stdin and stdout.
pub fn run<C: Serialize>(
    app: &App,
    read: impl Fn(&[String]) -> Result<Request<C>, String>,
    about: &str,
) -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words == ["mcp"] {
        let input = std::io::stdin().lock();
        crate::mcp::serve(app, about, &read, input, std::io::stdout().lock());
        return ExitCode::SUCCESS;
    }
    let answer = respond(app, words, &read);
    let line = serde_json::to_string(&answer).expect("an answer is plain data");
    println!("{}", if reads_utf8() { line } else { escaped(&line) });
    ExitCode::from(code(&answer))
}

/// Whether whoever reads the output takes it as UTF-8. PowerShell and cmd
/// read a program by the console's code page, so a Cyrillic title would come
/// out as noise; Git Bash reads UTF-8 whatever the console says.
#[cfg(windows)]
fn reads_utf8() -> bool {
    use std::io::IsTerminal;
    use windows_sys::Win32::Globalization::CP_UTF8;
    use windows_sys::Win32::System::Console::GetConsoleOutputCP;

    io::stdout().is_terminal()
        || std::env::var_os("MSYSTEM").is_some()
        // SAFETY: a plain query; a process with no console gets 0.
        || unsafe { GetConsoleOutputCP() } == CP_UTF8
}

#[cfg(not(windows))]
fn reads_utf8() -> bool {
    true
}

/// The same JSON in ASCII: letters beyond it stand only inside its texts,
/// where `\u0441` means the letter.
fn escaped(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    for letter in line.chars() {
        if letter.is_ascii() {
            plain.push(letter);
        } else {
            for unit in letter.encode_utf16(&mut [0; 2]) {
                plain.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    plain
}

/// How an app reads the words of a command line: its own command, an
/// answer it knows without the app, or why the words mean nothing.
pub type Reading<'a, C> = dyn Fn(&[String]) -> Result<Request<C>, String> + 'a;

/// The answer to the words of one command line, the common words and
/// options taken first.
pub(crate) fn respond<C: Serialize>(
    app: &App,
    mut words: Vec<String>,
    read: &Reading<C>,
) -> Answer {
    let wait = !takes(&mut words, "--no-wait");
    let show = if takes(&mut words, "--slow") {
        Show::Slow
    } else if takes(&mut words, "--show") {
        Show::Yes
    } else {
        Show::No
    };
    match job(&words) {
        Some(job) => job.map_or_else(Answer::Misunderstood, |job| {
            hand_over(app, &Message::<()>::Job(job), false, never, &PATIENCE)
        }),
        None => answer(app, read(&words), wait, show, start, &PATIENCE),
    }
}

/// Whether the words have this option; it leaves them.
fn takes(words: &mut Vec<String>, option: &str) -> bool {
    let before = words.len();
    words.retain(|word| word != option);
    words.len() != before
}

/// The job "job <number>" asks about, or what is wrong with the number.
fn job(words: &[String]) -> Option<Result<u64, String>> {
    let (name, rest) = words.split_first()?;
    (name == "job").then(|| match rest {
        [number] => number.parse().map_err(|_| usage_of_job()),
        _ => Err(usage_of_job()),
    })
}

fn usage_of_job() -> String {
    "Usage: job <number>. The number is in the answer to a command with --no-wait.".into()
}

/// The start of an app that isn't needed.
fn never(_: &App) -> io::Result<()> {
    Ok(())
}

fn code(answer: &Answer) -> u8 {
    match answer {
        Answer::Done(_) => 0,
        Answer::Failed(_) => 1,
        Answer::Misunderstood(_) => 2,
    }
}

fn answer<C: Serialize>(
    app: &App,
    request: Result<Request<C>, String>,
    wait: bool,
    show: Show,
    start_app: impl FnOnce(&App) -> io::Result<()>,
    patience: &Patience,
) -> Answer {
    match request {
        Err(reason) => Answer::Misunderstood(reason),
        Ok(Request::Known(value)) => Answer::Done(value),
        Ok(Request::Command {
            command,
            start,
            long,
        }) => {
            let patience = Patience {
                answer: if long { patience.long } else { patience.answer },
                ..*patience
            };
            let order = Order { command, show };
            let message = if wait {
                Message::Do(order)
            } else {
                Message::Begin(order)
            };
            hand_over(app, &message, start, start_app, &patience)
        }
    }
}

fn hand_over<C: Serialize>(
    app: &App,
    message: &Message<C>,
    start: bool,
    start_app: impl FnOnce(&App) -> io::Result<()>,
    patience: &Patience,
) -> Answer {
    let command = serde_json::to_value(message).expect("a command is plain data");
    let asked = match ask(app.id, &command, patience.answer) {
        Ok(None) if !start => return Answer::Done(json!({ "running": false })),
        Ok(None) => match start_app(app) {
            Ok(()) => ask_once_open(app, &command, patience),
            Err(e) => {
                return Answer::Failed(format!(
                    "{} isn't running and couldn't be started: {e}",
                    app.name
                ));
            }
        },
        asked => asked,
    };
    match asked {
        Ok(Some(answer)) => answer,
        Ok(None) => Answer::Failed(format!(
            "{} was started but didn't answer within {} s.",
            app.name,
            patience.start.as_secs()
        )),
        Err(e) => Answer::Failed(failure(app, &e, patience)),
    }
}

/// Ask an app that is starting: the first answer it gives.
fn ask_once_open(app: &App, command: &Value, patience: &Patience) -> io::Result<Option<Answer>> {
    let since = Instant::now();
    loop {
        match ask(app.id, command, patience.answer) {
            Ok(None) if since.elapsed() < patience.start => std::thread::sleep(patience.look),
            asked => return asked,
        }
    }
}

fn failure(app: &App, error: &io::Error, patience: &Patience) -> String {
    match error.kind() {
        ErrorKind::TimedOut => format!(
            "{} is running but didn't answer within {} s.",
            app.name,
            patience.answer.as_secs()
        ),
        ErrorKind::UnexpectedEof => format!("{} closed before it answered.", app.name),
        ErrorKind::PermissionDenied => format!(
            "{} runs as another user or as administrator, so it can't be reached: {error}",
            app.name
        ),
        _ => format!("{} can't be reached: {error}", app.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Door;

    const QUICK: Patience = Patience {
        answer: Duration::from_millis(1500),
        long: Duration::from_secs(20),
        start: Duration::from_millis(1500),
        look: Duration::from_millis(10),
    };

    fn app(test: &str) -> App {
        App {
            name: "Kobza",
            id: format!("net.burakov.test-{}-{test}", std::process::id()).leak(),
            program: "kobza",
            quiet: "--minimized",
        }
    }

    fn command(word: &str, start: bool) -> Result<Request<String>, String> {
        Ok(Request::Command {
            command: word.to_string(),
            start,
            long: false,
        })
    }

    /// The app's main loop: it repeats the words it hears, and keeps silent
    /// about "silence".
    fn play(app: &App) {
        let door = Door::<String>::open(app.id).expect("a door");
        std::thread::spawn(move || {
            let mut unanswered = Vec::new();
            loop {
                for call in door.calls() {
                    match call.command.as_str() {
                        "silence" => unanswered.push(call),
                        "crash" => drop(call),
                        _ => {
                            let heard = json!({ "heard": call.command });
                            call.answer(Answer::Done(heard));
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
    }

    fn no_start(_: &App) -> io::Result<()> {
        panic!("the app must not be started")
    }

    #[test]
    fn a_running_app_answers_and_isnt_started_again() {
        let app = app("running");
        play(&app);
        for word in ["next", "Київ"] {
            let answer = answer(&app, command(word, true), true, Show::No, no_start, &QUICK);
            assert_eq!(answer, Answer::Done(json!({ "heard": word })));
        }
    }

    #[test]
    fn a_closed_app_is_started_and_then_asked() {
        let app = app("started");
        let answer = answer(
            &app,
            command("play", true),
            true,
            Show::No,
            |app| {
                let app = *app;
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    play(&app);
                });
                Ok(())
            },
            &QUICK,
        );
        assert_eq!(answer, Answer::Done(json!({ "heard": "play" })));
    }

    #[test]
    fn a_closed_app_stays_closed_when_only_asked_how_it_is() {
        let answer = answer(
            &app("closed"),
            command("state", false),
            true,
            Show::No,
            no_start,
            &QUICK,
        );
        assert_eq!(answer, Answer::Done(json!({ "running": false })));
    }

    #[test]
    fn an_app_that_cant_start_or_never_opens_is_named_with_the_reason() {
        let app = app("broken");
        let refused = answer(
            &app,
            command("play", true),
            true,
            Show::No,
            |_| Err(io::Error::other("the file is gone")),
            &QUICK,
        );
        assert_eq!(
            refused,
            Answer::Failed(
                "Kobza isn't running and couldn't be started: the file is gone".to_string()
            )
        );
        let silent = answer(
            &app,
            command("play", true),
            true,
            Show::No,
            |_| Ok(()),
            &QUICK,
        );
        assert_eq!(
            silent,
            Answer::Failed("Kobza was started but didn't answer within 1 s.".to_string())
        );
    }

    #[test]
    fn an_app_that_hangs_or_drops_the_command_doesnt_hold_the_caller() {
        let app = app("hanging");
        play(&app);
        assert_eq!(
            answer(
                &app,
                command("silence", true),
                true,
                Show::No,
                no_start,
                &QUICK
            ),
            Answer::Failed("Kobza is running but didn't answer within 1 s.".to_string())
        );
        assert_eq!(
            answer(
                &app,
                command("crash", true),
                true,
                Show::No,
                no_start,
                &QUICK
            ),
            Answer::Failed("The app closed before it answered.".to_string())
        );
    }

    #[test]
    fn help_and_wrong_words_need_no_app() {
        let app = app("words");
        let known = Ok(Request::<String>::Known(json!("next, previous")));
        assert_eq!(
            answer(&app, known, true, Show::No, no_start, &QUICK),
            Answer::Done(json!("next, previous"))
        );
        let wrong: Result<Request<String>, _> = Err("There is no command \"dance\".".into());
        assert_eq!(
            answer(&app, wrong, true, Show::No, no_start, &QUICK),
            Answer::Misunderstood("There is no command \"dance\".".into())
        );
    }

    #[test]
    fn the_exit_code_tells_done_from_failed_from_misunderstood() {
        assert_eq!(code(&Answer::Done(json!(1))), 0);
        assert_eq!(code(&Answer::Failed(String::new())), 1);
        assert_eq!(code(&Answer::Misunderstood(String::new())), 2);
    }

    #[test]
    fn letters_beyond_ascii_survive_a_shell_that_reads_no_utf8() {
        let answer = Answer::Done(json!({ "title": "Плеєр \u{1D11E}", "volume": 35 }));
        let line = escaped(&serde_json::to_string(&answer).expect("plain data"));
        assert!(line.is_ascii(), "{line}");
        assert!(line.contains(r"\u041f\u043b\u0435\u0454\u0440 \ud834\udd1e"));
        assert_eq!(
            serde_json::from_str::<Answer>(&line).expect("still JSON"),
            answer
        );
    }

    #[test]
    fn a_long_command_is_waited_for_and_one_without_wait_becomes_a_job() {
        let app = app("long");
        let door = Door::<String>::open(app.id).expect("a door");
        std::thread::spawn(move || {
            loop {
                for call in door.calls() {
                    // Longer than the patience for an ordinary answer.
                    std::thread::sleep(Duration::from_millis(1800));
                    call.answer(Answer::Done(json!("written")));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let long = || {
            Ok(Request::Command {
                command: "tags".to_string(),
                start: true,
                long: true,
            })
        };
        assert_eq!(
            answer(&app, long(), true, Show::No, no_start, &QUICK),
            Answer::Done(json!("written"))
        );
        assert_eq!(
            answer(&app, long(), false, Show::No, no_start, &QUICK),
            Answer::Done(json!({ "job": 1 }))
        );
        let asked = |number| hand_over(&app, &Message::<()>::Job(number), false, no_start, &QUICK);
        assert_eq!(asked(1), Answer::Done(json!({ "job": 1, "running": true })));
        std::thread::sleep(Duration::from_millis(2100));
        assert_eq!(asked(1), Answer::Done(json!("written")));
    }

    #[test]
    fn the_words_every_app_has_are_taken_before_its_own() {
        let words =
            |line: &str| -> Vec<String> { line.split_whitespace().map(str::to_string).collect() };
        let mut told = words("add --no-wait D:/Music --slow");
        assert!(takes(&mut told, "--no-wait") && takes(&mut told, "--slow"));
        assert_eq!(told, words("add D:/Music"));
        assert!(!takes(&mut told, "--no-wait"));
        assert_eq!(job(&words("job 3")), Some(Ok(3)));
        assert_eq!(job(&words("next")), None);
        assert_eq!(job(&[]), None);
        for wrong in ["job", "job three", "job 1 2"] {
            assert_eq!(job(&words(wrong)), Some(Err(usage_of_job())), "{wrong}");
        }
        assert!(never(&app("never")).is_ok());
    }

    #[test]
    fn the_options_every_app_has_reach_the_app_with_the_command() {
        let app = app("options");
        let door = Door::<String>::open(app.id).expect("a door");
        std::thread::spawn(move || {
            loop {
                for call in door.calls() {
                    let told = json!({ "heard": call.command, "show": call.show });
                    call.answer(Answer::Done(told));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let read = |words: &[String]| -> Result<Request<String>, String> {
            Ok(Request::Command {
                command: words.join(" "),
                start: false,
                long: false,
            })
        };
        let said = |line: &str| {
            let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            respond(&app, words, &read)
        };
        assert_eq!(
            said("next"),
            Answer::Done(json!({ "heard": "next", "show": "no" }))
        );
        assert_eq!(
            said("next --show"),
            Answer::Done(json!({ "heard": "next", "show": "yes" }))
        );
        assert_eq!(
            said("--slow volume 3"),
            Answer::Done(json!({ "heard": "volume 3", "show": "slow" }))
        );
        assert_eq!(
            said("tags all --no-wait"),
            Answer::Done(json!({ "job": 1 }))
        );
        assert!(matches!(said("job 1"), Answer::Done(_)));
        assert!(matches!(said("job one"), Answer::Misunderstood(_)));
    }

    #[test]
    fn a_channel_failure_is_told_in_words() {
        let app = app("failures");
        let text = |kind: ErrorKind| failure(&app, &kind.into(), &QUICK);
        assert_eq!(
            text(ErrorKind::UnexpectedEof),
            "Kobza closed before it answered."
        );
        assert!(text(ErrorKind::PermissionDenied).contains("as administrator"));
        assert!(text(ErrorKind::OutOfMemory).starts_with("Kobza can't be reached: "));
    }
}
