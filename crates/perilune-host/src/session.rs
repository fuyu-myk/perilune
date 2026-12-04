use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::process::Child;
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use perilune_proto::{
    ClientMessage, CommandRecord, ExitStatus, HostMessage, MarkKey, PROTOCOL_VERSION,
    REFRESHABLE_ENV, SessionId, SessionInfo, SessionName, WinSize,
};
use perilune_pty::{Pty, PtySize};
use perilune_term::alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use perilune_term::alacritty_terminal::term::{Config as TermConfig, Osc52};
use perilune_term::alacritty_terminal::vte::ansi::Rgb;
use perilune_term::{
    Marker, OutputCapture, Screen, SnapshotOptions, TermSize, host_modes, sanitize_title,
};
use rustix::process::{Pid, Signal};
use tokio::sync::mpsc;

use crate::HostConfig;
use crate::connection::{ClientHandle, ConnId, accept_loop};
use crate::files::{RuntimeFiles, write_private};
use crate::local_names::LocalNames;
use crate::notify::Notifier;
use crate::shell_env::shell_command;
use crate::socket;

mod agents;
mod lagging;
mod owner;
mod queries;
mod size_reports;
#[cfg(test)]
mod tests;
mod typed;
mod viewers;

use agents::AgentWatch;
use owner::Owner;
use queries::Unanswered;
use typed::TypedCommand;
use viewers::Audience;

const SNAPSHOT_CHUNK: usize = 256 * 1024;
const SLOW_CLIENT_GRACE: Duration = Duration::from_secs(2);
const KILL_GRACE: Duration = Duration::from_secs(3);
const REPAINT_NUDGE: Duration = Duration::from_millis(50);
const EXIT_FLUSH: Duration = Duration::from_secs(1);

pub enum Event {
    Output(Vec<u8>),
    ShellExited(io::Result<std::process::ExitStatus>),
    Connected {
        conn: ConnId,
        handle: ClientHandle,
    },
    Message {
        conn: ConnId,
        message: ClientMessage,
    },
    Disconnected {
        conn: ConnId,
    },
    RestoreSize,
    ForceKill,
    DetachedCheck,
    FlushSync,
    AgentTick,
    /// No prompt came in time, so the startup command is typed anyway.
    TypeCommand,
    /// Time to look at viewers that fell behind.
    CatchUpViewers,
}

/// How long an ephemeral session waits for its first client.
const EPHEMERAL_GRACE: Duration = Duration::from_secs(30);

pub async fn run(config: HostConfig) -> Result<()> {
    let id = config.id.as_str();
    let socket_path = config.paths.socket_path(id);
    let listener = socket::bind(&socket_path)?;
    let bound = socket::bound(&socket_path);
    let _runtime_files = RuntimeFiles(vec![
        socket_path.clone(),
        config.paths.env_path(id),
        config.paths.host_log_path(id),
        config.paths.agent_status_path(id),
    ]);

    let command = shell_command(&config)?;
    let spawned = perilune_pty::spawn(&command, pty_size(config.size))
        .with_context(|| format!("could not start {:?}", command.program))?;
    let (events, mut inbox) = mpsc::channel(256);
    spawn_pty_reader(spawned.pty.reader()?, events.clone());
    let shell_pid = spawned.child.id();
    spawn_child_waiter(spawned.child, events.clone());
    let pty_input = spawn_pty_writer(spawned.pty.writer()?);
    tokio::spawn(accept_loop(listener, events.clone()));
    tokio::spawn(socket::keep(
        config.paths.clone(),
        socket_path,
        bound,
        events.clone(),
    ));

    crate::report_startup("ready");
    silence_stdio()?;

    let wait = typed::prompt_wait(crate::shell_env::marks_prompts(&config.command));
    let mut session = Session::new(config, spawned.pty, pty_input, shell_pid, events);
    session.became_detached();
    session.schedule_typed_command(wait);
    while let Some(event) = inbox.recv().await {
        if let Flow::Exit = session.handle(event).await {
            break;
        }
    }
    session.flush_clients().await;
    Ok(())
}

