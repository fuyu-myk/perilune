//! What the panel can do to an agent, and doing it. Perilune only types into its own
//! sessions and signals processes; Claude Code gives no handle on a subagent, so asking
//! one to stop, take a message or resume goes through its parent as a message.

use std::thread;
use std::time::Duration;

use perilune_client::Connection;
use perilune_client::claude::Subagent;
use perilune_config::Paths;
use perilune_proto::SessionId;
use perilune_safety::text::strip;
use rustix::process::{Pid, Signal, kill_process, kill_process_group};

use super::conversation::{Conversation, SubState, resumable, sub_state};
use super::{Entry, InSession};

/// Lets an agent's input box take the text before Enter submits it; sent together, some
/// read the Enter as part of a paste.
const BEFORE_ENTER: Duration = Duration::from_millis(80);
const ESC: u8 = 0x1b;
const CTRL_C: u8 = 0x03;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Interrupt,
    Message,
    Stop,
    Resume,
    Open,
}

impl Action {
    pub const ALL: [Action; 5] = [
        Action::Interrupt,
        Action::Message,
        Action::Stop,
        Action::Resume,
        Action::Open,
    ];

    pub fn key(self) -> char {
        match self {
            Action::Interrupt => 'i',
            Action::Message => 'm',
            Action::Stop => 'x',
            Action::Resume => 'r',
            Action::Open => 'o',
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Interrupt => "Interrupt",
            Action::Message => "Message",
            Action::Stop => "Stop",
            Action::Resume => "Resume",
            Action::Open => "Open",
        }
    }

    pub fn from_key(key: char) -> Option<Action> {
        Action::ALL.into_iter().find(|action| action.key() == key)
    }
}

/// What the selection stands for.
#[derive(Clone, Copy)]
pub enum Target<'a> {
    Agent(&'a Entry, Option<&'a Conversation>),
    Sub {
        parent: &'a Entry,
        agent: &'a Subagent,
    },
}

/// Something to do once confirmed or composed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Keys typed into a session, such as Esc to interrupt.
    Keys {
        session: SessionId,
        bytes: Vec<u8>,
        done: String,
    },
    /// A line typed into a session and submitted.
    Say {
        session: SessionId,
        text: String,
        done: String,
    },
    /// SIGTERM to an agent: its process group in a session, the process alone elsewhere,
    /// once it is checked to be the same process that was listed.
    Stop {
        pid: i32,
        group: bool,
        started_unix: Option<u64>,
        done: String,
    },
    /// A conversation resumed in a new session.
    Resume {
        cwd: String,
        id: String,
    },
    Open,
}

/// What starting an action leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    Run(Op),
    Confirm { question: String, op: Op },
    Compose(Compose),
    Unavailable(String),
}

/// A message being written, and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compose {
    pub prompt: String,
    pub session: SessionId,
    pub relay: Option<Relay>,
    pub text: String,
}

/// A request for a subagent, made to its parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relay {
    pub resume: bool,
    pub description: String,
    pub id: String,
}

impl Compose {
    /// What is typed into the session for `text`.
    pub fn op(&self) -> Op {
        let text = one_line(&self.text);
        let (said, done) = match &self.relay {
            None => (text, "Sent.".to_owned()),
            Some(relay) if relay.resume => {
                let then = if text.is_empty() {
                    "carry on where it left off".to_owned()
                } else {
                    format!("carry on with this: {text}")
                };
                (
                    format!(
                        "Resume your subagent \"{}\" (agent id {}) and have it {then}",
                        relay.description, relay.id
                    ),
                    "Asked its parent to resume it.".to_owned(),
                )
            }
            Some(relay) => (
                format!(
                    "Send this message to your subagent \"{}\" (agent id {}): {text}",
                    relay.description, relay.id
                ),
                "Asked its parent to pass the message on.".to_owned(),
            ),
        };
        Op::Say {
            session: self.session,
            text: said,
            done,
        }
    }
}

/// Typed text as one line without anything that could act as a key.
fn one_line(text: &str) -> String {
    text.split(['\n', '\r'])
        .map(|line| strip(&line.replace('\t', " ")))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned()
}

