use perilune_proto::AgentState;

use super::*;
use crate::agents::fixtures::{
    conversation, elsewhere, finished, in_session, session_id, subagent,
};

const NOW: u64 = 1000;

#[test]
fn each_kind_of_agent_offers_what_can_be_done_to_it() {
    let session = in_session(AgentState::Working);
    assert_eq!(
        available(Target::Agent(&session, None), false, NOW),
        [
            Action::Interrupt,
            Action::Message,
            Action::Stop,
            Action::Open
        ]
    );
    assert_eq!(
        available(Target::Agent(&elsewhere(), None), false, NOW),
        [Action::Stop]
    );
    let found = conversation(Vec::new());
    assert_eq!(
        available(Target::Agent(&finished("claude"), Some(&found)), true, NOW),
        [Action::Resume, Action::Open]
    );
    assert_eq!(
        available(Target::Agent(&finished("codex"), Some(&found)), false, NOW),
        [Action::Resume],
        "Codex conversations are read and resumed too"
    );
    assert_eq!(
        available(Target::Agent(&finished("aider"), Some(&found)), false, NOW),
        [],
        "a harness whose conversations are not read"
    );
    assert_eq!(
        available(Target::Agent(&finished("claude"), None), false, NOW),
        []
    );
}

#[test]
fn subagents_can_be_stopped_or_messaged_while_running_and_resumed_when_done() {
    let parent = in_session(AgentState::Working);
    let running = subagent("a1", true, false, NOW);
    let done = subagent("a2", true, true, NOW);
    assert_eq!(
        available(
            Target::Sub {
                parent: &parent,
                agent: &running
            },
            false,
            NOW
        ),
        [Action::Stop, Action::Message, Action::Open]
    );
    assert_eq!(
        available(
            Target::Sub {
                parent: &parent,
                agent: &done
            },
            false,
            NOW
        ),
        [Action::Resume, Action::Open]
    );
    assert_eq!(
        available(
            Target::Sub {
                parent: &elsewhere(),
                agent: &running
            },
            false,
            NOW
        ),
        []
    );
}

#[test]
fn stopping_an_agent_in_a_session_signals_its_group_after_asking() {
    let session = in_session(AgentState::Working);
    let Start::Confirm { question, op } = start(Action::Stop, Target::Agent(&session, None), None)
    else {
        panic!("stopping asks first");
    };
    assert!(question.contains("claude in parser"), "{question}");
    assert_eq!(
        op,
        Op::Stop {
            pid: 4321,
            group: true,
            check: Check::Session(session_id()),
            done: "Stopped claude in parser.".into(),
        }
    );
}

#[test]
fn agents_elsewhere_are_stopped_alone_and_checked_first() {
    let Start::Confirm { op, .. } = start(Action::Stop, Target::Agent(&elsewhere(), None), None)
    else {
        panic!("stopping asks first");
    };
    assert!(matches!(
        op,
        Op::Stop {
            pid: 777,
            group: false,
            check: Check::Started(50),
            ..
        }
    ));
}

#[test]
fn interrupting_sends_the_agents_own_key() {
    let session = in_session(AgentState::Working);
    assert_eq!(
        start(Action::Interrupt, Target::Agent(&session, None), None),
        Start::Run(Op::Keys {
            session: session_id(),
            group: Some(4321),
            bytes: vec![0x1b],
            done: "Interrupted claude in parser.".into(),
        })
    );
}

#[test]
fn a_foreground_subagent_stops_by_interrupting_its_parent() {
    let parent = in_session(AgentState::Working);
    let agent = subagent("a1", false, false, NOW);
    let Start::Confirm { question, op } = start(
        Action::Stop,
        Target::Sub {
            parent: &parent,
            agent: &agent,
        },
        None,
    ) else {
        panic!("stopping asks first");
    };
    assert!(question.contains("interrupts that turn"), "{question}");
    assert!(matches!(op, Op::Keys { bytes, .. } if bytes == [0x1b]));
}

