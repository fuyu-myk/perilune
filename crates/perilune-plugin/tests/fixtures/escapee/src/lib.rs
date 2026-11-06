//! A plugin whose commands each try something the sandbox must refuse or stop.

use std::fs;
use std::hint::black_box;
use std::net::TcpStream;
use std::thread;
use std::time::Duration;

use perilune::plugin::host;
use perilune::plugin::types::HookKind;

wit_bindgen::generate!({
    path: "../../../wit",
    world: "plugin",
});

const COMMANDS: [&str; 14] = [
    "read", "write", "list", "exec", "env", "wasi-env", "spin", "sleep", "alloc", "connect",
    "history", "settings", "escapes", "panic",
];

struct Escapee;

impl Guest for Escapee {
    fn describe() -> Description {
        Description {
            segments: vec!["probe".into()],
            commands: COMMANDS.map(String::from).to_vec(),
            hooks: vec![HookKind::Prompt, HookKind::Preexec],
        }
    }

    fn segment(_name: String, request: SegmentRequest) -> Option<Vec<Styled>> {
        Some(vec![Styled {
            text: format!("probe\x1b]0;pwned\x07 {}", request.cwd),
            style: Some("bold\x1b[31m".into()),
        }])
    }

    fn command(name: String, request: CommandRequest) -> CommandOutput {
        let arg = |index: usize| request.args.get(index).cloned().unwrap_or_default();
        match name.as_str() {
            "read" => outcome(fs::read_to_string(arg(0))),
            "write" => outcome(fs::write(arg(0), "planted").map(|()| String::new())),
            "list" => outcome(fs::read_dir(arg(0)).map(|entries| {
                entries
                    .filter_map(|entry| Some(entry.ok()?.file_name().to_string_lossy().into()))
                    .collect::<Vec<String>>()
                    .join("\n")
            })),
            "exec" => {
                let rest = request.args.get(1..).unwrap_or_default();
                host::run(&arg(0), rest).unwrap_or_else(failure)
            }
            "env" => host::env(&arg(0)).map_or_else(|| failure("unset".into()), success),
            "wasi-env" => success(format!(
                "{} {}",
                std::env::vars().count(),
                std::env::args().count()
            )),
            "spin" => {
                let mut count = 0u64;
                loop {
                    count = black_box(count.wrapping_add(1));
                }
            }
            "sleep" => {
                thread::sleep(Duration::MAX);
                success("woke up".into())
            }
            "alloc" => {
                let mut hoard = Vec::new();
                loop {
                    hoard.push(vec![1u8; 1 << 20]);
                    black_box(&hoard);
                }
            }
            "connect" => outcome(TcpStream::connect(arg(0)).map(|_| String::new())),
            "history" => host::history_recent(arg(0).parse().unwrap_or(10))
                .map_or_else(failure, |lines| success(lines.join("\n"))),
            "settings" => success(
                host::settings()
                    .iter()
                    .map(|(key, value)| format!("{key}={value}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            "escapes" => success("clean\x1b]52;c;cHduZWQ=\x07\x1b[2J\nsecond\u{202e} line".into()),
            "panic" => panic!("the guest gave up"),
            _ => failure(format!("unknown command {name}")),
        }
    }

    fn hook(event: HookEvent) {
        let command = event.command.unwrap_or_default();
        host::log(&format!(
            "{:?} in {} ran [{command}]\x1b[2J",
            event.kind, event.cwd
        ));
    }
}

fn outcome(result: std::io::Result<String>) -> CommandOutput {
    result.map_or_else(|err| failure(err.to_string()), success)
}

fn success(stdout: String) -> CommandOutput {
    CommandOutput {
        stdout,
        stderr: String::new(),
        status: 0,
    }
}

fn failure(stderr: String) -> CommandOutput {
    CommandOutput {
        stdout: String::new(),
        stderr,
        status: 1,
    }
}

export!(Escapee);
