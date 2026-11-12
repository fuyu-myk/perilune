//! `peri`: reach Perilune sessions from any terminal, and the helpers the shell plugin calls.

mod agents;
mod announce;
mod attach;
mod check;
mod config_cmd;
mod dirs;
mod doctor;
mod fetch;
mod files_cmd;
mod history;
mod hook_cmd;
mod import;
mod layout_cmd;
mod linger;
mod log;
mod mark_key;
mod pick;
mod plugin_cmd;
mod project_env;
mod prompt;
mod proxy;
mod secrets;
mod sessions;
mod shell_init;
mod ssh_cmd;
mod suggest;
mod theme_import;
mod trust;
mod view;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand};
use perilune_config::Paths;

#[derive(Debug, Parser)]
#[command(
    name = "peri",
    version,
    about = "Persistent Perilune sessions from any terminal"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Attach to a session by id or name; with no target, start a new one.
    Attach {
        target: Option<String>,
        /// Replay the session's scrollback into this terminal.
        #[arg(long)]
        scrollback: bool,
    },
    /// Watch a session without taking it over: read-only, at its owner's size, until its
    /// owner gives you control. The detach key leaves.
    View {
        target: String,
        /// Replay the session's scrollback first.
        #[arg(long)]
        scrollback: bool,
    },
    /// Start a new session and attach to it.
    New {
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Start it in the background without attaching.
        #[arg(short, long)]
        detached: bool,
        /// Command to run instead of the default shell.
        #[arg(last = true)]
        command: Vec<OsString>,
    },
    /// Open a named layout's tabs and splits in Perilune, list layouts, or save this
    /// window as one.
    Layout(layout_cmd::LayoutArgs),
    /// List running sessions.
    #[command(alias = "ls")]
    List {
        /// Print one session id per line.
        #[arg(long)]
        ids: bool,
    },
    /// Open a tab in Perilune whose session runs on HOST, reached over ssh.
    Ssh { host: String },
    /// Rename a session, or clear its name.
    Rename {
        target: String,
        name: Option<String>,
    },
    /// End a session and everything running in it.
    Kill { target: String },
    /// Remove files left behind by sessions that crashed.
    Prune,
    /// Print the output of the last finished command in a session.
    LastOutput { target: Option<String> },
    /// The AI agents in your sessions, finished lately or running elsewhere, with a live
    /// preview; Enter opens one.
    Agents {
        /// Print the list instead of opening it.
        #[arg(long)]
        list: bool,
    },
    /// The history of the repository here as a graph: expand a commit to its files, open a
    /// file's change side by side, and check out, branch, cherry-pick or revert.
    Log {
        /// A folder in the repository; the current one by default.
        path: Option<std::path::PathBuf>,
        /// Print the history instead of opening it.
        #[arg(long)]
        print: bool,
        /// How many commits to print.
        #[arg(short = 'n', long, default_value_t = 40)]
        count: usize,
    },
    /// Themes: import one from iTerm2 or kitty.
    #[command(subcommand)]
    Theme(theme_import::ThemeCommand),
    /// Render the shell prompt (used by the shell plugin).
    #[command(hide = true)]
    Prompt(prompt::PromptArgs),
    /// Tell plugins what the shell is doing (used by the shell plugin).
    #[command(hide = true)]
    Hook(hook_cmd::HookArgs),
    /// What the shell plugin asks of the files sidebar.
    #[command(subcommand, hide = true)]
    Files(files_cmd::FilesCommand),
    /// Fuzzy-pick a file, directory or session.
    #[command(subcommand)]
    Pick(pick::PickSource),
    /// Frecent directories.
    #[command(subcommand)]
    Dir(dirs::DirCommand),
    /// Print the most frecent directory matching the keywords.
    Z { keywords: Vec<String> },
    /// Suggest commands close to one that was not found.
    #[command(hide = true)]
    Suggest {
        command: String,
        /// Extra names to consider, such as shell functions.
        extra: Vec<String>,
    },
    /// Print the settings the shell plugin loads.
    Init {
        shell: String,
        /// Only the settings a running fish reloads when config.toml changes.
        #[arg(long)]
        settings: bool,
    },
    /// Print tab completions for bash, zsh or fish.
    Completions { shell: clap_complete::Shell },
    /// Inspect the configuration.
    #[command(subcommand)]
    Config(config_cmd::ConfigCommand),
    /// Print a summary of this machine beside the art from [fetch] in config.toml.
    Fetch(fetch::FetchArgs),
    /// Check permissions, config, PATH and the terminal in one report.
    Doctor {
        /// Only check PATH, as the shell does at startup.
        #[arg(long)]
        path_only: bool,
        /// Print only problems.
        #[arg(long)]
        quiet: bool,
        /// One summary line about PATH, or nothing when it is clean.
        #[arg(long)]
        brief: bool,
    },
    /// Run a command with one secret from the keychain in its environment.
    WithSecret {
        name: String,
        #[arg(trailing_var_arg = true, required = true)]
        command: Vec<String>,
    },
    /// Store or remove keychain secrets used by with-secret.
    #[command(subcommand)]
    Secret(secrets::SecretCommand),
    /// The shared command history.
    #[command(subcommand)]
    History(history::HistoryCommand),
    /// Trust decisions for project settings and repositories.
    #[command(subcommand)]
    Trust(trust::TrustCommand),
    /// Shell code applying a trusted directory's environment (used by the shell plugin).
    #[command(hide = true)]
    Env {
        #[arg(long, value_enum)]
        shell: project_env::Shell,
        /// Variables the previous directory set, to undo.
        #[arg(long, num_args = 0..)]
        applied: Vec<String>,
    },
    /// Sandboxed WASM plugins.
    #[command(subcommand)]
    Plugin(plugin_cmd::PluginCommand),
    /// Preview a destructive command before it runs (used by the shell plugin).
    #[command(hide = true)]
    Check(check::CheckArgs),
    /// Move files to the system trash.
    Trash {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Connect a remote tab to a session on this machine (run by the app over ssh).
    #[command(hide = true)]
    Proxy,
    /// This session's mark key, for a shell plugin loaded without it (used by the shell
    /// plugin). Never printed to a terminal.
    #[command(hide = true)]
    MarkKey,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("peri: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let paths = Paths::discover()?;
    match cli.command.unwrap_or(Command::Attach {
        target: None,
        scrollback: false,
    }) {
        Command::Attach { target, scrollback } => {
            attach::attach(&paths, target.as_deref(), scrollback)
        }
        Command::View { target, scrollback } => view::view(&paths, &target, scrollback),
        Command::New {
            name,
            cwd,
            detached,
            command,
        } => sessions::new(&paths, name, cwd, detached, command),
        Command::Layout(args) => layout_cmd::run(&paths, args),
        Command::List { ids } => sessions::list(&paths, ids),
        Command::Ssh { host } => ssh_cmd::run(&paths, &host),
        Command::Rename { target, name } => sessions::rename(&paths, &target, name),
        Command::Kill { target } => sessions::kill(&paths, &target),
        Command::Prune => sessions::prune(&paths),
        Command::LastOutput { target } => sessions::last_output(&paths, target.as_deref()),
        Command::Agents { list } => agents::run(&paths, list),
        Command::Log { path, print, count } => log::run(path, print, count),
        Command::Prompt(args) => prompt::run(&paths, args),
        Command::Theme(command) => theme_import::run(&paths, command),
        Command::Hook(args) => hook_cmd::run(&paths, args),
        Command::Files(command) => files_cmd::run(&paths, command),
        Command::Pick(source) => pick::run(&paths, source),
        Command::Dir(command) => dirs::run(&paths, command),
        Command::Z { keywords } => dirs::run(&paths, dirs::DirCommand::Query { keywords }),
        Command::Suggest { command, extra } => suggest::run(&command, &extra),
        Command::Init { shell, settings } => {
            shell_init::run(&paths, &shell, settings, Cli::command())
        }
        Command::Completions { shell } => {
            print!("{}", shell_init::completions(shell, Cli::command()));
            Ok(ExitCode::SUCCESS)
        }
        Command::Config(command) => config_cmd::run(&paths, command),
        Command::Fetch(args) => fetch::run(&paths, args),
        Command::Doctor {
            path_only,
            quiet,
            brief,
        } => doctor::run(&paths, path_only, quiet, brief),
        Command::WithSecret { name, command } => secrets::run_with(&name, &command),
        Command::Secret(command) => secrets::manage(command),
        Command::History(command) => history::run(&paths, command),
        Command::Trust(command) => trust::run(&paths, command),
        Command::Env { shell, applied } => project_env::run(&paths, shell, &applied),
        Command::Plugin(command) => plugin_cmd::run(&paths, command),
        Command::Check(args) => check::run(&paths, args),
        Command::Trash { paths } => check::trash(&paths),
        Command::Proxy => proxy::run(&paths),
        Command::MarkKey => mark_key::run(&paths),
    }
}