#[test]
fn a_background_subagent_is_stopped_by_asking_its_parent() {
    let parent = in_session(AgentState::Working);
    let agent = subagent("a1", true, false, NOW);
    let Start::Confirm { question, op } = start(
        Action::Stop,
        Target::Sub {
            parent: &parent,
            agent: &agent,
        },
        None,
    ) else {
        panic!("stopping asks first");
    };
    let Op::Say { text, .. } = op else {
        panic!("a message to the parent");
    };
    assert!(text.contains("agent id a1"), "{text}");
    assert!(question.contains(&text), "the exact text is shown first");
}

#[test]
fn messages_are_one_line_with_nothing_that_acts_as_a_key() {
    let session = in_session(AgentState::Waiting);
    let Start::Compose(mut compose) = start(Action::Message, Target::Agent(&session, None), None)
    else {
        panic!("a message is written first");
    };
    compose.text = "check \x1b[2Jthe\nlogs\x1b".into();
    assert_eq!(
        compose.op(),
        Op::Say {
            session: session_id(),
            group: Some(4321),
            text: "check the logs".into(),
            done: "Sent.".into(),
        }
    );
}

#[test]
fn messages_and_resumes_for_subagents_go_through_the_parent() {
    let parent = in_session(AgentState::Working);
    let agent = subagent("a1", true, true, NOW);
    let Start::Compose(mut compose) = start(
        Action::Resume,
        Target::Sub {
            parent: &parent,
            agent: &agent,
        },
        None,
    ) else {
        panic!("a resume can carry instructions");
    };
    assert!(
        compose.prompt.contains("through claude"),
        "{}",
        compose.prompt
    );
    let Op::Say { text, .. } = compose.op() else {
        panic!("a message to the parent");
    };
    assert_eq!(
        text,
        "Resume your subagent \"Find the parser\" (agent id a1) and have it carry on where it left off"
    );
    compose.text = "add tests".into();
    let Op::Say { text, .. } = compose.op() else {
        panic!("a message to the parent");
    };
    assert!(text.ends_with("carry on with this: add tests"), "{text}");
}

#[test]
fn finished_conversations_resume_by_id_in_their_folder() {
    let found = conversation(Vec::new());
    let Start::Confirm { question, op } = start(
        Action::Resume,
        Target::Agent(&finished("claude"), Some(&found)),
        Some(&found),
    ) else {
        panic!("resuming names the conversation first");
    };
    assert!(question.contains("cb5c-37"), "{question}");
    assert_eq!(
        op,
        Op::Resume {
            cwd: "/work/perilune".into(),
            command: perilune_client::Harness::Claude
                .resume_command("cb5c-37")
                .expect("a plain id"),
        }
    );
}

#[test]
fn a_codex_conversation_resumes_with_codex() {
    let found = Conversation {
        harness: perilune_client::Harness::Codex,
        ..conversation(Vec::new())
    };
    let Start::Confirm { question, op } = start(
        Action::Resume,
        Target::Agent(&finished("codex"), Some(&found)),
        Some(&found),
    ) else {
        panic!("resuming names the conversation first");
    };
    assert!(question.contains("Codex session cb5c-37"), "{question}");
    assert_eq!(
        op,
        Op::Resume {
            cwd: "/work/perilune".into(),
            command: perilune_client::Harness::Codex
                .resume_command("cb5c-37")
                .expect("a plain id"),
        }
    );
}

#[test]
fn a_subagents_description_cannot_act_as_keys() {
    let parent = in_session(AgentState::Working);
    let mut agent = subagent("a1", true, false, NOW);
    agent.description = Some("look\r/clear\r\x1b[Z\"done".into());
    let Start::Confirm { op, .. } = start(
        Action::Stop,
        Target::Sub {
            parent: &parent,
            agent: &agent,
        },
        None,
    ) else {
        panic!("stopping asks first");
    };
    let Op::Say { text, group, .. } = op else {
        panic!("a message to the parent");
    };
    assert!(!text.chars().any(char::is_control), "{text:?}");
    assert!(text.contains("\"look /clear 'done\""), "{text:?}");
    assert_eq!(
        group,
        Some(4321),
        "only while the parent holds the terminal"
    );
}

#[test]
fn signals_never_reach_init_or_every_process() {
    for pid in [-1, 0, 1] {
        assert!(signal(pid, false).is_err());
        assert!(signal(pid, true).is_err());
    }
}
