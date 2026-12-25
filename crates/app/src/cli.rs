//! The command line of Go `cli/main.go`, which is built with
//! `github.com/urfave/cli/v3` v3.16.0. This follows `parseFlags`
//! (`command_parse.go`), `Command.run` (`command_run.go`) and
//! `helpCommandAction` (`help.go`) of that library for the commands that
//! imgproxy has; `bench/cli-diff.sh` compares the two binaries.

const ROOT_HELP: &str = "\
NAME:
   imgproxy - Fast and secure standalone server for resizing and converting remote images

USAGE:
   imgproxy [global options] [command [command options]]

COMMANDS:
   version  print the version
   health   perform a healthcheck on a running imgproxy instance
   help, h  Shows a list of commands or help for one command

GLOBAL OPTIONS:
   --help, -h  show help
";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Start the server. Go ignores the positional arguments.
    Run,
    Version,
    Health,
    /// For stdout; the exit code is 0.
    Help(String),
    /// "Incorrect Usage: <message>" for stderr, the usage for stdout, then
    /// the message as a fatal log.
    IncorrectUsage {
        message: String,
        usage: String,
    },
    /// "No help topic for '<name>'" for stderr; the exit code is 3.
    NoHelpTopic(String),
}

/// The library gives every command a `help` subcommand, except `help` itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Root,
    Version,
    Health,
    RootHelp,
    VersionHelp,
    HealthHelp,
}

impl Command {
    fn child(self, name: &str) -> Option<Self> {
        match (self, name) {
            (Self::Root, "version") => Some(Self::Version),
            (Self::Root, "health") => Some(Self::Health),
            (Self::Root, "help" | "h") => Some(Self::RootHelp),
            (Self::Version, "help" | "h") => Some(Self::VersionHelp),
            (Self::Health, "help" | "h") => Some(Self::HealthHelp),
            _ => None,
        }
    }

    /// For a `help` command: the command that it describes.
    fn help_target(self) -> Option<Self> {
        match self {
            Self::RootHelp => Some(Self::Root),
            Self::VersionHelp => Some(Self::Version),
            Self::HealthHelp => Some(Self::Health),
            _ => None,
        }
    }

    /// Only `--help` and `-h` exist, and not on the `help` commands.
    fn has_help_flag(self) -> bool {
        self.help_target().is_none()
    }

    fn help(self) -> String {
        let (name, usage) = match self {
            Self::Root => return ROOT_HELP.to_owned(),
            Self::Version => ("version", "print the version"),
            Self::Health => (
                "health",
                "perform a healthcheck on a running imgproxy instance",
            ),
            Self::RootHelp => return help_command_help("imgproxy help"),
            Self::VersionHelp => return help_command_help("imgproxy version help"),
            Self::HealthHelp => return help_command_help("imgproxy health help"),
        };

        format!(
            "NAME:\n   imgproxy {name} - {usage}\n\nUSAGE:\n   imgproxy {name} [options]\n\nOPTIONS:\n   --help, -h  show help\n"
        )
    }

    /// What Go prints for a command whose arguments it could not parse: the
    /// help without "[options]", and nothing for a `help` command.
    fn usage_after_error(self) -> String {
        if self.has_help_flag() {
            self.help().replace(" [options]", "")
        } else {
            String::new()
        }
    }
}

fn help_command_help(name: &str) -> String {
    format!(
        "NAME:\n   {name} - Shows a list of commands or help for one command\n\nUSAGE:\n   {name} [command]\n"
    )
}

pub(crate) fn parse(args: &[String]) -> Outcome {
    run(Command::Root, args)
}

/// Go `Command.run`; `args` are the arguments after the name of `command`.
fn run(command: Command, args: &[String]) -> Outcome {
    let Flags {
        help,
        positional,
        error,
    } = parse_flags(command, args);

    if let Some(message) = error {
        // A help flag in front of the bad argument still shows the help.
        return if help {
            Outcome::Help(command.usage_after_error())
        } else {
            Outcome::IncorrectUsage {
                message,
                usage: command.usage_after_error(),
            }
        };
    }

    if help {
        return help_action(command, &positional, true);
    }

    if let Some(child) = positional.first().and_then(|name| command.child(name)) {
        return run(child, &positional[1..]);
    }

    match command {
        Command::Root => Outcome::Run,
        Command::Version => Outcome::Version,
        Command::Health => Outcome::Health,
        _ => help_action(command, &positional, false),
    }
}

