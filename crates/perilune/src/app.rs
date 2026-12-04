//! Application state and the message loop.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use iced::widget::pane_grid;
use iced::{Element, Size, Subscription, Task, event, keyboard, time, window};
use perilune_client::{SpawnOptions, default_shell};
use perilune_config::{
    AppAction, Chord, Config, ConfigWatcher, CursorShape, Paths, Rgb, Theme, Variant,
};
use perilune_proto::{SessionId, WinSize};
use perilune_render::FontSpec;
use perilune_term::alacritty_terminal::term::{Config as TermConfig, Osc52};
use perilune_term::alacritty_terminal::vte::ansi::{CursorShape as TermCursorShape, CursorStyle};

use crate::colors::RenderPalette;
use crate::events::{self, AppEvent};
use crate::identity;
use crate::layout::SavedWindow;
use crate::overlay::Overlay;
use crate::pane::{Origin, Pane, PaneId, StartOptions};
use crate::terminal_view::Pointer;
use crate::workspace::WindowState;

const BLINK_INTERVAL: Duration = Duration::from_millis(530);
/// How often agents in open tabs are looked at, and the sidebar refreshed.

#[derive(Debug, Clone)]
pub enum Message {
    Event(AppEvent),
    Keyboard(window::Id, keyboard::Event),
    Window(window::Id, window::Event),
    WindowOpened(window::Id),
    ScaleFactor(window::Id, f32),
    /// A window that opened gets its tabs, or the quick terminal its pane.
    FillWindow(window::Id),
    SystemTheme(iced::theme::Mode),
    PaneClicked(window::Id, pane_grid::Pane),
    PaneResized(window::Id, pane_grid::ResizeEvent),
    PaneDragged(window::Id, pane_grid::DragEvent),
    CloseTab(window::Id, usize),
    Action(window::Id, AppAction),
    GridResized {
        pane: PaneId,
        columns: u16,
        rows: u16,
        bounds: Size,
    },
    Pointer(PaneId, Pointer),
    PointerLeft(PaneId),
    Block(PaneId, crate::blocks::BlockMessage),
    TypeText(PaneId, String),
    Composing(PaneId, bool),
    Paste(PaneId, Option<String>),
    /// The answer to a program's read of the clipboard.
    ClipboardAnswer(PaneId, String),
    Overlay(window::Id, crate::overlay::OverlayMessage),
    Settings(crate::settings::SettingsMessage),
    TitlebarHeight(window::Id, f32),
    TabPressed(window::Id, usize),
    TabReleased(window::Id),
    TabPointer(window::Id, crate::tab_drag::TabPointer),
    Tabs(window::Id, crate::tab_edit::TabMessage),
    LastOutput(window::Id, Result<Option<String>, String>),
    Reconnect(PaneId, crate::remote_view::ReconnectAction),
    Redraw,
    Blink,
    DismissNotice,
    /// Time to see whether an automatic update check is due.
    UpdateTick,
    UpdateChecked(Result<crate::updates::check::Version, String>),
    AgentsTick,
    AgentsLoaded(Option<Arc<crate::agents::Shown>>),
    /// The hosts `~/.ssh/config` names, for the palettes that asked.
    HostsLoaded(Vec<perilune_proto::HostAlias>),
    AgentStatuses(crate::agents::Statuses),
    OpenAgent(window::Id, SessionId),
    CloseFloating(window::Id),
    Files(window::Id, crate::files::FilesMessage),
    Quick(crate::quick::QuickMessage),
    Access(crate::a11y::AccessMessage),
}

