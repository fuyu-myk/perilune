use std::time::Duration;

use perilune_config::{Paths, PluginsConfig, ensure_private_dir};
use perilune_safety::text::strip;
use wasmtime::{Cache, CacheConfig, Config, Engine, Trap};

use super::store::HostState;
use super::types::truncate;
use crate::error::{LoadWarning, PluginError, Result};

/// How often the epoch advances while a call runs, which bounds timeout precision.
pub(crate) const EPOCH_TICK: Duration = Duration::from_millis(5);

/// An engine that meters fuel, honours epoch deadlines, and caches compiled plugins in a
/// private directory under the cache dir.
pub(crate) fn new_engine(paths: &Paths, warnings: &mut Vec<LoadWarning>) -> Result<Engine> {
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .consume_fuel(true)
        .epoch_interruption(true);
    match compile_cache(paths) {
        Ok(cache) => {
            config.cache(Some(cache));
        }
        Err(message) => warnings.push(LoadWarning::general(format!(
            "compiled plugins will not be cached: {message}"
        ))),
    }
    Engine::new(&config).map_err(engine_error)
}

fn compile_cache(paths: &Paths) -> std::result::Result<Cache, String> {
    let dir = paths.cache_dir.join("plugins");
    ensure_private_dir(&dir).map_err(|err| err.to_string())?;
    let mut config = CacheConfig::new();
    config.with_directory(dir);
    Cache::new(config).map_err(|err| format!("{err:#}"))
}

pub(crate) fn engine_error(err: wasmtime::Error) -> PluginError {
    PluginError::Engine(format!("{err:#}"))
}

/// What every call may spend.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallLimits {
    pub fuel: u64,
    pub memory_bytes: usize,
    pub timeout: Duration,
}

impl CallLimits {
    pub fn new(config: &PluginsConfig) -> Self {
        Self {
            fuel: config.fuel,
            memory_bytes: usize::try_from(u64::from(config.memory_mb) << 20).unwrap_or(usize::MAX),
            timeout: config.timeout.as_duration(),
        }
    }

    pub fn epoch_ticks(&self) -> u64 {
        let ticks = self.timeout.as_millis().div_ceil(EPOCH_TICK.as_millis());
        u64::try_from(ticks).unwrap_or(u64::MAX).max(1)
    }

    /// Why a call failed, phrased to follow "it".
    pub fn explain(&self, err: &wasmtime::Error, state: &HostState) -> String {
        if state.limiter.hit_memory_cap {
            return format!(
                "tried to use more than its {} MiB of memory",
                self.memory_bytes >> 20
            );
        }
        if state.ran_out_of_time {
            return format!(
                "ran a program that outlasted its time limit of {} ms",
                self.timeout.as_millis()
            );
        }
        match err.downcast_ref::<Trap>() {
            Some(Trap::OutOfFuel) => format!("used up its fuel of {} instructions", self.fuel),
            Some(Trap::Interrupt) => self.too_slow(),
            Some(trap) => format!("crashed ({trap})"),
            None => format!("failed: {}", truncate(strip(&format!("{err:#}")), 300)),
        }
    }

    /// Why a call that never came back was abandoned.
    pub fn explain_blocked(&self) -> String {
        format!("{}, blocked waiting on the host", self.too_slow())
    }

    fn too_slow(&self) -> String {
        format!(
            "ran longer than its time limit of {} ms",
            self.timeout.as_millis()
        )
    }
}