/// Go `helpCommandAction`.
fn help_action(command: Command, args: &[String], from_flag: bool) -> Outcome {
    let target = command.help_target().unwrap_or(command);
    let first = args.first().map_or("", String::as_str);

    // With the flag, an argument that is not a command is ignored.
    if !first.is_empty() && (!from_flag || target.child(first).is_some()) {
        let (mut parent, mut name) = (target, first);
        for arg in &args[1..] {
            match parent.child(name) {
                Some(child) if child.child(arg).is_some() => (parent, name) = (child, arg.as_str()),
                _ => break,
            }
        }

        return match parent.child(name) {
            Some(topic) => Outcome::Help(topic.help()),
            None => Outcome::NoHelpTopic(name.to_owned()),
        };
    }

    Outcome::Help(target.help())
}

struct Flags {
    help: bool,
    positional: Vec<String>,
    /// The flags and the arguments in front of the error stay valid.
    error: Option<String>,
}

/// Go `Command.parseFlags`: flags and positional arguments can be mixed.
fn parse_flags(command: Command, args: &[String]) -> Flags {
    let mut flags = Flags {
        help: false,
        positional: Vec::new(),
        error: None,
    };

    for (pos, arg) in args.iter().enumerate() {
        let trimmed = arg.trim();

        if trimmed == "--" {
            flags.positional.extend_from_slice(&args[pos + 1..]);
            break;
        }

        let Some(rest) = trimmed.strip_prefix('-') else {
            // The first positional argument can name a subcommand, which then
            // parses what follows. An empty argument is positional too.
            if flags.positional.is_empty() && command.child(arg).is_some() {
                flags.positional.extend_from_slice(&args[pos..]);
                break;
            }
            flags.positional.push(arg.clone());
            continue;
        };

        if rest.is_empty() {
            flags.positional.push(arg.clone());
            continue;
        }

        let name = match rest.strip_prefix('-') {
            Some(name) => name,
            // "-1", "-=x": not a flag, and the end of the flags. Go asks
            // `unicode.IsLetter`, which is a little narrower than
            // `is_alphabetic` (letter numbers such as U+2167).
            None if !rest.starts_with(char::is_alphabetic) => {
                flags.positional.extend_from_slice(&args[pos..]);
                break;
            }
            None => rest,
        };
        let name = name.split_once('=').map_or(name, |(name, _)| name);

        if !command.has_help_flag() || !matches!(name, "help" | "h") {
            flags.error = Some(format!("flag provided but not defined: -{name}"));
            break;
        }

        flags.help = match arg.split_once('=') {
            None => true,
            Some((_, value)) => match parse_bool(value) {
                Some(help) => help,
                None => {
                    flags.error = Some(format!(
                        "invalid value {value:?} for flag -{name}: parse error"
                    ));
                    break;
                }
            },
        };
    }

    flags
}

