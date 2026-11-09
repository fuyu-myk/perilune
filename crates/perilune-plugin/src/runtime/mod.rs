mod engine;
mod exec;
mod provides;
mod slot;
mod store;
mod ticker;
mod types;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use perilune_config::{Paths, PluginsConfig};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Engine, Store};

use self::engine::{CallLimits, EPOCH_TICK, engine_error, new_engine};
use self::provides::Provides;
use self::slot::Slot;
use self::store::{Grants, HistorySource, HostState};
use self::ticker::EpochTicker;
pub use self::types::{CommandOutput, HookEvent, HookKind, PluginLog, SegmentRequest, Styled};
use self::types::{clean_output, clean_segment, path_text};
use crate::bindings::perilune::plugin::types as wit;
use crate::bindings::{Plugin, PluginPre};
use crate::error::{LoadWarning, PluginError, Result};
use crate::install::{self, Installed};

const MAX_KEPT_LOGS: usize = 256;
/// How long past its deadline a call may take to report an epoch trap before it is treated
/// as blocked in a host call.
const BLOCKED_GRACE: Duration = Duration::from_millis(100);

/// Runs approved plugins, each call in a fresh sandbox with fuel, memory and time limits.
///
/// Calls block until the plugin returns or is stopped; async callers should make them on a
/// blocking thread.
pub struct PluginHost {
    engine: Engine,
    plugins: BTreeMap<String, Loaded>,
    limits: CallLimits,
    history: Option<HistorySource>,
    logs: Mutex<VecDeque<PluginLog>>,
    ticker: EpochTicker,
}

struct Loaded {
    pre: PluginPre<HostState>,
    grants: Arc<Grants>,
    provides: Provides,
    disabled: OnceLock<String>,
}

