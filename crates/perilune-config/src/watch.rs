use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::{Config, ConfigError, Paths};

const SETTLE: Duration = Duration::from_millis(150);

/// Reloads config when the file or a theme changes. An invalid edit keeps the
/// last good config and reports the error once per distinct problem.
pub struct ConfigWatcher {
    _watcher: RecommendedWatcher,
}

impl ConfigWatcher {
    pub fn spawn(
        paths: Paths,
        mut on_change: impl FnMut(Result<Config, ConfigError>) + Send + 'static,
    ) -> notify::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if event.is_ok() {
                    tx.send(()).ok();
                }
            })?;
        for dir in watched_dirs(&paths) {
            watcher.watch(&dir, RecursiveMode::NonRecursive)?;
        }
        std::thread::spawn(move || {
            let mut last_error: Option<String> = None;
            while rx.recv().is_ok() {
                std::thread::sleep(SETTLE);
                while rx.try_recv().is_ok() {}
                match Config::load(&paths) {
                    Ok(config) => {
                        last_error = None;
                        on_change(Ok(config));
                    }
                    Err(err) => {
                        let text = err.to_string();
                        if last_error.as_deref() != Some(text.as_str()) {
                            last_error = Some(text);
                            on_change(Err(err));
                        }
                    }
                }
            }
        });
        Ok(Self { _watcher: watcher })
    }
}

fn watched_dirs(paths: &Paths) -> Vec<PathBuf> {
    let config_parent = paths.config_file.parent().map(Path::to_path_buf);
    [config_parent, Some(paths.themes_dir())]
        .into_iter()
        .flatten()
        .filter(|dir| std::fs::create_dir_all(dir).is_ok())
        .collect()
}
