//! Keeps the session's agent status current from what the session already sees: the
//! foreground job, output, keystrokes, bells, notifications and the shell's exit codes.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use perilune_client::claude;
use perilune_config::AgentsConfig;
use perilune_prompt::Head;
use perilune_proto::AgentRun;

use super::{Event, Session};
use crate::agent::{At, Finished, Tracker};
use crate::agent_files::{record_run, write_status};

/// How often a running agent is looked at, to notice it going quiet or exiting.
const TICK: Duration = Duration::from_secs(1);
/// Output checks the foreground job at most this often.
const CHECK_GAP: Duration = Duration::from_millis(500);

pub(super) struct AgentWatch {
    tracker: Tracker,
    config: AgentsConfig,
    status_path: PathBuf,
    history_path: PathBuf,
    last_check: Option<Instant>,
    ticking: bool,
}

impl AgentWatch {
    pub(super) fn new(config: AgentsConfig, status_path: PathBuf, history_path: PathBuf) -> Self {
        Self {
            tracker: Tracker::default(),
            config,
            status_path,
            history_path,
            last_check: None,
            ticking: false,
        }
    }
}

fn now() -> At {
    At {
        instant: Instant::now(),
        unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()),
    }
}

impl Session {
    /// After output: notices an agent starting, keeps it working, and takes in the
    /// notifications and exit code the output carried.
    pub(super) fn agents_after_output(&mut self, notes: Vec<String>, ended: Option<Option<i32>>) {
        let at = now();
        let mut changed = self.check_foreground(at, false);
        changed |= self.agents.tracker.output(at);
        for note in notes {
            changed |= self.agent_signal(Some(note), at);
        }
        if let Some(exit_code) = ended
            && let Some(finished) = self.agents.tracker.command_ended(exit_code, at)
        {
            self.agent_finished(finished);
            changed = true;
        }
        if changed {
            self.publish_agent();
        }
        self.schedule_agent_tick();
    }

    /// A session started on an agent ends with it.
    pub(super) fn agents_after_exit(&mut self, exit_code: Option<i32>) {
        if let Some(finished) = self.agents.tracker.command_ended(exit_code, now()) {
            self.agent_finished(finished);
            self.publish_agent();
        }
    }

    pub(super) fn agents_after_input(&mut self) {
        if self.agents.tracker.input(now()) {
            self.publish_agent();
        }
    }

    pub(super) fn agents_after_bell(&mut self) {
        if self.agent_signal(None, now()) {
            self.publish_agent();
        }
    }

    pub(super) fn agents_after_title(&mut self) {
        if self.agents.tracker.title(self.title.as_deref()) {
            self.publish_agent();
        }
    }

    pub(super) fn agents_tick(&mut self) {
        self.agents.ticking = false;
        let at = now();
        let mut changed = self.check_foreground(at, true);
        self.agents
            .tracker
            .conversation(|program, pid| conversation_of(claude::home().as_deref(), program, pid));
        let Self { agents, screen, .. } = self;
        let (settled, finished) = agents.tracker.tick(at, || screen.visible_lines());
        changed |= settled;
        if let Some(finished) = finished {
            self.agent_finished(finished);
        }
        if changed {
            self.publish_agent();
        }
        self.schedule_agent_tick();
    }

    fn check_foreground(&mut self, at: At, always: bool) -> bool {
        let recent = self
            .agents
            .last_check
            .is_some_and(|last| at.instant.duration_since(last) < CHECK_GAP);
        if recent && !always {
            // Output too soon after the last look still gets one once the gap has passed,
            // or an agent that starts and goes quiet would never be seen.
            self.spawn_agent_tick(CHECK_GAP);
            return false;
        }
        self.agents.last_check = Some(at.instant);
        let group = self.pty.foreground_group();
        let AgentWatch {
            tracker, config, ..
        } = &mut self.agents;
        let started = tracker.foreground(group, at, self.cwd.as_deref(), |group| {
            let name = perilune_pty::process_name(group)?;
            let args = perilune_pty::process_args(group).unwrap_or_default();
            config.program_of(&name, &args).map(str::to_owned)
        });
        // The agent may have set its title before it was recognised.
        if started {
            tracker.title(self.title.as_deref());
        }
        started
    }