impl PluginHost {
    /// Loads every enabled plugin whose component still matches its approval. Plugins that
    /// cannot be loaded are skipped and reported in the warnings.
    pub fn load(paths: &Paths, config: &PluginsConfig) -> Result<(Self, Vec<LoadWarning>)> {
        let (installed, mut warnings) = install::scan(paths)?;
        let engine = new_engine(paths, &mut warnings)?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).map_err(engine_error)?;
        Plugin::add_to_linker::<_, HasSelf<HostState>>(&mut linker, |state| state)
            .map_err(engine_error)?;
        let ticker = EpochTicker::start(engine.clone(), EPOCH_TICK)
            .map_err(|err| PluginError::Engine(format!("could not start its timer: {err}")))?;
        let mut host = PluginHost {
            engine,
            plugins: BTreeMap::new(),
            limits: CallLimits::new(config),
            history: None,
            logs: Mutex::default(),
            ticker,
        };
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute());
        for plugin in installed {
            let name = plugin.manifest.name.clone();
            let settings = config.plugins.get(&name);
            if settings.is_some_and(|settings| !settings.enabled) {
                continue;
            }
            let settings = settings
                .map(|settings| settings.settings.clone().into_iter().collect())
                .unwrap_or_default();
            match host.prepare(&linker, plugin, settings, home.clone(), &mut warnings) {
                Ok(loaded) => {
                    host.plugins.insert(name, loaded);
                }
                Err(message) => warnings.push(LoadWarning::new(&name, message)),
            }
        }
        Ok((host, warnings))
    }

    /// Supplies recent history, newest first, to plugins approved to read it.
    pub fn with_history(
        mut self,
        source: impl Fn(usize) -> std::result::Result<Vec<String>, String> + Send + Sync + 'static,
    ) -> Self {
        self.history = Some(Arc::new(source));
        self
    }

    fn prepare(
        &self,
        linker: &Linker<HostState>,
        plugin: Installed,
        settings: Vec<(String, String)>,
        home: Option<PathBuf>,
        warnings: &mut Vec<LoadWarning>,
    ) -> std::result::Result<Loaded, String> {
        let name = &plugin.manifest.name;
        let Some(approval) = &plugin.approval else {
            return Err("is not approved; install it again to review it".to_owned());
        };
        if !plugin.hash_matches() {
            return Err(
                "changed since it was approved, so it was not loaded; install it again to review it"
                    .to_owned(),
            );
        }
        if !plugin.approved() {
            return Err(
                "asks for capabilities that were not approved; install it again to review them"
                    .to_owned(),
            );
        }
        let grants = Grants {
            capabilities: approval.capabilities.clone(),
            settings,
            home,
        };
        let component = Component::from_binary(&self.engine, &plugin.component)
            .map_err(|err| format!("is not a valid component: {err:#}"))?;
        let pre = linker
            .instantiate_pre(&component)
            .map_err(|err| format!("needs something Perilune does not provide: {err:#}"))?;
        let pre = PluginPre::new(pre)
            .map_err(|err| format!("does not implement the Perilune plugin world: {err:#}"))?;
        let mut loaded = Loaded {
            pre,
            grants: Arc::new(grants),
            provides: Provides::default(),
            disabled: OnceLock::new(),
        };
        let description = self
            .call(name, &loaded, None, |plugin, store| {
                plugin.call_describe(store)
            })
            .map_err(|err| match err {
                PluginError::Stopped { reason, .. } => {
                    format!("was stopped while describing itself: it {reason}")
                }
                other => other.to_string(),
            })?;
        loaded.provides = Provides::from_description(name, description, warnings);
        Ok(loaded)
    }

    /// Every `(plugin, segment)` pair, for `$plugin.segment` in the prompt format.
    pub fn segments(&self) -> Vec<(String, String)> {
        self.pairs(|provides| &provides.segments)
    }

    /// The events some active plugin asked for, so the shells only report those.
    pub fn hooks(&self) -> BTreeSet<HookKind> {
        self.plugins
            .values()
            .filter(|loaded| loaded.disabled.get().is_none())
            .flat_map(|loaded| loaded.provides.hooks.iter().copied())
            .collect()
    }

    /// Every `(plugin, command)` pair, for `peri plugin run`.
    pub fn commands(&self) -> Vec<(String, String)> {
        self.pairs(|provides| &provides.commands)
    }

    fn pairs(&self, pick: impl Fn(&Provides) -> &BTreeSet<String>) -> Vec<(String, String)> {
        self.plugins
            .iter()
            .flat_map(|(plugin, loaded)| {
                pick(&loaded.provides)
                    .iter()
                    .map(move |item| (plugin.clone(), item.clone()))
            })
            .collect()
    }

    pub fn segment(
        &self,
        plugin: &str,
        segment: &str,
        request: &SegmentRequest,
    ) -> Result<Option<Vec<Styled>>> {
        let loaded = self.loaded(plugin)?;
        if !loaded.provides.segments.contains(segment) {
            return Err(PluginError::UnknownSegment {
                plugin: plugin.to_owned(),
                segment: segment.to_owned(),
            });
        }
        let cwd = absolute(&request.cwd)?;
        let request = wit::SegmentRequest::from(request);
        let segment = segment.to_owned();
        self.call(plugin, loaded, Some(cwd), move |guest, store| {
            guest.call_segment(store, &segment, &request)
        })
        .map(|pieces| pieces.map(clean_segment))
    }

    pub fn run_command(
        &self,
        plugin: &str,
        command: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<CommandOutput> {
        let loaded = self.loaded(plugin)?;
        if !loaded.provides.commands.contains(command) {
            return Err(PluginError::UnknownCommand {
                plugin: plugin.to_owned(),
                command: command.to_owned(),
            });
        }
        let cwd = absolute(cwd)?;
        let request = wit::CommandRequest {
            args: args.to_vec(),
            cwd: path_text(cwd),
        };
        let command = command.to_owned();
        self.call(plugin, loaded, Some(cwd), move |guest, store| {
            guest.call_command(store, &command, &request)
        })
        .map(clean_output)
    }

    /// Delivers an event to every active plugin that asked for it, returning the failures.
    pub fn hook(&self, event: &HookEvent) -> Vec<PluginError> {
        let cwd = match absolute(&event.cwd) {
            Ok(cwd) => cwd,
            Err(err) => return vec![err],
        };
        let with_command = wit::HookEvent::from(event);
        let without_command = wit::HookEvent {
            command: None,
            ..with_command.clone()
        };
        self.plugins
            .iter()
            .filter(|(_, loaded)| {
                loaded.provides.hooks.contains(&event.kind) && loaded.disabled.get().is_none()
            })
            .filter_map(|(plugin, loaded)| {
                // A command line is history, so only plugins approved to read history see it.
                let event = if loaded.grants.capabilities.history {
                    with_command.clone()
                } else {
                    without_command.clone()
                };
                self.call(plugin, loaded, Some(cwd), move |guest, store| {
                    guest.call_hook(store, &event)
                })
                .err()
            })
            .collect()
    }

    /// Plugins stopped during this process, with the reason.
    pub fn disabled(&self) -> Vec<(String, String)> {
        self.plugins
            .iter()
            .filter_map(|(plugin, loaded)| Some((plugin.clone(), loaded.disabled.get()?.clone())))
            .collect()
    }

    /// Messages plugins logged since the last drain, oldest first.
    pub fn drain_logs(&self) -> Vec<PluginLog> {
        self.lock_logs().drain(..).collect()
    }

    fn lock_logs(&self) -> std::sync::MutexGuard<'_, VecDeque<PluginLog>> {
        self.logs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn loaded(&self, plugin: &str) -> Result<&Loaded> {
        self.plugins
            .get(plugin)
            .ok_or_else(|| PluginError::NotLoaded(plugin.to_owned()))
    }

    /// Runs one export in a fresh store on its own thread. Any failure inside the plugin
    /// disables it, and so does a call still blocked past its deadline (in a WASI sleep, say,
    /// where epochs cannot interrupt it); that thread is abandoned rather than waited for.
    fn call<R: Send + 'static>(
        &self,
        plugin: &str,
        loaded: &Loaded,
        cwd: Option<&Path>,
        run: impl FnOnce(&Plugin, &mut Store<HostState>) -> wasmtime::Result<R> + Send + 'static,
    ) -> Result<R> {
        if let Some(reason) = loaded.disabled.get() {
            return Err(PluginError::Disabled {
                plugin: plugin.to_owned(),
                reason: reason.clone(),
            });
        }
        let sandbox_error = |message: String| PluginError::Sandbox {
            plugin: plugin.to_owned(),
            message,
        };
        let deadline = Instant::now() + self.limits.timeout;
        let state = HostState::new(
            Arc::clone(&loaded.grants),
            cwd,
            self.limits.memory_bytes,
            deadline,
            self.history.clone(),
        )
        .map_err(sandbox_error)?;
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limiter);
        store
            .set_fuel(self.limits.fuel)
            .map_err(|err| sandbox_error(format!("{err:#}")))?;
        store.set_epoch_deadline(self.limits.epoch_ticks());
        store.epoch_deadline_trap();
        let pre = loaded.pre.clone();
        let limits = self.limits;
        let slot = Arc::new(Slot::new());
        let finished = Arc::clone(&slot);
        let _ticking = self.ticker.activate();
        thread::Builder::new()
            .name(format!("perilune-plugin-{plugin}"))
            .spawn(move || {
                let outcome = pre
                    .instantiate(&mut store)
                    .and_then(|guest| run(&guest, &mut store))
                    .map_err(|err| limits.explain(&err, store.data()));
                finished.fill((outcome, std::mem::take(&mut store.data_mut().logs)));
            })
            .map_err(|err| sandbox_error(format!("could not start a thread: {err}")))?;
        let (outcome, logs) = slot
            .wait_until(deadline + BLOCKED_GRACE)
            .unwrap_or_else(|| (Err(self.limits.explain_blocked()), Vec::new()));
        self.keep_logs(plugin, logs);
        outcome.map_err(|reason| {
            let reason = loaded.disabled.get_or_init(|| reason).clone();
            PluginError::Stopped {
                plugin: plugin.to_owned(),
                reason,
            }
        })
    }

    fn keep_logs(&self, plugin: &str, messages: Vec<String>) {
        if messages.is_empty() {
            return;
        }
        let mut logs = self.lock_logs();
        for message in messages {
            if logs.len() == MAX_KEPT_LOGS {
                logs.pop_front();
            }
            logs.push_back(PluginLog {
                plugin: plugin.to_owned(),
                message,
            });
        }
    }
}

fn absolute(cwd: &Path) -> Result<&Path> {
    if cwd.is_absolute() {
        Ok(cwd)
    } else {
        Err(PluginError::RelativeCwd(cwd.to_path_buf()))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_can_be_shared_between_threads() {
        fn shareable<T: Send + Sync>() {}
        shareable::<super::PluginHost>();
    }
}