pub fn available(target: Target, live: bool, now_unix: u64) -> Vec<Action> {
    match target {
        Target::Agent(Entry::Session(_), _) => vec![
            Action::Interrupt,
            Action::Message,
            Action::Stop,
            Action::Open,
        ],
        Target::Agent(Entry::Elsewhere(_), _) => vec![Action::Stop],
        Target::Agent(Entry::Finished(run), conversation) => {
            let mut actions = Vec::new();
            if conversation.is_some() && resumable(&run.program) && run.cwd.is_some() {
                actions.push(Action::Resume);
            }
            if live {
                actions.push(Action::Open);
            }
            actions
        }
        Target::Sub {
            parent: Entry::Session(_),
            agent,
        } => match sub_state(agent, now_unix) {
            SubState::Done => vec![Action::Resume, Action::Open],
            SubState::Working | SubState::Quiet => {
                vec![Action::Stop, Action::Message, Action::Open]
            }
        },
        Target::Sub { .. } => Vec::new(),
    }
}

fn interrupt_key(program: &str) -> u8 {
    if program == "aider" { CTRL_C } else { ESC }
}

fn described(agent: &Subagent) -> String {
    agent
        .description
        .clone()
        .or_else(|| agent.kind.clone())
        .unwrap_or_else(|| agent.id.clone())
}

/// How an action on `target` begins.
pub fn start(action: Action, target: Target, conversation: Option<&Conversation>) -> Start {
    match (action, target) {
        (Action::Open, _) => Start::Run(Op::Open),
        (_, Target::Agent(Entry::Session(agent), _)) => on_session(action, agent),
        (Action::Stop, Target::Agent(Entry::Elsewhere(agent), _)) => {
            let app = agent.agent.app.as_deref().unwrap_or("another app");
            Start::Confirm {
                question: format!(
                    "Stop {} running in {app} (process {})? It is sent SIGTERM.",
                    agent.agent.program, agent.agent.pid
                ),
                op: Op::Stop {
                    pid: agent.agent.pid,
                    group: false,
                    started_unix: Some(agent.agent.started_unix),
                    done: format!("Stopped {}.", agent.agent.program),
                },
            }
        }
        (Action::Resume, Target::Agent(Entry::Finished(run), _)) => {
            match (run.cwd.clone(), conversation) {
                (Some(cwd), Some(conversation)) => Start::Run(Op::Resume {
                    cwd,
                    id: conversation.id.clone(),
                }),
                _ => Start::Unavailable("Its conversation was not found.".into()),
            }
        }
        (
            _,
            Target::Sub {
                parent: Entry::Session(parent),
                agent,
            },
        ) => on_subagent(action, parent, agent),
        _ => Start::Unavailable(format!("{} is not possible here.", action.label())),
    }
}

fn on_session(action: Action, agent: &InSession) -> Start {
    let session = agent.session.id;
    let name = format!("{} in {}", agent.status.program, agent.session.label());
    match action {
        Action::Interrupt => Start::Run(Op::Keys {
            session,
            bytes: vec![interrupt_key(&agent.status.program)],
            done: format!("Interrupted {name}."),
        }),
        Action::Message => Start::Compose(Compose {
            prompt: format!("Message for {name}: "),
            session,
            relay: None,
            text: String::new(),
        }),
        Action::Stop => match agent.status.pid {
            Some(pid) => Start::Confirm {
                question: format!("Stop {name}? Its processes are sent SIGTERM."),
                op: Op::Stop {
                    pid,
                    group: true,
                    started_unix: None,
                    done: format!("Stopped {name}."),
                },
            },
            None => Start::Unavailable(
                "This session's host predates stopping agents; restart the session.".into(),
            ),
        },
        Action::Resume | Action::Open => Start::Run(Op::Open),
    }
}