pub struct App {
    pub paths: Paths,
    /// The copy of perilune-host and peri that sessions start from.
    pub binaries: Option<crate::binaries::Binaries>,
    pub config: Config,
    pub theme: Theme,
    pub palette: RenderPalette,
    pub shared_palette: Arc<RwLock<RenderPalette>>,
    pub triggers: crate::triggers::SharedRules,
    pub iced_theme: iced::Theme,
    pub system_variant: Variant,
    pub font: FontSpec,
    /// The terminal's family, for widgets that should match it.
    pub widget_font: iced::Font,
    pub font_delta: f32,
    pub bindings: BTreeMap<Chord, AppAction>,
    pub windows: BTreeMap<window::Id, WindowState>,
    pub panes: HashMap<PaneId, Pane>,
    pub next_pane: PaneId,
    pub overlays: HashMap<window::Id, Overlay>,
    pub notice: Option<crate::dialog::Notice>,
    pub blink_on: bool,
    pub composing: Option<PaneId>,
    pub option_held: (bool, bool),
    pub pending_restore: VecDeque<SavedWindow>,
    pub pending_adopt: VecDeque<crate::lifecycle::Adopted>,
    pub live_at_launch: Vec<SessionId>,
    pub last_notification: Option<std::time::Instant>,
    pub trigger_gap: crate::triggers::alert::TriggerGap,
    /// Secure Keyboard Entry, held on while the setting asks and a window is in front.
    pub secure_input: perilune_macos::SecureInput,
    pub abandoned: HashMap<PaneId, crate::lifecycle::Abandoned>,
    pub hovered_link: Option<(PaneId, String)>,
    pub settings: Option<crate::settings::SettingsWindow>,
    pub menu: Option<crate::menu::MenuBar>,
    pub agents: crate::agents::AgentsState,
    pub last_focused: Option<window::Id>,
    pub tab_drag: Option<crate::tab_drag::TabDrag>,
    /// The last click on a tab, which a second one soon after makes a double click.
    pub last_tab_click: Option<crate::tab_drag::TabClick>,
    /// The tab the tab menu now showing was opened for.
    pub tab_menu_for: Option<crate::tab_menu::MenuFor>,
    /// The modifier keys held, for clicks that select in the files sidebar.
    pub modifiers: keyboard::Modifiers,
    pub file_icons: crate::files::icons::Icons,
    pub file_names: crate::files::icons::Associations,
    /// The selection the files context menu now showing was opened for.
    pub files_menu_for: Option<crate::files::actions::MenuFor>,
    /// Each sidebar's revision when the watched folders were last worked out.
    pub files_watch_key: Vec<(window::Id, u64)>,
    pub files_watcher: Option<crate::files::watch::Watcher>,
    pub quick: crate::quick::QuickTerminal,
    pub remote: crate::remote_tab::RemoteState,
    /// The app in front when the quick terminal came down, which gets the keyboard back.
    pub quick_previous: Option<perilune_macos::ForegroundApp>,
    /// The quick terminal's saved tabs, until it first opens.
    pub pending_quick: Option<SavedWindow>,
    pub shortcut: Option<crate::hotkey::GlobalShortcut>,
    /// PATH for new sessions, from the login shell.
    pub login_path: crate::login_path::LoginPath,
    pub a11y: crate::a11y::A11y,
    pub updates: crate::updates::Updates,
    _watcher: Option<ConfigWatcher>,
}

