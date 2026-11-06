//! Wrappers that run another command (`sudo`, `env`, `nice` ...) are peeled off
//! so the rules see the command that actually does the work.

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Command {
    pub argv: Vec<String>,
    /// Runs with elevated privileges through `sudo` or `doas`.
    pub sudo: bool,
}

impl Command {
    pub fn name(&self) -> Option<&str> {
        self.argv.first().map(|program| basename(program))
    }

    pub fn args(&self) -> &[String] {
        self.argv.get(1..).unwrap_or_default()
    }
}

pub(crate) fn basename(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// Options that take a value: short letters, then long names.
struct ValueFlags {
    short: &'static str,
    long: &'static [&'static str],
}

const SUDO: ValueFlags = ValueFlags {
    short: "ugpCDrtTUc",
    long: &[
        "user",
        "group",
        "prompt",
        "close-from",
        "chdir",
        "role",
        "type",
        "command-timeout",
        "other-user",
        "login-class",
        "host",
        "chroot",
    ],
};
const DOAS: ValueFlags = ValueFlags {
    short: "uC",
    long: &[],
};
const ENV: ValueFlags = ValueFlags {
    short: "uSCP",
    long: &["unset", "split-string", "chdir"],
};
const NICE: ValueFlags = ValueFlags {
    short: "n",
    long: &["adjustment"],
};
const TIME: ValueFlags = ValueFlags {
    short: "of",
    long: &["output", "format"],
};
const NONE: ValueFlags = ValueFlags {
    short: "",
    long: &[],
};

const KEYWORDS: &[&str] = &[
    "and", "or", "not", "!", "if", "while", "begin", "builtin", "exec", "nohup",
];

pub(crate) fn strip(argv: &[String]) -> Command {
    let mut rest = argv.to_vec();
    let mut sudo = false;
    loop {
        let assignments = rest.iter().take_while(|word| is_assignment(word)).count();
        rest.drain(..assignments);
        let Some(program) = rest.first() else { break };
        let args = &rest[1..];
        let consumed = match basename(program) {
            "sudo" => {
                sudo = true;
                1 + skip_options(args, &SUDO)
            }
            "doas" => {
                sudo = true;
                1 + skip_options(args, &DOAS)
            }
            "env" => {
                let consumed = 1 + skip_options(args, &ENV);
                if let Some(split) = split_string(&rest[1..consumed]) {
                    rest = split
                        .split_whitespace()
                        .map(str::to_string)
                        .chain(rest.drain(consumed..))
                        .collect();
                    continue;
                }
                consumed
            }
            "command" => {
                let consumed = 1 + skip_options(args, &NONE);
                if only_looks_up(&rest[1..consumed]) {
                    return Command {
                        argv: Vec::new(),
                        sudo,
                    };
                }
                consumed
            }
            "nice" => 1 + skip_options(args, &NICE),
            "time" => 1 + skip_options(args, &TIME),
            keyword if KEYWORDS.contains(&keyword) => 1,
            _ => break,
        };
        rest.drain(..consumed.min(rest.len()));
    }
    Command { argv: rest, sudo }
}

fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(crate) fn is_option(arg: &str) -> bool {
    arg.len() > 1 && arg.starts_with('-')
}

/// Counts the leading options, their values and a closing `--`.
fn skip_options(args: &[String], flags: &ValueFlags) -> usize {
    let mut iter = args.iter().enumerate();
    while let Some((at, arg)) = iter.next() {
        if arg == "--" {
            return at + 1;
        }
        if !is_option(arg) {
            return at;
        }
        if takes_separate_value(arg, flags) {
            iter.next();
        }
    }
    args.len()
}

fn takes_separate_value(arg: &str, flags: &ValueFlags) -> bool {
    if let Some(name) = arg.strip_prefix("--") {
        return !name.contains('=') && flags.long.contains(&name);
    }
    let cluster = &arg[1..];
    cluster
        .char_indices()
        .find(|&(_, c)| flags.short.contains(c))
        .is_some_and(|(at, c)| at + c.len_utf8() == cluster.len())
}

/// The value of `env -S`, which env splits into a new command line.
fn split_string(options: &[String]) -> Option<String> {
    let mut iter = options.iter();
    while let Some(arg) = iter.next() {
        if arg == "-S" || arg == "--split-string" {
            return iter.next().cloned();
        }
        if let Some(value) = arg.strip_prefix("--split-string=") {
            return Some(value.to_string());
        }
        if let Some(value) = arg.strip_prefix("-S").filter(|value| !value.is_empty()) {
            return Some(value.to_string());
        }
    }
    None
}

/// `command -v rm` and friends print where a command is instead of running it.
fn only_looks_up(options: &[String]) -> bool {
    options.iter().any(|arg| match arg.strip_prefix("--") {
        Some(long) => matches!(long, "search" | "query"),
        None => arg
            .chars()
            .skip(1)
            .any(|c| matches!(c, 'v' | 'V' | 'q' | 's')),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stripped(line: &str) -> (Vec<String>, bool) {
        let argv: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        let command = strip(&argv);
        (command.argv, command.sudo)
    }

    #[test]
    fn prefixes_are_removed() {
        let cases: &[(&str, &str, bool)] = &[
            ("rm -rf x", "rm -rf x", false),
            ("sudo rm -rf x", "rm -rf x", true),
            ("/usr/bin/sudo -u root -E -- rm x", "rm x", true),
            ("sudo -uroot rm x", "rm x", true),
            ("sudo -Eu root rm x", "rm x", true),
            ("sudo --user=root rm x", "rm x", true),
            ("sudo FOO=1 rm x", "rm x", true),
            ("doas -u root rm x", "rm x", true),
            ("env -i PATH=/bin FOO=bar rm x", "rm x", false),
            ("env -u HOME rm x", "rm x", false),
            ("FOO=1 BAR=2 rm x", "rm x", false),
            ("command rm x", "rm x", false),
            ("builtin rm x", "rm x", false),
            ("exec rm x", "rm x", false),
            ("nice -n 10 rm x", "rm x", false),
            ("nice -10 rm x", "rm x", false),
            ("time -p rm x", "rm x", false),
            ("nohup rm x", "rm x", false),
            ("and not rm x", "rm x", false),
            ("sudo env nice -n 5 nohup rm x", "rm x", true),
            ("command -v rm", "", false),
            ("sudo", "", true),
            ("rmdir x", "rmdir x", false),
        ];
        for (line, expected, sudo) in cases {
            let expected: Vec<String> = expected.split_whitespace().map(str::to_string).collect();
            assert_eq!(stripped(line), (expected, *sudo), "{line:?}");
        }
    }

    #[test]
    fn env_split_string_becomes_the_command() {
        let argv: Vec<String> = ["env", "-S", "rm -rf x", "y"].map(str::to_string).into();
        assert_eq!(strip(&argv).argv, ["rm", "-rf", "x", "y"]);
        let argv: Vec<String> = ["env", "--split-string=sudo rm x"]
            .map(str::to_string)
            .into();
        let command = strip(&argv);
        assert_eq!(
            (command.argv, command.sudo),
            (vec!["rm".into(), "x".into()], true)
        );
    }

    #[test]
    fn assignments_need_a_valid_name() {
        assert!(is_assignment("FOO=bar"));
        assert!(is_assignment("_x1="));
        assert!(!is_assignment("=bar"));
        assert!(!is_assignment("1x=bar"));
        assert!(!is_assignment("a-b=c"));
        assert!(!is_assignment("plain"));
    }
}
