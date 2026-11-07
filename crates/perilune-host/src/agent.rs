//! Which agent runs in a session and what it is doing, read from what passes through
//! the terminal, so no agent needs to know about Perilune.

use std::time::{Duration, Instant};

use perilune_proto::{AgentState, AgentStatus};

/// Output stops this long before an agent counts as waiting.
const QUIET: Duration = Duration::from_millis(2500);
/// Output this soon after a keystroke is the agent echoing it, not working.
const ECHO: Duration = Duration::from_millis(500);
/// How long to wait for the shell to report an exit code once the agent has left.
const EXIT_GRACE: Duration = Duration::from_secs(2);
const LAST_LINES: usize = 5;
const MAX_LINE_CHARS: usize = 200;
/// Programs that run agents written as scripts, whose own name says nothing.
const INTERPRETERS: &[&str] = &["node", "bun", "deno", "ruby"];

/// A moment, both for measuring and for showing.
#[derive(Debug, Clone, Copy)]
pub struct At {
    pub instant: Instant,
    pub unix: u64,
}

/// The agent a process is, by the names it goes by: its process name, the program it was
/// started as and, for an interpreter, the script it runs.
pub fn agent_name(process: &str, args: &[String], programs: &[String]) -> Option<String> {
    let base = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
    let mut names = vec![base(process)];
    names.extend(args.first().map(|first| base(first)));
    let interpreted = names
        .iter()
        .any(|name| INTERPRETERS.contains(&name.as_str()) || name.starts_with("python"));
    if interpreted && let Some(script) = args.iter().skip(1).find(|arg| !arg.starts_with('-')) {
        let script = base(script);
        let stem = script.split('.').next().unwrap_or_default().to_owned();
        names.push(stem);
    }
    programs
        .iter()
        .find(|program| names.iter().any(|name| name.eq_ignore_ascii_case(program)))
        .cloned()
}

/// An agent that has exited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub program: String,
    pub task: Option<String>,
    pub cwd: Option<String>,
    pub started_unix: u64,
    pub ended_unix: u64,
    pub exit_code: Option<i32>,
    pub last_lines: Vec<String>,
}

#[derive(Debug)]
struct Running {
    program: String,
    group: i32,
    cwd: Option<String>,
    started_unix: u64,
    state: AgentState,
    since_unix: u64,
    last_output: Instant,
    last_input: Option<Instant>,
    /// A bell or notification came since the last keystroke.
    signalled: bool,
    task: Option<String>,
    message: Option<String>,
    last_lines: Vec<String>,
    /// When the agent left the foreground, while the exit code is awaited.
    left: Option<Instant>,
}

#[derive(Debug, Default)]
pub struct Tracker {
    running: Option<Running>,
    /// A foreground job already found not to be an agent.
    checked: Option<i32>,
}