pub fn boot() -> (App, Task<Message>) {
    let paths = match Paths::discover() {
        Ok(paths) => paths,
        Err(err) => {
            eprintln!("perilune: {err}");
            std::process::exit(1);
        }
    };
    let login_path = crate::login_path::LoginPath::start();
    let (config, notice) = match Config::load_reporting(&paths) {
        Ok(loaded) => {
            let notice = loaded.notice().map(Into::into);
            (loaded.config, notice)
        }
        Err(err) => (
            Config::default(),
            Some(format!("Using default settings: {err}").into()),
        ),
    };
    let watcher = ConfigWatcher::spawn(paths.clone(), |result| {
        events::send(AppEvent::ConfigChanged(
            result.map(Box::new).map_err(|err| err.to_string()),
        ));
    });
    let theme = config
        .theme_for(Variant::Dark, &paths)
        .unwrap_or_else(|_| Theme::default_dark());
    let palette = RenderPalette::from_theme(&theme);
    let file_icons = crate::files::icons::Icons::new(&palette);
    let mut app = App {
        font: font_spec(&config, 0.0),
        widget_font: perilune_render::widget_font(&config.app.font_family),
        bindings: config.keys.app_bindings(),
        iced_theme: crate::chrome::iced_theme(&theme),
        shared_palette: Arc::new(RwLock::new(palette.clone())),
        triggers: crate::triggers::SharedRules::new(&config.triggers),
        palette,
        theme,
        system_variant: Variant::Dark,
        font_delta: 0.0,
        windows: BTreeMap::new(),
        panes: HashMap::new(),
        next_pane: 1,
        overlays: HashMap::new(),
        notice,
        blink_on: true,
        composing: None,
        option_held: (false, false),
        pending_restore: VecDeque::new(),
        pending_adopt: VecDeque::new(),
        live_at_launch: Vec::new(),
        last_notification: None,
        trigger_gap: Default::default(),
        secure_input: perilune_macos::SecureInput::default(),
        agents: crate::agents::AgentsState::default(),
        abandoned: HashMap::new(),
        hovered_link: None,
        settings: None,
        menu: None,
        last_focused: None,
        tab_drag: None,
        last_tab_click: None,
        tab_menu_for: None,
        modifiers: keyboard::Modifiers::default(),
        file_icons,
        file_names: crate::files::icons::Associations::load(),
        files_menu_for: None,
        files_watch_key: Vec::new(),
        files_watcher: None,
        quick: crate::quick::QuickTerminal::default(),
        remote: crate::remote_tab::RemoteState::default(),
        quick_previous: None,
        pending_quick: None,
        shortcut: None,
        login_path,
        a11y: crate::a11y::A11y::default(),
        updates: crate::updates::Updates::load(&paths),
        _watcher: watcher
            .map_err(|err| eprintln!("perilune: config changes will need a restart: {err}"))
            .ok(),
        binaries: crate::binaries::Binaries::install(&paths),
        paths,
        config,
    };
    app.load_layout();
    #[cfg(debug_assertions)]
    crate::drive::listen();
    let open = app.open_window();
    let quick = app.sync_quick_terminal();
    let updates = app.check_for_updates(false);
    (
        app,
        Task::batch([
            open,
            quick,
            updates,
            iced::system::theme().map(Message::SystemTheme),
        ]),
    )
}

fn font_spec(config: &Config, delta: f32) -> FontSpec {
    FontSpec {
        family: config.app.font_family.clone(),
        size: (config.app.font_size + delta).clamp(6.0, 72.0),
        line_height: config.app.line_height,
        ligatures: config.app.ligatures,
    }
}

impl App {
    pub fn open_window(&mut self) -> Task<Message> {
        let (id, opened) = window::open(identity::apply(window::Settings {
            size: Size::new(960.0, 640.0),
            min_size: Some(Size::new(320.0, 200.0)),
            exit_on_close_request: false,
            visible: !crate::a11y::ATTACH_BEFORE_SHOWING,
            transparent: cfg!(target_os = "macos") || self.config.app.opacity < 1.0,
            platform_specific: crate::glass::content_under_titlebar(),
            ..window::Settings::default()
        }));
        self.windows.insert(id, WindowState::new());
        self.refresh_cells();
        opened.map(Message::WindowOpened)
    }

    pub fn title(&self, window: window::Id) -> String {
        if self.is_settings_window(window) {
            return "Settings".to_owned();
        }
        // The tab's title, not the floating pane's over it.
        let label = self
            .windows
            .get(&window)
            .and_then(WindowState::active_tab)
            .map(|tab| crate::tab_bar::title(self, tab));
        match label {
            Some(label) => format!("{label} · Perilune"),
            None => "Perilune".to_owned(),
        }
    }

    pub fn theme(&self, _window: window::Id) -> iced::Theme {
        self.iced_theme.clone()
    }

