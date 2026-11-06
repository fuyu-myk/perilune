use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use wasmtime::Engine;

/// Advances the engine's epoch while any plugin call is running, which is what lets a
/// call's deadline interrupt guest code. It sleeps while no call is active.
pub(crate) struct EpochTicker {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Default)]
struct State {
    active_calls: usize,
    stopped: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl EpochTicker {
    pub(crate) fn start(engine: Engine, tick: Duration) -> io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let ticking = Arc::clone(&shared);
        thread::Builder::new()
            .name("perilune-plugin-epoch".into())
            .spawn(move || tick_while_active(&engine, &ticking, tick))?;
        Ok(Self { shared })
    }

    /// Keeps the epoch advancing until the returned guard is dropped.
    pub(crate) fn activate(&self) -> ActiveCall<'_> {
        self.shared.lock().active_calls += 1;
        self.shared.wake.notify_all();
        ActiveCall { ticker: self }
    }
}

impl Drop for EpochTicker {
    fn drop(&mut self) {
        self.shared.lock().stopped = true;
        self.shared.wake.notify_all();
    }
}

pub(crate) struct ActiveCall<'a> {
    ticker: &'a EpochTicker,
}

impl Drop for ActiveCall<'_> {
    fn drop(&mut self) {
        let mut state = self.ticker.shared.lock();
        state.active_calls = state.active_calls.saturating_sub(1);
    }
}

fn tick_while_active(engine: &Engine, shared: &Shared, tick: Duration) {
    loop {
        {
            let mut state = shared.lock();
            while state.active_calls == 0 && !state.stopped {
                state = shared
                    .wake
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if state.stopped {
                return;
            }
        }
        thread::sleep(tick);
        engine.increment_epoch();
    }
}