impl Tracker {
    pub fn status(&self) -> Option<AgentStatus> {
        let running = self.running.as_ref()?;
        Some(AgentStatus {
            program: running.program.clone(),
            state: running.state,
            task: running.task.clone(),
            message: running.message.clone(),
            cwd: running.cwd.clone(),
            started_unix: running.started_unix,
            since_unix: running.since_unix,
        })
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Follows the job in the foreground. `identify` names the agent a job is, and is only
    /// asked about jobs not seen before. Returns whether the status changed.
    pub fn foreground(
        &mut self,
        group: Option<i32>,
        at: At,
        cwd: Option<&str>,
        identify: impl FnOnce(i32) -> Option<String>,
    ) -> bool {
        if let Some(running) = self.running.as_mut() {
            if group == Some(running.group) {
                running.left = None;
            } else if running.left.is_none() {
                running.left = Some(at.instant);
            }
            return false;
        }
        let Some(group) = group.filter(|group| self.checked != Some(*group)) else {
            return false;
        };
        let Some(program) = identify(group) else {
            self.checked = Some(group);
            return false;
        };
        self.checked = None;
        self.running = Some(Running {
            program,
            group,
            cwd: cwd.map(str::to_owned),
            started_unix: at.unix,
            state: AgentState::Working,
            since_unix: at.unix,
            last_output: at.instant,
            last_input: None,
            signalled: false,
            task: None,
            message: None,
            last_lines: Vec::new(),
            left: None,
        });
        true
    }

    pub fn output(&mut self, at: At) -> bool {
        let Some(running) = self.running.as_mut() else {
            return false;
        };
        let echo = running
            .last_input
            .is_some_and(|input| at.instant.duration_since(input) < ECHO);
        if running.signalled || running.left.is_some() || echo {
            return false;
        }
        running.last_output = at.instant;
        running.set(AgentState::Working, at)
    }

    /// A keystroke answers whatever the agent asked for.
    pub fn input(&mut self, at: At) -> bool {
        let Some(running) = self.running.as_mut() else {
            return false;
        };
        running.last_input = Some(at.instant);
        if !running.signalled {
            return false;
        }
        running.signalled = false;
        running.message = None;
        running.set(AgentState::Waiting, at)
    }

    /// A bell or notification. Returns true when the agent newly needs input.
    pub fn signal(
        &mut self,
        message: Option<String>,
        at: At,
        lines: impl FnOnce() -> Vec<String>,
    ) -> bool {
        let Some(running) = self.running.as_mut() else {
            return false;
        };
        running.signalled = true;
        if message.is_some() {
            running.message = message;
        }
        running.last_lines = trimmed(lines());
        running.set(AgentState::NeedsInput, at)
    }

    pub fn title(&mut self, title: Option<&str>) -> bool {
        let Some(running) = self.running.as_mut() else {
            return false;
        };
        let task = title
            .map(task_from_title)
            .filter(|task| !task.is_empty() && !task.eq_ignore_ascii_case(&running.program));
        if task == running.task {
            return false;
        }
        running.task = task;
        true
    }

    /// Settles a quiet agent and ends one gone too long without an exit code. Returns
    /// whether the status changed, and the agent if it ended.
    pub fn tick(
        &mut self,
        at: At,
        lines: impl FnOnce() -> Vec<String>,
    ) -> (bool, Option<Finished>) {
        let Some(running) = self.running.as_mut() else {
            return (false, None);
        };
        if running
            .left
            .is_some_and(|left| at.instant.duration_since(left) >= EXIT_GRACE)
        {
            return (true, self.finish(None, at));
        }
        let quiet = at.instant.duration_since(running.last_output) >= QUIET;
        if running.state != AgentState::Working || !quiet {
            return (false, None);
        }
        running.last_lines = trimmed(lines());
        let state = if running.signalled {
            AgentState::NeedsInput
        } else {
            AgentState::Waiting
        };
        (running.set(state, at), None)
    }

    /// The shell reports the command that ran the agent has ended.
    pub fn command_ended(&mut self, exit_code: Option<i32>, at: At) -> Option<Finished> {
        self.finish(exit_code, at)
    }

    fn finish(&mut self, exit_code: Option<i32>, at: At) -> Option<Finished> {
        let running = self.running.take()?;
        Some(Finished {
            program: running.program,
            task: running.task,
            cwd: running.cwd,
            started_unix: running.started_unix,
            ended_unix: at.unix,
            exit_code,
            last_lines: running.last_lines,
        })
    }
}

impl Running {
    fn set(&mut self, state: AgentState, at: At) -> bool {
        if self.state == state {
            return false;
        }
        self.state = state;
        self.since_unix = at.unix;
        true
    }
}

/// Titles often lead with a spinner or status glyph, which is not part of the task.
fn task_from_title(title: &str) -> String {
    title
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim()
        .chars()
        .take(MAX_LINE_CHARS)
        .collect()
}

/// The last few non-blank lines, shortened.
fn trimmed(lines: Vec<String>) -> Vec<String> {
    let kept: Vec<String> = lines
        .into_iter()
        .map(|line| line.trim().chars().take(MAX_LINE_CHARS).collect::<String>())
        .filter(|line| !line.is_empty())
        .collect();
    kept[kept.len().saturating_sub(LAST_LINES)..].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn programs() -> Vec<String> {
        ["claude", "gemini", "aider"].map(str::to_owned).to_vec()
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn agents_are_known_by_name_or_by_the_script_an_interpreter_runs() {
        let programs = programs();
        assert_eq!(
            agent_name("claude", &args(&["claude"]), &programs).as_deref(),
            Some("claude")
        );
        assert_eq!(
            agent_name(
                "node",
                &args(&["node", "/opt/homebrew/bin/gemini", "-p"]),
                &programs
            )
            .as_deref(),
            Some("gemini")
        );
        assert_eq!(
            agent_name(
                "python3.12",
                &args(&["python3.12", "-m", "/x/aider.py"]),
                &programs
            )
            .as_deref(),
            Some("aider")
        );
        assert_eq!(
            agent_name("vim", &args(&["vim", "claude"]), &programs),
            None
        );
        assert_eq!(
            agent_name("node", &args(&["node", "server.js"]), &programs),
            None
        );
    }

    struct Clock {
        start: Instant,
    }

    impl Clock {
        fn at(&self, millis: u64) -> At {
            At {
                instant: self.start + Duration::from_millis(millis),
                unix: 1_000 + millis / 1000,
            }
        }
    }

    fn started() -> (Tracker, Clock) {
        let clock = Clock {
            start: Instant::now(),
        };
        let mut tracker = Tracker::default();
        assert!(
            tracker.foreground(Some(42), clock.at(0), Some("/work"), |_| Some(
                "claude".into()
            ))
        );
        (tracker, clock)
    }

    fn state(tracker: &Tracker) -> Option<AgentState> {
        tracker.status().map(|status| status.state)
    }

    fn screen() -> Vec<String> {
        vec!["".into(), "> Done. Tests pass.".into(), "  ".into()]
    }

    #[test]
    fn output_then_quiet_moves_from_working_to_waiting() {
        let (mut tracker, clock) = started();
        assert_eq!(state(&tracker), Some(AgentState::Working));
        tracker.output(clock.at(1_000));
        assert!(!tracker.tick(clock.at(2_000), screen).0);
        assert!(tracker.tick(clock.at(3_600), screen).0);
        assert_eq!(state(&tracker), Some(AgentState::Waiting));
        assert!(tracker.output(clock.at(5_000)));
        assert_eq!(state(&tracker), Some(AgentState::Working));
    }

    #[test]
    fn a_bell_needs_input_until_you_type_and_echo_is_not_work() {
        let (mut tracker, clock) = started();
        assert!(tracker.signal(Some("Allow edit?".into()), clock.at(500), screen));
        let status = tracker.status().unwrap();
        assert_eq!(status.state, AgentState::NeedsInput);
        assert_eq!(status.message.as_deref(), Some("Allow edit?"));
        assert!(!tracker.output(clock.at(600)), "redraws do not answer it");
        assert!(tracker.input(clock.at(1_000)));
        assert_eq!(state(&tracker), Some(AgentState::Waiting));
        assert!(!tracker.output(clock.at(1_200)), "echo of the keystroke");
        assert!(tracker.output(clock.at(2_000)));
        assert_eq!(state(&tracker), Some(AgentState::Working));
    }

    #[test]
    fn leaving_the_foreground_finishes_with_the_shells_exit_code_or_after_a_grace() {
        let (mut tracker, clock) = started();
        tracker.title(Some("✳ Fix the flaky test"));
        tracker.signal(None, clock.at(1_000), screen);
        assert!(!tracker.foreground(Some(7), clock.at(2_000), None, |_| None));
        let finished = tracker.command_ended(Some(0), clock.at(2_100)).unwrap();
        assert_eq!(finished.exit_code, Some(0));
        assert_eq!(finished.task.as_deref(), Some("Fix the flaky test"));
        assert_eq!(finished.last_lines, ["> Done. Tests pass."]);
        assert!(!tracker.is_running());

        let (mut tracker, clock) = started();
        tracker.foreground(None, clock.at(1_000), None, |_| None);
        assert_eq!(tracker.tick(clock.at(2_500), screen).1, None);
        let (_, finished) = tracker.tick(clock.at(3_100), screen);
        assert_eq!(finished.unwrap().exit_code, None);
    }

    #[test]
    fn jobs_found_not_to_be_agents_are_not_asked_about_again() {
        let clock = Clock {
            start: Instant::now(),
        };
        let mut tracker = Tracker::default();
        let mut asked = 0;
        for _ in 0..3 {
            tracker.foreground(Some(9), clock.at(0), None, |_| {
                asked += 1;
                None
            });
        }
        assert_eq!(asked, 1);
        assert!(tracker.status().is_none());
    }

    #[test]
    fn titles_lose_their_spinners_and_the_bare_program_name() {
        let (mut tracker, _) = started();
        assert!(tracker.title(Some("⠋ Refactor the parser")));
        assert_eq!(
            tracker.status().unwrap().task.as_deref(),
            Some("Refactor the parser")
        );
        assert!(tracker.title(Some("claude")));
        assert_eq!(tracker.status().unwrap().task, None);
    }
}