    /// Returns whether the status changed; notifies when the agent newly needs input
    /// while nobody is attached.
    fn agent_signal(&mut self, message: Option<String>, at: At) -> bool {
        let Self { agents, screen, .. } = self;
        let wanted = agents
            .tracker
            .signal(message, at, || screen.visible_lines());
        if wanted && self.attached.is_none() && self.agents.config.notify_needs_input {
            let status = self.agents.tracker.status();
            let program = status.as_ref().map_or("An agent", |status| &status.program);
            let detail = status
                .as_ref()
                .and_then(|status| status.message.clone().or_else(|| status.task.clone()))
                .unwrap_or_default();
            let title = format!("{program} needs you in {}", self.label());
            self.notifier.agent(&title, &detail);
        }
        wanted
    }

    fn agent_finished(&mut self, finished: Finished) {
        let run = AgentRun {
            branch: finished.cwd.as_deref().and_then(branch_of),
            program: finished.program,
            session: self.id.to_string(),
            session_name: self.name.as_ref().map(ToString::to_string),
            task: finished.task,
            cwd: finished.cwd,
            started_unix: finished.started_unix,
            ended_unix: finished.ended_unix,
            exit_code: finished.exit_code,
            last_lines: finished.last_lines,
            conversation: finished.conversation,
        };
        let keep = Duration::from_secs(u64::from(self.agents.config.history_hours) * 3600);
        let recorded = self
            .agents
            .history_path
            .parent()
            .map_or(Ok(()), perilune_config::ensure_private_dir)
            .map_err(std::io::Error::other)
            .and_then(|()| record_run(&self.agents.history_path, &run, keep));
        if let Err(err) = recorded {
            eprintln!("perilune-host: could not record a finished agent: {err}");
        }
        if self.attached.is_none() && self.agents.config.notify_finished {
            let outcome = match run.exit_code {
                Some(0) | None => "finished",
                Some(_) => "failed",
            };
            let title = format!("{} {outcome} in {}", run.program, self.label());
            self.notifier
                .agent(&title, run.task.as_deref().unwrap_or_default());
        }
    }

    fn publish_agent(&self) {
        let status = self.agents.tracker.status();
        write_status(&self.agents.status_path, status.as_ref());
    }

    fn schedule_agent_tick(&mut self) {
        if self.agents.tracker.is_running() {
            self.spawn_agent_tick(TICK);
        }
    }

    fn spawn_agent_tick(&mut self, after: Duration) {
        if self.agents.ticking {
            return;
        }
        self.agents.ticking = true;
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            events.send(Event::AgentTick).await.ok();
        });
    }

    fn label(&self) -> String {
        self.name
            .as_ref()
            .map_or_else(|| self.id.to_string(), ToString::to_string)
    }
}

/// The conversation a running Claude Code process is in, from the session file it keeps.
fn conversation_of(home: Option<&Path>, program: &str, pid: i32) -> Option<String> {
    if program != claude::PROGRAM {
        return None;
    }
    claude::session_of(home?, pid, 0).map(|session| session.id)
}

/// The branch, or the commit when detached, of the repository holding `cwd`.
fn branch_of(cwd: &str) -> Option<String> {
    let repo = perilune_prompt::find_repo(Path::new(cwd))?;
    match perilune_prompt::read_head(&repo.git_dir).ok()? {
        Head::Branch(name) | Head::Unborn(name) | Head::Detached(name) => Some(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_code_is_asked_which_conversation_it_is_in() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("sessions")).unwrap();
        std::fs::write(
            home.path().join("sessions/42.json"),
            r#"{"pid":42,"sessionId":"abc-123"}"#,
        )
        .unwrap();
        let asked = |program, pid| conversation_of(Some(home.path()), program, pid);
        assert_eq!(asked("claude", 42).as_deref(), Some("abc-123"));
        assert_eq!(asked("codex", 42), None);
        assert_eq!(asked("claude", 7), None);
        assert_eq!(conversation_of(None, "claude", 42), None);
    }
}