fn silence_stdio() -> Result<()> {
    let null = File::options().read(true).write(true).open("/dev/null")?;
    rustix::stdio::dup2_stdin(&null)?;
    rustix::stdio::dup2_stdout(&null)?;
    Ok(())
}

fn pty_size(size: WinSize) -> PtySize {
    PtySize {
        cols: size.cols,
        rows: size.rows,
        pixel_width: size.pixel_width,
        pixel_height: size.pixel_height,
    }
}

fn spawn_pty_reader(mut reader: File, events: mpsc::Sender<Event>) {
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    if events
                        .blocking_send(Event::Output(buffer[..n].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
}

fn spawn_child_waiter(mut child: Child, events: mpsc::Sender<Event>) {
    std::thread::spawn(move || {
        let status = child.wait();
        events.blocking_send(Event::ShellExited(status)).ok();
    });
}

fn spawn_pty_writer(mut writer: File) -> std_mpsc::Sender<Vec<u8>> {
    let (input, queue) = std_mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        while let Ok(bytes) = queue.recv() {
            if let Err(err) = writer.write_all(&bytes) {
                eprintln!("perilune-host: writing to the shell failed: {err}");
                break;
            }
        }
    });
    input
}

#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Vec<TermEvent>>>);

impl Listener {
    fn drain(&self) -> Vec<TermEvent> {
        std::mem::take(&mut *self.0.lock().expect("listener lock is never poisoned"))
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        self.0
            .lock()
            .expect("listener lock is never poisoned")
            .push(event);
    }
}

enum Flow {
    Continue,
    Exit,
}

struct RunningCommand {
    command: Option<String>,
    started: Instant,
    capture: OutputCapture,
}

struct Session {
    id: SessionId,
    name: Option<SessionName>,
    created_unix: u64,
    shell_pid: u32,
    /// The shell plugin has started a command with the key, so starts and ends without
    /// it are output, until the keyed shell is seen gone.
    keyed_mode: bool,
    colors: ([u8; 3], [u8; 3]),
    env_path: std::path::PathBuf,
    screen: Screen<Listener>,
    listener: Listener,
    pty: Pty,
    pty_input: std_mpsc::Sender<Vec<u8>>,
    size: WinSize,
    clients: HashMap<ConnId, ClientHandle>,
    /// The owner: it types, unless it lent control, and sets the size.
    attached: Option<ConnId>,
    owner: Owner,
    /// Whether the owner attached with a role, and so can read news of viewers.
    owner_hears: bool,
    unanswered: Unanswered,
    audience: Audience,
    cwd: Option<String>,
    title: Option<String>,
    running: Option<RunningCommand>,
    last_output: Option<String>,
    notifier: Notifier,
    detached_timeout: Option<Duration>,
    detached_at: Option<Instant>,
    sync_timer: bool,
    events: mpsc::Sender<Event>,
    agents: AgentWatch,
    ephemeral: bool,
    typed: TypedCommand,
    mark_key: Option<MarkKey>,
    local_names: LocalNames,
}

