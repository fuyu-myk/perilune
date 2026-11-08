//! Debug builds only: with `PERILUNE_DRIVE` naming a FIFO, each line written to it runs
//! like a menu item, so a script can drive a sandboxed app without pressing keys. A line
//! is an action id such as `split-right`, `page <name>` for a settings page, or
//! `scroll <0 to 1>` to move down that page.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::FileTypeExt;
use std::path::PathBuf;

use perilune_config::AppAction;

use crate::events::{self, AppEvent};
use crate::settings::Page;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Action(AppAction),
    Page(Page),
    Scroll(f32),
}

pub fn parse(line: &str) -> Option<Step> {
    let line = line.trim();
    if let Some(at) = line.strip_prefix("scroll ") {
        return at
            .trim()
            .parse()
            .ok()
            .filter(|at: &f32| (0.0..=1.0).contains(at))
            .map(Step::Scroll);
    }
    if let Some(name) = line.strip_prefix("page ") {
        let page = match name.trim() {
            "appearance" => Page::Appearance,
            "window" => Page::Window,
            "prompt" => Page::Prompt,
            "fetch" => Page::Fetch,
            "shell" => Page::Shell,
            "safety" => Page::Safety,
            _ => return None,
        };
        return Some(Step::Page(page));
    }
    AppAction::ALL
        .iter()
        .copied()
        .find(|action| action.id() == line)
        .map(Step::Action)
}

/// Listens when `PERILUNE_DRIVE` names a FIFO. Each writer's lines run in order.
pub fn listen() {
    let Some(path) = std::env::var_os("PERILUNE_DRIVE").map(PathBuf::from) else {
        return;
    };
    if !std::fs::metadata(&path).is_ok_and(|meta| meta.file_type().is_fifo()) {
        eprintln!("perilune: PERILUNE_DRIVE is not a FIFO: {}", path.display());
        return;
    }
    std::thread::spawn(move || {
        loop {
            // Opening waits for a writer, and its lines end when it closes.
            let file = match File::open(&path) {
                Ok(file) => file,
                Err(err) => {
                    eprintln!("perilune: stopped driving from {}: {err}", path.display());
                    return;
                }
            };
            for line in BufReader::new(file).lines() {
                let line = match line {
                    Ok(line) => line,
                    Err(err) => {
                        eprintln!("perilune: unreadable drive line: {err}");
                        break;
                    }
                };
                match parse(&line) {
                    Some(step) => events::send(AppEvent::Drive(step)),
                    None if line.trim().is_empty() => {}
                    None => eprintln!("perilune: no such drive step: {line}"),
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_name_actions_or_settings_pages() {
        assert_eq!(
            parse("split-right"),
            Some(Step::Action(AppAction::SplitRight))
        );
        assert_eq!(
            parse("  files-sidebar \n"),
            Some(Step::Action(AppAction::FilesSidebar))
        );
        assert_eq!(parse("page prompt"), Some(Step::Page(Page::Prompt)));
        assert_eq!(parse("page nowhere"), None);
        assert_eq!(parse("scroll 0.5"), Some(Step::Scroll(0.5)));
        assert_eq!(parse("scroll 2"), None);
        assert_eq!(parse("rm -rf /"), None);
        assert_eq!(parse(""), None);
    }
}
