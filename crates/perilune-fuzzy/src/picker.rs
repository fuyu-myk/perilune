use std::io;
use std::thread;
use std::time::Duration;

use crossterm::event::{self, Event};

use crate::item::{Item, Preview};
use crate::matcher::Matcher;
use crate::preview::Previewer;
use crate::render::render;
use crate::source::Source;
use crate::state::{Action, State};
use crate::terminal::Terminal;

const EVENT_POLL: Duration = Duration::from_millis(30);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PickOptions {
    pub prompt: String,
    pub initial_query: String,
    pub header: Option<String>,
    pub preview: bool,
    /// Listed first and selected while the query is empty, so Enter takes it straight away.
    pub pinned_first: Option<Item>,
}

#[derive(Debug, thiserror::Error)]
pub enum PickError {
    #[error("cannot open /dev/tty: {0}")]
    NoTty(#[source] io::Error),
    #[error("cannot start the {name} thread: {source}")]
    Spawn {
        name: &'static str,
        source: io::Error,
    },
    #[error("terminal: {0}")]
    Terminal(#[from] io::Error),
}

/// Runs the picker on the controlling terminal and returns the chosen value, or `None` when
/// the user cancelled.
pub fn pick(options: PickOptions, source: Source) -> Result<Option<String>, PickError> {
    let PickOptions {
        prompt,
        initial_query,
        header,
        preview,
        pinned_first,
    } = options;
    let mut terminal = Terminal::open()?;
    let mut matcher = Matcher::new(source.kind(), pinned_first);
    matcher.set_query(&initial_query);
    let sink = matcher.sink();
    thread::Builder::new()
        .name("perilune-pick-source".to_owned())
        .spawn(move || source.run(sink))
        .map_err(|source| PickError::Spawn {
            name: "source",
            source,
        })?;
    let mut previewer = preview
        .then(Previewer::spawn)
        .transpose()
        .map_err(|source| PickError::Spawn {
            name: "preview",
            source,
        })?;
    let mut state = State::new(&prompt, header.as_deref(), preview, &initial_query);
    let outcome = run(&mut terminal, &mut state, &mut matcher, previewer.as_mut());
    let restored = terminal.restore();
    let picked = outcome?;
    restored?;
    Ok(picked)
}

fn run(
    terminal: &mut Terminal,
    state: &mut State,
    matcher: &mut Matcher,
    mut previewer: Option<&mut Previewer>,
) -> Result<Option<String>, PickError> {
    let (width, height) = Terminal::size()?;
    state.resize(width, height);
    let mut dirty = true;
    loop {
        dirty |= matcher.tick().changed;
        if let Some(lines) = previewer.as_mut().and_then(|previewer| previewer.poll()) {
            state.preview = lines;
            dirty = true;
        }
        if dirty {
            sync(state, matcher, previewer.as_deref_mut());
            terminal.draw(&render(state))?;
            dirty = false;
        }
        if !event::poll(EVENT_POLL)? {
            continue;
        }
        dirty = true;
        while let Some(action) = next_action(state)? {
            match action {
                Action::Continue => {}
                Action::QueryChanged => matcher.set_query(&state.query),
                Action::Accept => {
                    return Ok(matcher.get(state.selected).map(|item| item.value.clone()));
                }
                Action::Cancel => return Ok(None),
            }
        }
    }
}

/// Handles the next pending terminal event without waiting; `None` once none are left.
fn next_action(state: &mut State) -> io::Result<Option<Action>> {
    if !event::poll(Duration::ZERO)? {
        return Ok(None);
    }
    let action = match event::read()? {
        Event::Key(key) => state.handle(key),
        Event::Paste(text) => state.paste(&text),
        Event::Resize(columns, rows) => {
            state.resize(usize::from(columns), usize::from(rows));
            Action::Continue
        }
        _ => Action::Continue,
    };
    Ok(Some(action))
}

fn sync(state: &mut State, matcher: &mut Matcher, previewer: Option<&mut Previewer>) {
    state.set_counts(matcher.matched(), matcher.total());
    state.rows = matcher.rows(state.visible());
    if let Some(previewer) = previewer {
        let selected = matcher.get(state.selected);
        let preview = selected.map_or(&Preview::None, |item| &item.preview);
        if previewer.request(preview) {
            state.preview.clear();
        }
    }
}