/// Go `strconv.ParseBool`.
fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &str) -> Outcome {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        parse(&args)
    }

    fn help(command: Command) -> Outcome {
        Outcome::Help(command.help())
    }

    fn incorrect(command: Command, message: &str) -> Outcome {
        Outcome::IncorrectUsage {
            message: message.to_owned(),
            usage: command.usage_after_error(),
        }
    }

    // Each line is what the Go binary does with these arguments.
    #[test]
    fn commands() {
        for line in [
            "",
            "bogus",
            "-",
            "--",
            "-=x",
            "--help=false",
            "bogus version",
            "-1",
            "-1 --help",
            "bogus -1 --help",
            "-- --help",
        ] {
            assert_eq!(parse_line(line), Outcome::Run, "{line:?}");
        }
        for line in [
            "version",
            "-- version",
            "version bogus",
            "version -- --bogus",
            "version --help=false extra",
            "version -1",
        ] {
            assert_eq!(parse_line(line), Outcome::Version, "{line:?}");
        }
        for line in ["health", "health bogus", "health -- -h"] {
            assert_eq!(parse_line(line), Outcome::Health, "{line:?}");
        }
    }

    #[test]
    fn help_texts() {
        for line in [
            "help",
            "h",
            "--help",
            "-h",
            "-help",
            "--help=true",
            "-h bogus",
            "bogus --help",
            "bogus -h",
            "bogus version --help",
            "--help -1",
            "--help=false -h",
        ] {
            assert_eq!(parse_line(line), help(Command::Root), "{line:?}");
        }
        for line in [
            "version --help",
            "version -h",
            "version help",
            "version h",
            "version bogus --help",
            "help version",
            "help version bogus",
            "--help version",
        ] {
            assert_eq!(parse_line(line), help(Command::Version), "{line:?}");
        }
        for line in ["health --help", "health help", "h health", "-h health"] {
            assert_eq!(parse_line(line), help(Command::Health), "{line:?}");
        }
        for line in ["help help", "help h", "help help bogus"] {
            assert_eq!(parse_line(line), help(Command::RootHelp), "{line:?}");
        }
        assert_eq!(parse_line("version help help"), help(Command::VersionHelp));
        assert_eq!(parse_line("health help help"), help(Command::HealthHelp));

        assert_eq!(
            Command::VersionHelp.help(),
            "NAME:\n   imgproxy version help - Shows a list of commands or help for one command\n\n\
             USAGE:\n   imgproxy version help [command]\n"
        );
        assert!(
            Command::Version
                .help()
                .contains("\n   imgproxy version [options]\n")
        );
    }

    #[test]
    fn no_help_topic() {
        for (line, name) in [
            ("help bogus", "bogus"),
            ("help -1", "-1"),
            ("version help bogus", "bogus"),
            ("version h bogus", "bogus"),
            ("health help bogus", "bogus"),
            ("version help version", "version"),
        ] {
            assert_eq!(
                parse_line(line),
                Outcome::NoHelpTopic(name.to_owned()),
                "{line:?}"
            );
        }
    }

    #[test]
    fn incorrect_usage() {
        let undefined = |name: &str| format!("flag provided but not defined: -{name}");

        for (line, command, message) in [
            ("--version", Command::Root, undefined("version")),
            ("-v", Command::Root, undefined("v")),
            ("-x", Command::Root, undefined("x")),
            ("--bogus=1", Command::Root, undefined("bogus")),
            ("---x", Command::Root, undefined("-x")),
            ("bogus --invalid", Command::Root, undefined("invalid")),
            ("bogus -x", Command::Root, undefined("x")),
            ("--bogus --help", Command::Root, undefined("bogus")),
            ("--bogus -1", Command::Root, undefined("bogus")),
            (
                "--help=zzz",
                Command::Root,
                "invalid value \"zzz\" for flag -help: parse error".to_owned(),
            ),
            (
                "-h=1x",
                Command::Root,
                "invalid value \"1x\" for flag -h: parse error".to_owned(),
            ),
            ("version --bogus", Command::Version, undefined("bogus")),
            ("version -x=1", Command::Version, undefined("x")),
            ("version bogus -x", Command::Version, undefined("x")),
            (
                "version --bogus --help",
                Command::Version,
                undefined("bogus"),
            ),
            ("health --bogus", Command::Health, undefined("bogus")),
            ("health bogus -x", Command::Health, undefined("x")),
            ("help --bogus", Command::RootHelp, undefined("bogus")),
            ("help -h", Command::RootHelp, undefined("h")),
            (
                "help version --bogus",
                Command::RootHelp,
                undefined("bogus"),
            ),
            ("help bogus --x", Command::RootHelp, undefined("x")),
        ] {
            assert_eq!(parse_line(line), incorrect(command, &message), "{line:?}");
        }
    }

    // A help flag in front of the bad argument wins: exit code 0.
    #[test]
    fn help_before_an_error() {
        assert_eq!(parse_line("--help --bogus"), help(Command::Root));
        assert_eq!(
            parse_line("version --help --bogus"),
            Outcome::Help(Command::Version.usage_after_error())
        );
    }

    #[test]
    fn usage_after_an_error() {
        assert_eq!(Command::Root.usage_after_error(), ROOT_HELP);
        assert!(
            Command::Version
                .usage_after_error()
                .contains("\n   imgproxy version\n")
        );
        assert!(
            Command::Health
                .usage_after_error()
                .contains("\n   imgproxy health\n")
        );
        assert_eq!(Command::RootHelp.usage_after_error(), "");
    }
}