impl Session {
    fn new(
        config: HostConfig,
        pty: Pty,
        pty_input: std_mpsc::Sender<Vec<u8>>,
        shell_pid: u32,
        events: mpsc::Sender<Event>,
    ) -> Self {
        let listener = Listener::default();
        let term_config = TermConfig {
            scrolling_history: config.scrollback,
            kitty_keyboard: true,
            osc52: Osc52::CopyPaste,
            ..TermConfig::default()
        };
        let size = TermSize::new(config.size.cols.into(), config.size.rows.into());
        let agents = AgentWatch::new(
            config.agents.clone(),
            config.paths.agent_status_path(config.id.as_str()),
            config.paths.agent_history_path(),
        );
        Self {
            agents,
            typed: TypedCommand::new(config.typed_command),
            mark_key: config.mark_key,
            local_names: config.local_names,
            ephemeral: config.ephemeral,
            env_path: config.paths.env_path(config.id.as_str()),
            id: config.id,
            name: config.name,
            created_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs()),
            shell_pid,
            keyed_mode: false,
            colors: (config.foreground, config.background),
            screen: Screen::new(size, term_config, listener.clone()),
            listener,
            pty,
            pty_input,
            size: config.size,
            clients: HashMap::new(),
            attached: None,
            owner: Owner::default(),
            owner_hears: false,
            unanswered: Unanswered::default(),
            audience: Audience::default(),
            cwd: Some(config.cwd.display().to_string()),
            title: None,
            running: None,
            last_output: None,
            notifier: Notifier::new(config.notifications.0, config.notifications.1),
            // An ephemeral session nobody attaches to, as when its app died first, ends soon.
            detached_timeout: if config.ephemeral {
                Some(EPHEMERAL_GRACE)
            } else {
                config.detached_timeout
            },
            detached_at: None,
            sync_timer: false,
            events,
        }
    }

    async fn handle(&mut self, event: Event) -> Flow {
        match event {
            Event::Output(bytes) => self.on_output(bytes).await,
            Event::ShellExited(status) => {
                let status = exit_status(status);
                self.agents_after_exit(status.code);
                for handle in self.clients.values() {
                    handle.outbox.try_send(HostMessage::Exited(status)).ok();
                }
                return Flow::Exit;
            }
            Event::Connected { conn, handle } => {
                let welcome = HostMessage::Welcome {
                    version: PROTOCOL_VERSION,
                    info: self.info(),
                };
                handle.outbox.try_send(welcome).ok();
                self.clients.insert(conn, handle);
            }
            Event::Message { conn, message } => self.on_message(conn, message).await,
            Event::Disconnected { conn } => {
                self.clients.remove(&conn);
                if self.attached == Some(conn) {
                    self.became_detached();
                }
                self.viewer_left(conn);
            }
            Event::RestoreSize => self.apply_size(self.size),
            Event::ForceKill => self.signal_shell(Signal::KILL),
            Event::FlushSync => {
                self.sync_timer = false;
                if self.screen.flush_expired_sync() {
                    self.handle_term_events();
                }
                self.schedule_sync_flush();
            }
            Event::AgentTick => self.agents_tick(),
            Event::CatchUpViewers => self.catch_up_viewers(),
            Event::TypeCommand => {
                if let Some(keys) = self.typed.on_timeout() {
                    self.write_pty(keys);
                }
            }
            Event::DetachedCheck => {
                let expired =
                    self.detached_at
                        .zip(self.detached_timeout)
                        .is_some_and(|(since, timeout)| {
                            self.unattended() && since.elapsed() >= timeout
                        });
                if expired {
                    eprintln!(
                        "perilune-host: ending a session that stayed detached past its timeout"
                    );
                    self.kill();
                }
            }
        }
        self.flush_owner_news().await;
        Flow::Continue
    }

    async fn on_output(&mut self, bytes: Vec<u8>) {
        let mut finished = None;
        let mut notes = Vec::new();
        let mut agent_ended = None;
        let mut keys = None;
        let Self {
            screen,
            running,
            cwd,
            last_output,
            typed,
            mark_key,
            keyed_mode,
            local_names,
            ..
        } = self;
        // Once the shell plugin has started or ended a command with the key, starts and ends
        // without it are output for the rest of the session, which neither start, name nor
        // end a command: not those a running command prints, nor a background job's at the
        // prompt, nor those of a shell `exec` put in its place without the plugin. Shells
        // that never held the key are taken at their word, as before.
        let keyed = |key: &Option<String>| {
            mark_key
                .as_ref()
                .is_some_and(|ours| key.as_deref().is_some_and(|claimed| ours.matches(claimed)))
        };
        screen.feed(&bytes, |_, segment, marker| {
            if let Some(command) = running.as_mut() {
                command.capture.feed(segment);
            }
            if let Some(typed) = typed.on_marker(marker) {
                keys = Some(typed);
            }
            match marker {
                Some(Marker::CommandStart { command, key }) if keyed(key) || !*keyed_mode => {
                    *keyed_mode |= keyed(key);
                    *running = Some(RunningCommand {
                        command: command.clone(),
                        started: Instant::now(),
                        capture: OutputCapture::default(),
                    });
                }
                Some(Marker::CommandEnd { exit_code, key }) if keyed(key) || !*keyed_mode => {
                    *keyed_mode |= keyed(key);
                    agent_ended = Some(*exit_code);
                    if let Some(done) = running.take() {
                        *last_output = Some(done.capture.finish());
                        finished = Some(CommandRecord {
                            command: done.command,
                            exit_code: *exit_code,
                            duration_ms: done.started.elapsed().as_millis() as u64,
                        });
                    }
                }
                // The shell may still go by the name the machine had when it started.
                Some(Marker::WorkingDirectory { host, path }) if local_names.is_local(host) => {
                    *cwd = Some(path.clone());
                }
                Some(Marker::Notification { title, body }) => notes.push(match title {
                    Some(title) => format!("{title}: {body}"),
                    None => body.clone(),
                }),
                _ => {}
            }
        });
        if let Some(keys) = keys {
            self.write_pty(keys);
        }
        self.screen.flush_expired_sync();
        self.schedule_sync_flush();
        self.handle_term_events();
        self.agents_after_output(notes, agent_ended);
        self.send_viewers(|| HostMessage::Output(bytes.clone()));
        self.send_attached(HostMessage::Output(bytes)).await;
        if let Some(record) = finished {
            if self.attached.is_none() {
                let label = self
                    .name
                    .as_ref()
                    .map_or_else(|| self.id.to_string(), ToString::to_string);
                self.notifier.command_finished(&label, &record);
            }
            self.send_attached(HostMessage::CommandFinished(record))
                .await;
        }
    }

    /// Programs query the terminal. The owner answers, as a `Reply` while a viewer types
    /// (light or dark aside); with no owner, or one gone without answering, the host
    /// answers from its model. Viewers never answer, so each query gets one reply.
    fn handle_term_events(&mut self) {
        for event in self.listener.drain() {
            match event {
                TermEvent::Title(title) => {
                    self.title = Some(sanitize_title(&title));
                    self.agents_after_title();
                }
                TermEvent::ResetTitle => {
                    self.title = None;
                    self.agents_after_title();
                }
                TermEvent::Bell => self.agents_after_bell(),
                TermEvent::PtyWrite(text) => self.answer_query(text.into_bytes()),
                TermEvent::ColorRequest(index, format) => {
                    let [r, g, b] =
                        queries::queried_color(self.colors, self.screen.term().colors(), index);
                    self.answer_query(format(Rgb { r, g, b }).into_bytes());
                }
                TermEvent::ColorSchemeRequest => self.answer_color_scheme(),
                TermEvent::SizeReportRequest => self.report_size(self.size),
                // The host has no clipboard: with no owner to ask, it is empty.
                TermEvent::ClipboardLoad(_, format) => self.answer_query(format("").into_bytes()),
                TermEvent::TextAreaSizeRequest(format) => {
                    let reply = format(self.window_size());
                    self.answer_query(reply.into_bytes());
                }
                _ => {}
            }
        }
    }

    async fn on_message(&mut self, conn: ConnId, message: ClientMessage) {
        if !self.heard(conn, &message) {
            return;
        }
        let viewer = self.audience.is_viewer(conn);
        let is_attached = self.attached == Some(conn);
        if is_attached {
            self.owner_sent(&message);
        }
        // The owner's keys wait while a viewer types in its place.
        let types = (is_attached && !self.audience.lent()) || viewer;
        match message {
            ClientMessage::Hello { .. } => {}
            ClientMessage::Attach(request) => self.attach_as(conn, None, request).await,
            ClientMessage::AttachAs {
                owner,
                take,
                request,
            } => self.attach_as(conn, Some((owner, take)), request).await,
            ClientMessage::Input(bytes) if types => {
                self.write_pty(bytes);
                self.agents_after_input();
            }
            ClientMessage::Resize(size) if is_attached => self.set_size(size.clamped()),
            ClientMessage::Reply(bytes) if is_attached => {
                self.write_pty(host_modes::confirmed(bytes, *self.screen.term().mode()))
            }
            ClientMessage::Detach if is_attached => self.became_detached(),
            ClientMessage::Detach if viewer => self.viewer_detached(conn),
            ClientMessage::Input(_)
            | ClientMessage::Resize(_)
            | ClientMessage::Detach
            | ClientMessage::Reply(_) => {}
            ClientMessage::QueryViewers => {
                self.reply(conn, HostMessage::Viewers(self.audience.list()));
            }
            message @ (ClientMessage::GrantControl(_)
            | ClientMessage::TakeControl
            | ClientMessage::DisconnectViewer(_)) => self.on_owner_message(conn, message),
            ClientMessage::Type { group, bytes } => {
                let holder = self.pty.foreground_group();
                let reply = if group.is_some_and(|group| holder != Some(group)) {
                    HostMessage::Error("the agent no longer holds the terminal".into())
                } else if self.audience.lent() && !self.audience.holds_control(conn) {
                    HostMessage::Error("a viewer has control of the session".into())
                } else {
                    self.write_pty(bytes);
                    self.agents_after_input();
                    HostMessage::Typed
                };
                self.reply(conn, reply);
            }
            ClientMessage::Rename(name) => {
                self.name = name;
                self.reply(conn, HostMessage::Info(self.info()));
            }
            ClientMessage::Kill => self.kill(),
            ClientMessage::QueryInfo => self.reply(conn, HostMessage::Info(self.info())),
            ClientMessage::Peek => {
                let snapshot = self.screen.grid_snapshot();
                let reply = if snapshot.len() + 1024 > perilune_proto::MAX_FRAME_LEN {
                    HostMessage::Error("the screen is too large to preview".into())
                } else {
                    HostMessage::Screen {
                        size: self.size,
                        snapshot,
                    }
                };
                self.reply(conn, reply);
            }
            ClientMessage::QueryLastOutput => {
                let text = self.last_output.as_deref().map(fitting_tail);
                self.reply(conn, HostMessage::LastOutput(text));
            }
            ClientMessage::QueryMarkKey => {
                self.reply(conn, HostMessage::MarkKey(self.mark_key.clone()));
            }
            ClientMessage::QueryLocalNames => {
                let names = self.local_names.list();
                self.reply(conn, HostMessage::LocalNames(names));
            }
        }
    }

    /// The screen as escape sequences that redraw it, with the title.
    fn snapshot(&mut self, scrollback: bool) -> Vec<u8> {
        self.screen.flush_sync();
        self.handle_term_events();
        let mut snapshot = self.screen.snapshot(SnapshotOptions { scrollback });
        if let Some(title) = &self.title {
            snapshot.extend_from_slice(format!("\x1b]2;{title}\x1b\\").as_bytes());
        }
        snapshot
    }

    /// Full-screen programs redraw themselves when the size changes, so shrink by
    /// a row and restore it shortly after to catch state the snapshot cannot carry.
    fn nudge_repaint(&mut self) {
        let shrunk = WinSize {
            rows: self.size.rows.saturating_sub(1).max(1),
            ..self.size
        };
        if let Err(err) = self.pty.resize(pty_size(shrunk)) {
            eprintln!("perilune-host: nudge resize failed: {err}");
            return;
        }
        self.report_size(shrunk);
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::time::sleep(REPAINT_NUDGE).await;
            events.send(Event::RestoreSize).await.ok();
        });
    }

    fn apply_size(&mut self, size: WinSize) {
        if let Err(err) = self.pty.resize(pty_size(size)) {
            eprintln!("perilune-host: resize failed: {err}");
        }
        self.report_size(size);
        self.screen
            .resize(TermSize::new(size.cols.into(), size.rows.into()));
        let (cell_width, cell_height) = size.cell_pixels();
        self.screen.set_cell_size(cell_width, cell_height);
    }

    fn window_size(&self) -> WindowSize {
        let cell = |pixels: u16, cells: u16| pixels.checked_div(cells).unwrap_or(0);
        WindowSize {
            num_lines: self.size.rows,
            num_cols: self.size.cols,
            cell_width: cell(self.size.pixel_width, self.size.cols),
            cell_height: cell(self.size.pixel_height, self.size.rows),
        }
    }

    fn write_env_file(&self, env: &[(String, String)]) {
        let mut contents = Vec::new();
        for (key, value) in env {
            if REFRESHABLE_ENV.contains(&key.as_str()) && !value.contains('\0') {
                contents.extend_from_slice(format!("{key}={value}\0").as_bytes());
            }
        }
        if let Err(err) = write_private(&self.env_path, &contents) {
            eprintln!("perilune-host: could not write the environment file: {err}");
        }
    }

    fn write_pty(&self, bytes: Vec<u8>) {
        if self.pty_input.send(bytes).is_err() {
            eprintln!("perilune-host: the shell input stream is closed");
        }
    }

    fn kill(&mut self) {
        self.signal_shell(Signal::HUP);
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::time::sleep(KILL_GRACE).await;
            events.send(Event::ForceKill).await.ok();
        });
    }

    fn signal_shell(&self, signal: Signal) {
        let Some(pid) = Pid::from_raw(self.shell_pid as i32) else {
            return;
        };
        if let Err(err) = rustix::process::kill_process_group(pid, signal)
            && err != rustix::io::Errno::SRCH
        {
            eprintln!("perilune-host: signalling the shell failed: {err}");
        }
    }

    fn reply(&self, conn: ConnId, message: HostMessage) {
        if let Some(handle) = self.clients.get(&conn) {
            handle.outbox.try_send(message).ok();
        }
    }

    /// Sends to the attached client, applying backpressure for a short while
    /// before giving up on a client that stopped reading.
    async fn send_attached(&mut self, message: HostMessage) {
        let Some(conn) = self.attached else { return };
        let Some(handle) = self.clients.get(&conn) else {
            return;
        };
        let delivered = match handle.outbox.try_send(message) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(message)) => {
                tokio::time::timeout(SLOW_CLIENT_GRACE, handle.outbox.send(message))
                    .await
                    .is_ok_and(|sent| sent.is_ok())
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        };
        if !delivered {
            eprintln!("perilune-host: detaching a client that stopped reading");
            self.clients.remove(&conn);
            self.became_detached();
        }
    }

    /// Types the startup command after a while, should the shell never mark a prompt.
    fn schedule_typed_command(&self, wait: Duration) {
        if !self.typed.is_pending() {
            return;
        }
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            events.send(Event::TypeCommand).await.ok();
        });
    }

    /// A synchronized update that never ends would hide output until more arrives, so
    /// the screen model is flushed at the update's deadline.
    fn schedule_sync_flush(&mut self) {
        let Some(deadline) = self.screen.sync_deadline() else {
            return;
        };
        if self.sync_timer {
            return;
        }
        self.sync_timer = true;
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(deadline.into()).await;
            events.send(Event::FlushSync).await.ok();
        });
    }

    /// Starts the optional countdown that ends sessions nobody comes back to. An
    /// ephemeral session ends as soon as the client it had leaves.
    fn became_detached(&mut self) {
        self.answer_for_lost_owner();
        self.take_back_control();
        self.owner_hears = false;
        let had_client = self.attached.take().is_some();
        if self.ephemeral && had_client {
            self.kill();
            return;
        }
        self.start_detached_countdown();
    }

    async fn flush_clients(&mut self) {
        let waits: Vec<_> = self
            .clients
            .drain()
            .map(|(_, handle)| handle.flushed)
            .collect();
        for flushed in waits {
            tokio::time::timeout(EXIT_FLUSH, flushed).await.ok();
        }
    }

    fn info(&self) -> SessionInfo {
        SessionInfo {
            id: self.id,
            name: self.name.clone(),
            host_pid: std::process::id(),
            shell_pid: self.shell_pid,
            cwd: self.cwd.clone(),
            title: self.title.clone(),
            created_unix: self.created_unix,
            attached: self.attached.is_some(),
            foreground: self.foreground_job(),
        }
    }

    fn foreground_job(&self) -> Option<String> {
        let group = self.pty.foreground_group()?;
        (group != self.shell_pid as i32).then(|| perilune_pty::process_name(group))?
    }
}

/// The newest part of a capture that still fits in one frame.
fn fitting_tail(text: &str) -> String {
    const LIMIT: usize = perilune_proto::MAX_FRAME_LEN - 4096;
    if text.len() <= LIMIT {
        return text.to_owned();
    }
    let mut start = text.len() - LIMIT;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

fn exit_status(status: io::Result<std::process::ExitStatus>) -> ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    match status {
        Ok(status) => ExitStatus {
            code: status.code(),
            signal: status.signal(),
        },
        Err(_) => ExitStatus {
            code: None,
            signal: None,
        },
    }
}
