use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use perilune_safety::text::strip;
use wasmtime::component::ResourceTable;
use wasmtime::{ResourceLimiter, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{FsPerms, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use super::exec::{self, ExecError};
use super::types::{MAX_LOG_BYTES, truncate};
use crate::bindings::perilune::plugin::{host, types as wit};
use crate::capabilities::Capabilities;

const MAX_INSTANCES: usize = 64;
const MAX_MEMORIES: usize = 4;
const MAX_TABLES: usize = 16;
const MAX_TABLE_ELEMENTS: usize = 100_000;
const MAX_LOGS_PER_CALL: usize = 64;
const MAX_HISTORY_ENTRIES: u32 = 1000;

pub(crate) type HistorySource = Arc<dyn Fn(usize) -> Result<Vec<String>, String> + Send + Sync>;

/// What one plugin was granted, fixed when it loads.
pub(crate) struct Grants {
    pub capabilities: Capabilities,
    pub settings: Vec<(String, String)>,
    pub home: Option<PathBuf>,
}

/// The state behind one call's `Store`, built fresh for every call.
pub(crate) struct HostState {
    wasi: WasiCtx,
    table: ResourceTable,
    pub limiter: Limiter,
    grants: Arc<Grants>,
    cwd: Option<PathBuf>,
    deadline: Instant,
    history: Option<HistorySource>,
    pub logs: Vec<String>,
    /// A program the plugin ran was still going at the call's deadline.
    pub ran_out_of_time: bool,
}

impl HostState {
    pub fn new(
        grants: Arc<Grants>,
        cwd: Option<&Path>,
        memory_bytes: usize,
        deadline: Instant,
        history: Option<HistorySource>,
    ) -> Result<Self, String> {
        Ok(Self {
            wasi: sandbox(&grants, cwd)?,
            table: ResourceTable::new(),
            limiter: Limiter::new(memory_bytes),
            grants,
            cwd: cwd.map(Path::to_path_buf),
            deadline,
            history,
            logs: Vec::new(),
            ran_out_of_time: false,
        })
    }
}

/// WASI with no environment, arguments, stdio or network, and read-only preopens for
/// exactly the directories in the `read` capability. Each preopen keeps its host path as
/// its guest path, so the paths Perilune passes a plugin work unchanged inside it.
fn sandbox(grants: &Grants, cwd: Option<&Path>) -> Result<WasiCtx, String> {
    let mut builder = WasiCtxBuilder::new();
    builder
        .allow_tcp(false)
        .allow_udp(false)
        .allow_ip_name_lookup(false);
    for read in &grants.capabilities.read {
        let Some(dir) = read.resolve(cwd, grants.home.as_deref()) else {
            continue;
        };
        let Some(guest_path) = dir.to_str() else {
            continue;
        };
        if !dir.is_dir() {
            continue;
        }
        builder
            .preopened_dir(&dir, guest_path, FsPerms::ReadOnly)
            .map_err(|err| strip(&format!("{}: {err:#}", dir.display())))?;
    }
    Ok(builder.build())
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

/// [`StoreLimits`] plus a cap on all of a plugin's memories together, which also remembers
/// whether the plugin hit it so a stopped plugin can be reported accurately.
pub(crate) struct Limiter {
    limits: StoreLimits,
    memory_bytes: usize,
    memory_used: usize,
    pub hit_memory_cap: bool,
}

impl Limiter {
    fn new(memory_bytes: usize) -> Self {
        Self {
            limits: StoreLimitsBuilder::new()
                .memory_size(memory_bytes)
                .memories(MAX_MEMORIES)
                .instances(MAX_INSTANCES)
                .tables(MAX_TABLES)
                .table_elements(MAX_TABLE_ELEMENTS)
                .trap_on_grow_failure(true)
                .build(),
            memory_bytes,
            memory_used: 0,
            hit_memory_cap: false,
        }
    }
}

impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let total = self
            .memory_used
            .saturating_sub(current)
            .saturating_add(desired);
        if total > self.memory_bytes {
            self.hit_memory_cap = true;
            return Err(wasmtime::format_err!(
                "growing memory to {total} bytes in all would pass the cap of {}",
                self.memory_bytes
            ));
        }
        let allowed = self.limits.memory_growing(current, desired, maximum)?;
        if allowed {
            self.memory_used = total;
        }
        Ok(allowed)
    }

    fn memory_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        self.limits.memory_grow_failed(error)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.limits.table_growing(current, desired, maximum)
    }

    fn table_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        self.limits.table_grow_failed(error)
    }

    fn instances(&self) -> usize {
        self.limits.instances()
    }

    fn tables(&self) -> usize {
        self.limits.tables()
    }

    fn memories(&self) -> usize {
        self.limits.memories()
    }
}

impl wit::Host for HostState {}

impl host::Host for HostState {
    fn run(
        &mut self,
        program: String,
        args: Vec<String>,
    ) -> wasmtime::Result<Result<wit::CommandOutput, String>> {
        if !self.grants.capabilities.exec.contains(&program) {
            return Ok(Err(format!("running {program:?} was not approved")));
        }
        match exec::run(&program, &args, self.cwd.as_deref(), self.deadline) {
            Ok(output) => Ok(Ok(output)),
            Err(ExecError::Failed(message)) => Ok(Err(message)),
            Err(ExecError::TimedOut(message)) => {
                self.ran_out_of_time = true;
                Err(wasmtime::format_err!("{message}"))
            }
        }
    }

    fn env(&mut self, name: String) -> Option<String> {
        if self.grants.capabilities.env.contains(&name) {
            std::env::var(&name).ok()
        } else {
            None
        }
    }

    fn history_recent(&mut self, limit: u32) -> Result<Vec<String>, String> {
        if !self.grants.capabilities.history {
            return Err("reading history was not approved".to_owned());
        }
        let source = self
            .history
            .as_ref()
            .ok_or_else(|| "history is not available here".to_owned())?;
        let limit = usize::try_from(limit.min(MAX_HISTORY_ENTRIES)).unwrap_or(usize::MAX);
        source(limit)
    }

    fn log(&mut self, message: String) {
        if self.logs.len() < MAX_LOGS_PER_CALL {
            self.logs.push(truncate(strip(&message), MAX_LOG_BYTES));
        }
    }

    fn settings(&mut self) -> Vec<(String, String)> {
        self.grants.settings.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1 << 20;

    #[test]
    fn the_memory_cap_covers_all_memories_together() {
        let mut limiter = Limiter::new(16 * MIB);
        assert!(limiter.memory_growing(0, 10 * MIB, None).unwrap());
        assert!(limiter.memory_growing(10 * MIB, 12 * MIB, None).unwrap());
        assert!(limiter.memory_growing(0, 8 * MIB, None).is_err());
        assert!(limiter.hit_memory_cap);
        assert!(limiter.memory_growing(0, 4 * MIB, None).unwrap());
    }
}