fn on_subagent(action: Action, parent: &InSession, agent: &Subagent) -> Start {
    let session = parent.session.id;
    let parent_name = parent.status.program.clone();
    let name = described(agent);
    let relay = |resume| Relay {
        resume,
        description: name.clone(),
        id: agent.id.clone(),
    };
    match action {
        Action::Stop if !agent.background => Start::Confirm {
            question: format!(
                "\"{name}\" runs inside {parent_name}'s turn, so stopping it interrupts that turn. Interrupt {parent_name}?"
            ),
            op: Op::Keys {
                session,
                bytes: vec![interrupt_key(&parent.status.program)],
                done: format!("Interrupted {parent_name}."),
            },
        },
        Action::Stop => {
            let text = format!(
                "Stop your subagent \"{name}\" (agent id {}) now, and tell me what it had done.",
                agent.id
            );
            Start::Confirm {
                question: format!("Ask {parent_name} to stop it? It is sent: {text}"),
                op: Op::Say {
                    session,
                    text,
                    done: format!("Asked {parent_name} to stop it."),
                },
            }
        }
        Action::Message => Start::Compose(Compose {
            prompt: format!("Message for \"{name}\", through {parent_name}: "),
            session,
            relay: Some(relay(false)),
            text: String::new(),
        }),
        Action::Resume => Start::Compose(Compose {
            prompt: format!("Resume \"{name}\" through {parent_name}, with (optional): "),
            session,
            relay: Some(relay(true)),
            text: String::new(),
        }),
        Action::Interrupt | Action::Open => Start::Run(Op::Open),
    }
}

/// What came of running an op.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Note(String),
    /// A session to show: opened in Perilune or attached here.
    Show(SessionId),
}

pub fn run(paths: &Paths, op: &Op) -> Outcome {
    match op {
        Op::Keys {
            session,
            bytes,
            done,
        } => typed(paths, *session, &[bytes], done),
        Op::Say {
            session,
            text,
            done,
        } => typed(paths, *session, &[text.as_bytes(), b"\r"], done),
        Op::Stop {
            pid,
            group,
            started_unix,
            done,
        } => {
            let same =
                started_unix.is_none_or(|started| perilune_client::still_running(*pid, started));
            if !same {
                return Outcome::Note("It has already exited.".into());
            }
            match signal(*pid, *group) {
                Ok(()) => Outcome::Note(done.clone()),
                Err(err) => Outcome::Note(format!("Could not stop it: {err}")),
            }
        }
        Op::Resume { cwd, id } => match resume(paths, cwd, id) {
            Ok(session) => Outcome::Show(session),
            Err(err) => Outcome::Note(format!("Could not resume it: {err:#}")),
        },
        Op::Open => Outcome::Note(String::new()),
    }
}

/// Types each part into the session, pausing between them.
fn typed(paths: &Paths, session: SessionId, parts: &[&[u8]], done: &str) -> Outcome {
    let sent = Connection::open(paths, session).and_then(|mut connection| {
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                thread::sleep(BEFORE_ENTER);
            }
            connection.type_bytes(part)?;
        }
        Ok(())
    });
    match sent {
        Ok(()) => Outcome::Note(done.to_owned()),
        Err(err) => Outcome::Note(format!("Could not reach the session: {err}")),
    }
}

fn signal(pid: i32, group: bool) -> rustix::io::Result<()> {
    // Never init, every process, or this one's own group.
    let Some(pid) = Some(pid).filter(|pid| *pid > 1).and_then(Pid::from_raw) else {
        return Err(rustix::io::Errno::INVAL);
    };
    if group {
        kill_process_group(pid, Signal::TERM)
    } else {
        kill_process(pid, Signal::TERM)
    }
}

/// A new session in `cwd` whose shell is given `claude --resume <id>`, so the session
/// stays once the agent exits. Ids are plain letters, digits and dashes, so need no quoting.
fn resume(paths: &Paths, cwd: &str, id: &str) -> anyhow::Result<SessionId> {
    anyhow::ensure!(
        id.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
        "the conversation id is not plain"
    );
    let session = crate::sessions::spawn_shell(paths, Some(cwd.into()))?;
    Connection::open(paths, session)?.type_bytes(format!("claude --resume {id}\r").as_bytes())?;
    Ok(session)
}

#[cfg(test)]
mod tests;