    /// Windows clear to transparent; each view paints its own background, so glass can
    /// show through where the theme background is translucent.
    pub fn style(&self, theme: &iced::Theme) -> iced::theme::Style {
        iced::theme::Style {
            background_color: iced::Color::TRANSPARENT,
            text_color: theme.palette().text,
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            events::subscription().map(Message::Event),
            event::listen_with(|event, status, window| match (event, status) {
                (iced::Event::Keyboard(event), event::Status::Ignored) => {
                    Some(Message::Keyboard(window, event))
                }
                (iced::Event::Keyboard(event @ keyboard::Event::KeyReleased { .. }), _) => {
                    Some(Message::Keyboard(window, event))
                }
                (
                    iced::Event::Keyboard(
                        event @ keyboard::Event::KeyPressed {
                            key: keyboard::Key::Named(keyboard::key::Named::Escape),
                            ..
                        },
                    ),
                    _,
                ) => Some(Message::Keyboard(window, event)),
                _ => None,
            }),
            window::events().map(|(id, event)| Message::Window(id, event)),
            iced::system::theme_changes().map(Message::SystemTheme),
        ];
        subscriptions.push(event::listen_with(crate::tab_drag::releases));
        subscriptions.push(self.agent_subscriptions());
        subscriptions.push(crate::remote_view::ticks(self));
        subscriptions.push(crate::a11y::subscription(self));
        subscriptions.push(crate::updates::subscription(self));
        if self.tab_drag.is_some() {
            subscriptions.push(event::listen_with(crate::tab_drag::moves));
        }
        let dragging_rows = self.windows.values().any(|state| {
            state
                .files
                .as_ref()
                .is_some_and(crate::files::FilesPanel::is_dragging)
        });
        if dragging_rows {
            subscriptions.push(event::listen_with(crate::files::view::drag_events));
        }
        if self.config.app.cursor.blink && self.windows.values().any(|window| window.focused) {
            subscriptions.push(time::every(BLINK_INTERVAL).map(|_| Message::Blink));
        }
        Subscription::batch(subscriptions)
    }

    pub fn view(&self, window: window::Id) -> Element<'_, Message> {
        match &self.settings {
            Some(settings) if settings.id == window => {
                crate::settings::window_view(self, &settings.state)
            }
            _ => crate::chrome::window_view(self, window),
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        crate::a11y::note(self, &message);
        let task = Task::batch([self.dispatch(message), self.follow_tuis()]);
        self.drop_stale_popovers();
        self.clear_seen_marks();
        crate::a11y::follow(self);
        // An open files sidebar follows its window's focused pane wherever that moved.
        if self.windows.values().any(|state| state.files.is_some()) || self.files_watcher.is_some()
        {
            let follow = self.follow_files();
            self.watch_files();
            return Task::batch([task, follow]);
        }
        task
    }

