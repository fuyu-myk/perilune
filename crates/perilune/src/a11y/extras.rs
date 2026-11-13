//! What a window shows a screen reader besides its tabs and panes: the palette, a
//! confirmation or a prompt over it, the files and agents sidebars, the notice, and the
//! cards over panes whose session is not running there.
//!
//! Sidebars and bars are placed by their known sizes. Centred cards, the notice and the
//! files list's rows are placed approximately, from the sizes they are drawn at, rather
//! than measured from the layout.

use iced::{Point, Rectangle, Size, window};
use perilune_a11y::ids;

use super::scene::Scene;
use crate::app::App;
use crate::files::{FilesPanel, Place};
use crate::overlay::Overlay;
use crate::pane::PaneId;
use crate::remote_view::ReconnectAction;

/// The palette's card: its list's width with padding, and its tallest.
const PALETTE_WIDTH: f32 = 644.0;
const PALETTE_HEIGHT: f32 = 460.0;
const PALETTE_ROW: f32 = 30.0;
const PALETTE_INPUT: f32 = 44.0;
const DIALOG_SIZE: Size = Size::new(460.0, 210.0);
const PROMPT_SIZE: Size = Size::new(280.0, 44.0);
const NOTICE_SIZE: Size = Size::new(440.0, 44.0);
const NOTICE_MARGIN: f32 = 16.0;
const CARD_MARGIN: f32 = 16.0;
const CARD_SIZE: Size = Size::new(420.0, 120.0);
/// From the files sidebar's top to its first row: its header and search field.
const FILES_HEADER: f32 = 76.0;
/// Most files rows a screen reader is handed, around the one with the keyboard.
const MOST_FILES_ROWS: usize = 400;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extras {
    pub palette: Option<Palette>,
    pub dialog: Option<Dialog>,
    pub prompt: Option<Prompt>,
    pub files: Option<Files>,
    pub agents: Option<Agents>,
    pub notice: Option<Notice>,
    pub cards: Vec<Card>,
    pub menu: Option<Menu>,
}

/// A right-click menu drawn over the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    pub choices: Vec<MenuChoice>,
    pub bounds: Rectangle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MenuChoice {
    /// Its line in the menu, which a request for it names.
    pub line: u64,
    pub label: String,
    /// The heading it sits under, as in a submenu.
    pub under: Option<String>,
    /// Whether the arrow keys are on it.
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub label: String,
    pub query: String,
    /// Each option's name and what it says besides, with an id from what it is, so a
    /// request for it finds it however the list has moved since.
    pub options: Vec<(String, String, u64)>,
    pub selected: usize,
    pub bounds: Rectangle,
}

/// A confirmation, with its two buttons.
#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub title: String,
    pub detail: String,
    pub confirm: String,
    pub cancel: String,
    pub bounds: Rectangle,
}