    fn dispatch(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Event(event) => self.on_event(event),
            Message::Keyboard(window, event) => self.on_keyboard(window, event),
            Message::Window(window, event) => self.on_window_event(window, event),
            Message::WindowOpened(window) => {
                if self.menu.is_none() {
                    self.menu = crate::menu::MenuBar::install(&self.bindings);
                }
                let scale = window::scale_factor(window)
                    .map(move |scale| Message::ScaleFactor(window, scale));
                let chrome = Task::batch([
                    crate::glass::set(window, crate::glass::Backdrop::of(&self.config)),
                    crate::glass::appearance(window, self.dark()),
                    crate::glass::measure_titlebar(window),
                ]);
                // The window fills once its scale and title bar are known, so its panes start,
                // and sessions reattach, at the size it lays them out at. One closed as it
                // opened goes on to the next at once.
                let fill = Task::done(Message::FillWindow(window));
                let (before, then) = if self.windows.contains_key(&window) {
                    (Task::batch([scale, chrome]).chain(fill), Task::none())
                } else {
                    (Task::none(), fill)
                };
                crate::a11y::opened(self, window, before, then)
            }
            Message::FillWindow(window) => {
                if self.quick.is(window) {
                    let step = self.quick.opened(window);
                    self.quick_step(step)
                } else {
                    self.restore_or_start(window)
                }
            }
            Message::ScaleFactor(window, scale) => {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.scale = scale;
                }
                self.refresh_cells();
                Task::none()
            }
            Message::SystemTheme(mode) => {
                self.system_variant = if mode == iced::theme::Mode::Light {
                    Variant::Light
                } else {
                    Variant::Dark
                };
                self.apply_theme();
                self.match_appearance()
            }
            Message::TitlebarHeight(window, height) => {
                if let Some(state) = self.windows.get_mut(&window) {
                    state.titlebar = height;
                }
                Task::none()
            }
            Message::PaneClicked(window, handle) => {
                if let Some(tab) = self
                    .windows
                    .get_mut(&window)
                    .and_then(WindowState::active_tab_mut)
                {
                    tab.focus = handle;
                }
                self.unfocus_files(window);
                Task::none()
            }
            Message::PaneResized(window, event) => {
                if let Some(tab) = self
                    .windows
                    .get_mut(&window)
                    .and_then(WindowState::active_tab_mut)
                {
                    tab.grid.resize(event.split, event.ratio);
                }
                Task::none()
            }
            Message::PaneDragged(window, event) => {
                if let (Some(tab), pane_grid::DragEvent::Dropped { pane, target }) = (
                    self.windows
                        .get_mut(&window)
                        .and_then(WindowState::active_tab_mut),
                    event,
                ) {
                    tab.grid.drop(pane, target);
                    self.save_layout();
                }
                Task::none()
            }
            Message::TabPressed(window, index) => self.on_tab_pressed(window, index),
            Message::TabReleased(window) => self.on_tab_released(window),
            Message::TabPointer(window, pointer) => self.on_tab_pointer(window, pointer),
            Message::Tabs(window, message) => self.on_tabs(window, message),
            Message::CloseTab(window, index) => self.close_tab(window, index),
            Message::Action(window, action) => self.perform(window, action),
            Message::GridResized {
                pane,
                columns,
                rows,
                bounds,
            } => {
                let scale = self.scale_of_pane(pane);
                let cell = crate::workspace::window_of(self.windows.iter(), pane)
                    .and_then(|window| self.windows.get(&window))
                    .map_or_else(
                        || {
                            Size::new(
                                bounds.width / f32::from(columns.max(1)),
                                bounds.height / f32::from(rows.max(1)),
                            )
                        },
                        |state| state.cell,
                    );
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.resize(crate::workspace::grid_size(columns, rows, cell, scale));
                }
                Task::none()
            }
            Message::Pointer(pane, pointer) => self.on_pointer(pane, pointer),
            Message::PointerLeft(pane) => {
                self.pointer_left(pane);
                Task::none()
            }
            Message::Block(pane, message) => self.on_block(pane, message),
            Message::TypeText(pane, text) => {
                self.type_text(pane, &text);
                Task::none()
            }
            Message::Composing(pane, active) => {
                self.composing = active.then_some(pane);
                Task::none()
            }
            Message::Paste(pane, text) => self.on_paste(pane, text),
            Message::ClipboardAnswer(pane, text) => self.on_clipboard_answer(pane, text),
            Message::Overlay(window, message) => self.on_overlay(window, message),
            Message::Settings(message) => self.on_settings(message),
            Message::LastOutput(_, Ok(Some(text))) => iced::clipboard::write(text),
            Message::LastOutput(_, Ok(None)) => {
                self.notice = Some("No command has finished in this pane yet.".into());
                Task::none()
            }
            Message::LastOutput(_, Err(err)) => {
                self.notice = Some(format!("Could not read the last output: {err}").into());
                Task::none()
            }
            Message::Reconnect(pane, action) => self.on_reconnect(pane, action),
            Message::Redraw => Task::none(),
            Message::Blink => {
                self.blink_on = !self.blink_on;
                Task::none()
            }
            Message::DismissNotice => {
                self.dismiss_notice();
                Task::none()
            }
            Message::UpdateTick => self.check_for_updates(false),
            Message::UpdateChecked(result) => {
                self.on_update_checked(result);
                Task::none()
            }
            Message::AgentsTick => self.on_agents_tick(),
            Message::AgentStatuses(statuses) => self.on_agent_statuses(statuses),
            Message::HostsLoaded(hosts) => self.on_hosts_loaded(hosts),
            Message::AgentsLoaded(shown) => {
                self.on_agents_loaded(shown);
                Task::none()
            }
            Message::OpenAgent(window, session) => self.open_session_in(window, session),
            Message::CloseFloating(window) => {
                self.close_floating(window);
                Task::none()
            }
            Message::Files(window, message) => self.on_files(window, message),
            Message::Quick(message) => self.on_quick(message),
            Message::Access(message) => crate::a11y::on_message(self, message),
        }
    }

    pub fn term_config(&self) -> TermConfig {
        let shape = match self.config.app.cursor.shape {
            CursorShape::Block => TermCursorShape::Block,
            CursorShape::Beam => TermCursorShape::Beam,
            CursorShape::Underline => TermCursorShape::Underline,
        };
        TermConfig {
            scrolling_history: self.config.session.scrollback,
            default_cursor_style: CursorStyle {
                shape,
                blinking: self.config.app.cursor.blink,
            },
            kitty_keyboard: true,
            osc52: Osc52::CopyPaste,
            ..TermConfig::default()
        }
    }

    pub fn spawn_options(&self, cwd: Option<String>) -> SpawnOptions {
        let session = &self.config.session;
        let shell = if session.shell.trim().is_empty() {
            default_shell()
        } else {
            resolve_program(&session.shell)
        };
        let mut command = vec![shell.into_os_string()];
        command.extend(session.shell_args.iter().map(Into::into));
        let mut options = SpawnOptions::new(WinSize::cells(80, 24));
        options.command = command;
        options.login = session.login;
        options.scrollback = session.scrollback;
        options.cwd = cwd
            .map(Into::into)
            .or_else(|| std::env::var_os("HOME").map(Into::into));
        options.host_binary = self.binaries.as_ref().map(crate::binaries::Binaries::host);
        options.foreground = Some(self.theme.palette.foreground.to_hex());
        options.background = Some(self.theme.palette.background.to_hex());
        options.palette = Some(self.theme.palette.ansi().map(Rgb::to_hex).join(","));
        options
    }

    pub fn start_pane(&mut self, origin: Origin, window: Option<window::Id>) -> PaneId {
        let size = window
            .and_then(|window| self.estimated_grid(window))
            .unwrap_or(WinSize::cells(80, 24));
        self.start_pane_at(origin, size)
    }

    /// A pane whose session starts, or attaches, at `size`.
    pub fn start_pane_at(&mut self, origin: Origin, size: WinSize) -> PaneId {
        let id = self.next_pane;
        self.next_pane += 1;
        let options = StartOptions {
            paths: &self.paths,
            size,
            term_config: self.term_config(),
            palette: Arc::clone(&self.shared_palette),
            replay_scrollback: self.config.session.replay_scrollback,
            triggers: self.triggers.clone(),
            login_path: self.login_path.clone(),
        };
        let pane = Pane::start(id, origin, options);
        self.panes.insert(id, pane);
        id
    }

    pub fn new_session_pane(&mut self, window: window::Id, cwd: Option<String>) -> PaneId {
        let options = self.spawn_options(cwd);
        self.spawn_pane(window, options)
    }

    pub fn spawn_pane(&mut self, window: window::Id, mut options: SpawnOptions) -> PaneId {
        // The shell starts at the pane's size, so what it runs first sees the right width.
        if let Some(size) = self.estimated_grid(window) {
            options.size = size;
        }
        self.start_pane(Origin::New(Box::new(options)), Some(window))
    }

    pub fn attach_pane(&mut self, window: window::Id, session: SessionId) -> PaneId {
        self.start_pane(Origin::Attach(session), Some(window))
    }

    /// A program in `from` asked to show `session`, as `peri agents` does. Asked from the
    /// floating agents pane, that pane closes once the session shows.
    pub fn open_session(&mut self, from: PaneId, session: SessionId) -> Task<Message> {
        let floating = self.floating_window(from);
        let Some(window) = floating.or_else(|| {
            crate::workspace::find_window(self.windows.iter(), from).map(|(window, _)| window)
        }) else {
            return Task::none();
        };
        let task = self.open_session_in(window, session);
        if let Some(window) = floating {
            self.close_floating(window);
        }
        task
    }

    /// The tab showing `session` comes to the front, or it opens in a new tab in `window`.
    /// Sessions that are not running are ignored, so stray output cannot open dead tabs.
    pub fn open_session_in(&mut self, window: window::Id, session: SessionId) -> Task<Message> {
        let shown = self
            .panes
            .values()
            .find(|pane| pane.session_on(None) == Some(session))
            .map(|pane| pane.id);
        if let Some(shown) = shown
            && let Some((window, tab)) = crate::workspace::find_window(self.windows.iter(), shown)
        {
            if let Some(state) = self.windows.get_mut(&window) {
                state.select(tab);
                if let Some(tab) = state.active_tab_mut()
                    && let Some(handle) = tab.handle_of(shown)
                {
                    tab.focus = handle;
                }
            }
            return window::gain_focus(window);
        }
        if !self.windows.contains_key(&window) || !self.paths.socket_path(session.as_str()).exists()
        {
            return Task::none();
        }
        let pane = self.attach_pane(window, session);
        if let Some(state) = self.windows.get_mut(&window) {
            state.add_tab(pane);
        }
        self.save_layout();
        Task::none()
    }

    pub(crate) fn estimated_grid(&self, window: window::Id) -> Option<WinSize> {
        let state = self.windows.get(&window)?;
        Some(state.estimated_grid(f32::from(self.config.app.padding)))
    }

    pub fn scale_of_pane(&self, pane: PaneId) -> f32 {
        crate::workspace::window_of(self.windows.iter(), pane)
            .and_then(|window| self.windows.get(&window))
            .map_or(1.0, |state| state.scale)
    }

    /// Recomputes each window's cell size after a font or scale change.
    pub fn refresh_cells(&mut self) {
        let font = self.font.clone();
        for state in self.windows.values_mut() {
            let (width, height) =
                perilune_render::cell_metrics(&font, state.scale).logical(state.scale);
            state.cell = Size::new(width, height);
        }
    }

    pub fn apply_theme(&mut self) {
        match self.config.theme_for(self.system_variant, &self.paths) {
            Ok(theme) => {
                let before =
                    std::mem::replace(&mut self.palette, RenderPalette::from_theme(&theme));
                self.file_icons = crate::files::icons::Icons::new(&self.palette);
                if let Ok(mut shared) = self.shared_palette.write() {
                    *shared = self.palette.clone();
                }
                self.tell_color_scheme(&before);
                self.iced_theme = crate::chrome::iced_theme(&theme);
                self.theme = theme;
            }
            Err(err) => self.notice = Some(err.to_string().into()),
        }
    }

    pub fn apply_config(&mut self, config: Config) -> Task<Message> {
        let backdrops = self.restyle_backdrops(&config);
        let quick_changed = config.quick_terminal != self.config.quick_terminal;
        let checked_updates = self.config.app.check_for_updates;
        self.config = config;
        self.sync_secure_input();
        if let Some(settings) = self.settings.as_mut() {
            settings.state.refresh(&self.config);
        }
        self.bindings = self.config.keys.app_bindings();
        self.font = font_spec(&self.config, self.font_delta);
        self.widget_font = perilune_render::widget_font(&self.config.app.font_family);
        self.refresh_cells();
        self.apply_theme();
        self.triggers.set(&self.config.triggers);
        if let Some(menu) = &self.menu {
            menu.refresh(&self.bindings);
        }
        let term_config = self.term_config();
        for pane in self.panes.values() {
            pane.screen().term_mut().set_options(term_config.clone());
        }
        let quick = if quick_changed {
            self.sync_quick_terminal()
        } else {
            Task::none()
        };
        let updates = self.on_update_setting(checked_updates);
        Task::batch([backdrops, self.match_appearance(), quick, updates])
    }

    /// Updates every window's backdrop if `config` would change it. Call it before
    /// adopting `config`.
    pub fn restyle_backdrops(&self, config: &Config) -> Task<Message> {
        let backdrop = crate::glass::Backdrop::of(config);
        if backdrop == crate::glass::Backdrop::of(&self.config) {
            return Task::none();
        }
        Task::batch(
            self.windows
                .keys()
                .map(|window| crate::glass::set(*window, backdrop)),
        )
    }

    fn dark(&self) -> bool {
        self.theme.variant == Variant::Dark
    }

    /// Title bars and traffic lights follow the theme rather than the system.
    fn match_appearance(&self) -> Task<Message> {
        let dark = self.dark();
        Task::batch(
            self.windows
                .keys()
                .map(|window| crate::glass::appearance(*window, dark)),
        )
    }
}

fn resolve_program(name: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(name);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(name))
                .find(|candidate| candidate.is_file())
        })
        .unwrap_or_else(|| path.to_path_buf())
}