/// A field over the window: renaming a tab or a group, or searching the scrollback.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub label: String,
    pub value: String,
    pub search: bool,
    pub bounds: Rectangle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Files {
    pub label: String,
    pub rows: Vec<FileRow>,
    /// The sidebar has the keyboard.
    pub focused: bool,
    /// The row the keyboard moves from.
    pub cursor: Option<u64>,
    pub bounds: Rectangle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileRow {
    /// Its path's hash, or none for a note in place of a folder's contents.
    pub hash: Option<u64>,
    pub name: String,
    pub depth: usize,
    /// For a folder, whether it is open.
    pub expanded: Option<bool>,
    pub selected: bool,
    pub bounds: Rectangle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Agents {
    /// What each card says, whether a click shows its session, and an id from what it
    /// stands for, so a request finds it after cards move between sections.
    pub rows: Vec<(String, bool, u64)>,
    pub bounds: Rectangle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub text: String,
    /// What its button offers to do.
    pub action: Option<String>,
    pub bounds: Rectangle,
}

/// The card over a pane whose session is not running there.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub pane: PaneId,
    pub lines: Vec<String>,
    /// What changed, said once when it does: the card's first lines, without a countdown.
    pub news: String,
    /// The card's own button, then Close; a banner has none.
    pub buttons: Vec<String>,
    pub bounds: Rectangle,
}

pub fn gather(app: &App, window: window::Id, scene: &Scene) -> Extras {
    let Some(state) = app.windows.get(&window) else {
        return Extras::default();
    };
    let size = state.size;
    let centred = |card: Size| {
        Rectangle::new(
            Point::new(
                ((size.width - card.width) / 2.0).max(0.0),
                ((size.height - card.height) / 2.0).max(0.0),
            ),
            card,
        )
    };
    let overlay = app.overlays.get(&window);
    let palette = match overlay {
        Some(Overlay::Palette(palette)) => {
            let options: Vec<(String, String, u64)> = option_keys(palette)
                .into_iter()
                .zip(palette.options())
                .map(|(key, item)| (item.label.clone(), item.detail.clone(), key))
                .collect();
            let height =
                (PALETTE_INPUT + PALETTE_ROW * options.len().max(1) as f32).min(PALETTE_HEIGHT);
            Some(Palette {
                label: palette.placeholder().to_owned(),
                query: palette.query().to_owned(),
                selected: palette.selected(),
                bounds: centred(Size::new(PALETTE_WIDTH, height)),
                options,
            })
        }
        _ => None,
    };
    let dialog = overlay
        .and_then(|overlay| crate::chrome::overlay_dialog(app, window, overlay))
        .map(|dialog| Dialog {
            title: dialog.title,
            // What a paste would type, or what would be trashed or run, is heard too.
            detail: match dialog.preview {
                Some(preview) => format!("{} {preview}", dialog.detail),
                None => dialog.detail,
            },
            confirm: dialog.confirm.to_owned(),
            cancel: dialog.cancel.to_owned(),
            bounds: centred(DIALOG_SIZE),
        });
    let under_bar = Rectangle::new(
        Point::new(scene.panel.bounds.x, scene.panel.bounds.y),
        PROMPT_SIZE,
    );
    let prompt = match overlay {
        Some(Overlay::RenameTab(renaming)) => Some(Prompt {
            label: "Tab name".to_owned(),
            value: renaming.draft.clone(),
            search: false,
            bounds: under_bar,
        }),
        Some(Overlay::GroupPanel(group)) => state.group(*group).map(|group| Prompt {
            label: "Group name".to_owned(),
            value: group.name.clone(),
            search: false,
            bounds: under_bar,
        }),
        Some(Overlay::Search(search)) => Some(Prompt {
            label: "Search the scrollback".to_owned(),
            value: search.query().to_owned(),
            search: true,
            bounds: Rectangle::new(
                Point::new(0.0, scene.panel.bounds.y - crate::search::BAR_HEIGHT),
                Size::new(size.width, crate::search::BAR_HEIGHT),
            ),
        }),
        _ => None,
    };
    let body = scene.panel.bounds;
    let files = state.files.as_ref().map(|panel| files(panel, body));
    let agents = state.agents_sidebar.then(|| Agents {
        rows: agent_rows(crate::agents_sidebar::entries(app, window))
            .into_iter()
            .map(|(words, session, key)| (words, session.is_some(), key))
            .collect(),
        bounds: Rectangle::new(
            Point::new(size.width - crate::agents_sidebar::WIDTH, body.y),
            Size::new(crate::agents_sidebar::WIDTH, body.height),
        ),
    });
    let notice = app.notice.as_ref().map(|notice| Notice {
        text: notice.text.clone(),
        action: notice.action.map(|(label, _)| label.to_owned()),
        bounds: Rectangle::new(
            Point::new(
                size.width - NOTICE_MARGIN - NOTICE_SIZE.width,
                size.height - NOTICE_MARGIN - NOTICE_SIZE.height,
            ),
            NOTICE_SIZE,
        ),
    });
    let mut cards: Vec<Card> = Vec::new();
    for placed in scene.panes() {
        if cards.iter().all(|card| card.pane != placed.pane)
            && let Some(card) = card(app, placed.pane, placed.bounds)
        {
            cards.push(card);
        }
    }
    let menu = match overlay {
        Some(Overlay::Menu(menu)) => Some(menu_of(menu, size)),
        _ => None,
    };
    Extras {
        palette,
        dialog,
        prompt,
        files,
        agents,
        notice,
        cards,
        menu,
    }
}

pub(super) fn menu_of(menu: &crate::drawn_menu::DrawnMenu, window: Size) -> Menu {
    let choices = menu
        .lines
        .iter()
        .enumerate()
        .filter_map(|(line, each)| match each {
            crate::drawn_menu::Line::Choice { label, .. } => Some(MenuChoice {
                line: line as u64,
                label: label.clone(),
                under: menu.heading_of(line).map(str::to_owned),
                selected: menu.selected == Some(line),
            }),
            _ => None,
        })
        .collect();
    Menu {
        choices,
        bounds: menu.bounds(window),
    }
}

fn files(panel: &FilesPanel, body: Rectangle) -> Files {
    let shown = panel.shown();
    let cursor = panel.selection.cursor.as_deref().map(ids::hash_of);
    let at = panel
        .selection
        .cursor
        .as_ref()
        .and_then(|cursor| shown.order.iter().position(|path| path == cursor))
        .unwrap_or(0);
    let first = at.saturating_sub(MOST_FILES_ROWS / 2);
    let top = body.y + FILES_HEADER - panel.scroll.0;
    let rows = shown
        .rows
        .iter()
        .enumerate()
        .skip(first)
        .take(MOST_FILES_ROWS)
        .map(|(index, row)| {
            let bounds = Rectangle::new(
                Point::new(0.0, top + index as f32 * crate::files::view::ROW_HEIGHT),
                Size::new(crate::files::WIDTH, crate::files::view::ROW_HEIGHT),
            );
            file_row(panel, row, bounds)
        })
        .collect();
    let label = match &panel.place {
        Place::Folder(root) => root.file_name().map_or_else(
            || root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        ),
        Place::Elsewhere(host) => format!("Files on {host}"),
        Place::Unknown => "Files".to_owned(),
    };
    Files {
        label: perilune_safety::text::strip(&label),
        rows,
        focused: panel.focused,
        cursor,
        bounds: Rectangle::new(
            Point::new(0.0, body.y),
            Size::new(crate::files::WIDTH, body.height),
        ),
    }
}

fn file_row(panel: &FilesPanel, row: &crate::files::tree::Row, bounds: Rectangle) -> FileRow {
    use crate::files::tree::{Kind, Row};
    let strip = perilune_safety::text::strip;
    match row {
        Row::Entry {
            entry,
            depth,
            expanded,
        } => FileRow {
            hash: Some(ids::hash_of(&entry.path)),
            name: strip(&entry.name),
            depth: *depth,
            expanded: (entry.kind == Kind::Dir).then_some(*expanded),
            selected: panel.selection.contains(&entry.path),
            bounds,
        },
        Row::Hit { entry, place } => FileRow {
            hash: Some(ids::hash_of(&entry.path)),
            name: strip(&format!("{}, in {place}", entry.name)),
            depth: 0,
            expanded: None,
            selected: panel.selection.contains(&entry.path),
            bounds,
        },
        Row::Up { entry } => FileRow {
            hash: Some(ids::hash_of(&entry.path)),
            name: "Up a folder".to_owned(),
            depth: 0,
            expanded: None,
            selected: panel.selection.contains(&entry.path),
            bounds,
        },
        Row::Note { depth, text } => FileRow {
            hash: None,
            name: strip(text),
            depth: *depth,
            expanded: None,
            selected: false,
            bounds,
        },
    }
}

/// A remote pane's card, saying how its link stands, or the banner over a pane whose
/// session ended or never started.
fn card(app: &App, pane: PaneId, within: Rectangle) -> Option<Card> {
    let shown = app.panes.get(&pane)?;
    let (lines, buttons) = match shown
        .host()
        .and_then(|host| crate::remote_view::says(shown, host.as_str()))
    {
        Some((lines, again, _)) => (lines, vec![again.to_owned(), "Close".to_owned()]),
        None => (
            vec![
                crate::chrome::banner(shown)?,
                "Close this pane with Cmd-W.".to_owned(),
            ],
            Vec::new(),
        ),
    };
    let news = lines.iter().take(2).cloned().collect::<Vec<_>>().join(" ");
    Some(Card {
        pane,
        lines,
        news,
        buttons,
        bounds: Rectangle::new(
            Point::new(within.x + CARD_MARGIN, within.y + CARD_MARGIN),
            Size::new(
                CARD_SIZE
                    .width
                    .min((within.width - 2.0 * CARD_MARGIN).max(0.0)),
                CARD_SIZE.height,
            ),
        ),
    })
}

/// What a card's own button does.
pub fn card_action(app: &App, pane: PaneId) -> Option<ReconnectAction> {
    let shown = app.panes.get(&pane)?;
    let host = shown.host()?;
    crate::remote_view::says(shown, host.as_str()).map(|(_, _, action)| action)
}

/// Each palette option's id, from its name and what it says besides.
pub fn option_keys(palette: &crate::palette::PaletteState) -> Vec<u64> {
    numbered(
        palette
            .options()
            .map(|item| (item.label.as_str(), item.detail.as_str())),
    )
}

/// Agent cards as `entries` gives them, each with its id in place of what it stands for.
pub fn agent_rows<S>(entries: Vec<(String, S, u64)>) -> Vec<(String, S, u64)> {
    let keys = numbered(entries.iter().map(|(_, _, identity)| *identity));
    entries
        .into_iter()
        .zip(keys)
        .map(|((words, session, _), key)| (words, session, key))
        .collect()
}

/// An id for each of `items` from the item and how many alike came before it, so items
/// alike are told apart and no two siblings share an id, which a screen reader's tree
/// would refuse.
fn numbered<T: std::hash::Hash + PartialEq>(items: impl IntoIterator<Item = T>) -> Vec<u64> {
    let mut seen: Vec<T> = Vec::new();
    items
        .into_iter()
        .map(|item| {
            let alike = seen.iter().filter(|before| **before == item).count();
            let key = ids::hash_of(&(&item, alike));
            seen.push(item);
            key
        })
        .collect()
}
