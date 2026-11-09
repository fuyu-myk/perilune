//! Draws `peri log`: the graph with each commit's labels and subject, a commit's files
//! under it when expanded, and a file's change side by side over the list.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use super::actions::Op;
use super::git::{Commit, GitRef};
use super::graph::Cell;
use super::state::{Item, Log};
use crate::agents::{titled, wrap_fit};
use perilune_safety::text::strip;

/// The graph is cut past this many columns of lanes.
const MAX_LANES: usize = 16;
const MAX_QUESTION_LINES: usize = 4;
const BAR: Color = Color::Indexed(7);
const ON_BAR: Color = Color::Indexed(0);
const ORANGE: Color = Color::Indexed(208);
const ACCENT: Color = Color::Cyan;

/// What the keys are doing besides browsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Browse,
    /// A name for a new branch at a commit, being typed.
    Name {
        commit: usize,
        text: String,
    },
    Confirm {
        question: String,
        op: Op,
    },
}

/// Where things were drawn, so a click can find what it landed on.
#[derive(Debug, Default)]
pub struct Hits {
    pub list: Rect,
    pub items: Vec<(Rect, usize)>,
    pub answers: Vec<(Rect, bool)>,
    pub back: Option<Rect>,
}

/// Colours as they are, or darker on the light bar of the selected line.
#[derive(Debug, Clone, Copy)]
struct Tone {
    light: bool,
}

impl Tone {
    fn lane(self, lane: usize) -> Color {
        const LANES: [Color; 6] = [
            Color::Cyan,
            Color::Magenta,
            Color::Blue,
            Color::Yellow,
            Color::Green,
            Color::Red,
        ];
        const ON_BAR: [Color; 6] = [
            Color::Indexed(30),
            Color::Indexed(127),
            Color::Indexed(25),
            Color::Indexed(136),
            Color::Indexed(28),
            Color::Indexed(124),
        ];
        let lanes = if self.light { ON_BAR } else { LANES };
        lanes[lane % lanes.len()]
    }

    fn pick(self, plain: Color, on_bar: Color) -> Color {
        if self.light { on_bar } else { plain }
    }

    fn local(self) -> Color {
        self.pick(Color::Blue, Color::Indexed(25))
    }

    fn pushed(self) -> Color {
        self.pick(Color::Indexed(141), Color::Indexed(91))
    }

    fn tag(self) -> Color {
        self.pick(Color::Yellow, Color::Indexed(136))
    }

    fn added(self) -> Color {
        self.pick(Color::Green, Color::Indexed(28))
    }

    fn removed(self) -> Color {
        self.pick(Color::Red, Color::Indexed(124))
    }
}

pub fn draw(frame: &mut Frame, log: &mut Log, mode: &Mode) -> Hits {
    let mut hits = Hits::default();
    let width = frame.area().width;
    let footer = footer_lines(log, mode, width);
    let heading = header_lines(log, mode, width);
    let [header, body, footer_area] = Layout::vertical([
        Constraint::Length(u16::try_from(heading.len()).unwrap_or(1).max(1)),
        Constraint::Fill(1),
        Constraint::Length(u16::try_from(footer.len()).unwrap_or(1)),
    ])
    .areas(frame.area());
    if log.open.is_some() {
        draw_open(frame, header, body, log, &mut hits);
    } else {
        frame.render_widget(Paragraph::new(heading), header);
        draw_list(frame, body, log, &mut hits);
    }
    if matches!(mode, Mode::Confirm { .. }) && footer_area.height > 0 {
        let y = footer_area.bottom() - 1;
        hits.answers
            .push((Rect::new(footer_area.x + 1, y, 7, 1), true));
        hits.answers
            .push((Rect::new(footer_area.x + 11, y, 6, 1), false));
    }
    frame.render_widget(Paragraph::new(footer), footer_area);
    hits
}

/// The title and key hints, the hints wrapping under it when the terminal is narrow.
fn header_lines(log: &Log, mode: &Mode, width: u16) -> Vec<Line<'static>> {
    let hints = match mode {
        Mode::Name { .. } => "↵ make it · esc cancel",
        Mode::Confirm { .. } => "y yes · n no",
        Mode::Browse => "↵ open · c checkout · b branch · p pick · v revert · y copy · q quit",
    };
    let title = format!(" History · {}", strip(&log.name));
    titled(Span::raw(title).bold(), hints, width)
}

fn footer_lines(log: &Log, mode: &Mode, width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width);
    match mode {
        Mode::Name { text, .. } => vec![Line::from(vec![
            Span::styled(" New branch name: ", Style::new().fg(ORANGE).bold()),
            Span::raw(text.clone()),
            Span::raw("█").fg(ACCENT),
        ])],
        Mode::Confirm { question, .. } => {
            let mut lines: Vec<Line> =
                wrap_fit(question, width.saturating_sub(1), MAX_QUESTION_LINES)
                    .into_iter()
                    .map(|line| Line::styled(format!(" {line}"), Style::new().fg(ORANGE)))
                    .collect();
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled("[y] Yes", Style::new().fg(ACCENT).bold()),
                Span::raw("   "),
                Span::styled("[n] No", Style::new().bold()),
            ]));
            lines
        }
        Mode::Browse if log.status.is_empty() => Vec::new(),
        Mode::Browse => {
            let status = log.status.lines().next().unwrap_or_default();
            vec![Line::from(format!(" {}", strip(status))).dim()]
        }
    }
}

fn draw_list(frame: &mut Frame, area: Rect, log: &mut Log, hits: &mut Hits) {
    hits.list = area;
    if log.items.is_empty() {
        frame.render_widget(Paragraph::new(" No commits yet.").dim(), area);
        return;
    }
    let height = usize::from(area.height);
    if log.selected < log.offset {
        log.offset = log.selected;
    } else if log.selected >= log.offset + height {
        log.offset = log.selected + 1 - height;
    }
    let lanes = log
        .rows
        .iter()
        .map(|row| row.cells.len().max(row.below.len()))
        .max()
        .unwrap_or(1)
        .min(MAX_LANES);
    let now = super::now_unix();
    let width = usize::from(area.width);
    let lines: Vec<Line> = log
        .items
        .iter()
        .enumerate()
        .skip(log.offset)
        .take(height)
        .map(|(index, item)| {
            let selected = index == log.selected;
            let tone = Tone { light: selected };
            let y = area.y + u16::try_from(index - log.offset).unwrap_or(0);
            hits.items
                .push((Rect::new(area.x, y, area.width, 1), index));
            let line = item_line(log, *item, lanes, width, now, tone);
            if selected {
                line.style(Style::new().bg(BAR).fg(ON_BAR))
            } else {
                line
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn graph(cells: &[Cell], lanes: usize, tone: Tone) -> Vec<Span<'static>> {
    let mut spans = Vec::with_capacity(lanes * 2 + 1);
    for at in 0..lanes {
        let cell = cells.get(at).copied().unwrap_or(Cell {
            own: (' ', None),
            right: (' ', None),
        });
        for (glyph, lane) in [cell.own, cell.right] {
            let style = lane.map_or_else(Style::new, |lane| Style::new().fg(tone.lane(lane)));
            spans.push(Span::styled(glyph.to_string(), style));
        }
    }
    spans.push(Span::raw(" "));
    spans
}

fn item_line(
    log: &Log,
    item: Item,
    lanes: usize,
    width: usize,
    now: u64,
    tone: Tone,
) -> Line<'static> {
    let at = item.commit();
    let (Some(commit), Some(row)) = (log.commits.get(at), log.rows.get(at)) else {
        return Line::default();
    };
    match item {
        Item::Commit(_) => {
            let mut spans = graph(&row.cells, lanes, tone);
            spans.extend(labels(&commit.refs, tone));
            let used: usize = spans.iter().map(Span::width).sum();
            let ago = perilune_client::ago(now, commit.time_unix);
            // Short of room, the author goes, then the hash, before the time is cut off.
            let right = [
                format!(" {} · {} · {ago}", commit.author, short(commit)),
                format!(" {} · {ago}", short(commit)),
                format!(" {ago}"),
            ]
            .into_iter()
            .find(|right| used + right.width() + MIN_SUBJECT <= width)
            .unwrap_or_else(|| format!(" {ago}"));
            let room = width.saturating_sub(used + right.width());
            let subject = wrap_fit(&commit.subject, room.max(1), 1).concat();
            let pad = room.saturating_sub(subject.width());
            spans.push(Span::raw(subject));
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::raw(right).dim());
            Line::from(spans)
        }
        Item::About(_) => {
            let mut spans = graph(&row.below, lanes, tone);
            spans.push(
                Span::raw(format!(
                    "  {} · {} · {} ago",
                    commit.hash,
                    commit.author,
                    perilune_client::ago(now, commit.time_unix)
                ))
                .dim(),
            );
            Line::from(spans)
        }
        Item::File(_, file) => {
            let mut spans = graph(&row.below, lanes, tone);
            let Some(changed) = log.file(at, file) else {
                return Line::from(spans);
            };
            let counts = match (changed.added, changed.removed) {
                (Some(added), Some(removed)) => vec![
                    Span::styled(format!("+{added}"), Style::new().fg(tone.added())),
                    Span::raw(" "),
                    Span::styled(format!("−{removed}"), Style::new().fg(tone.removed())),
                ],
                _ => vec![Span::raw("binary").dim()],
            };
            let path = match &changed.old_path {
                Some(old) => format!("{} ← {}", strip(&changed.path), strip(old)),
                None => strip(&changed.path),
            };
            let counted: usize = counts.iter().map(Span::width).sum();
            let used: usize = spans.iter().map(Span::width).sum::<usize>() + 2;
            let room = width.saturating_sub(used + counted + 1);
            let path = wrap_fit(&path, room.max(1), 1).concat();
            let pad = room.saturating_sub(path.width());
            spans.push(Span::raw(format!("  {path}")));
            spans.push(Span::raw(" ".repeat(pad + 1)));
            spans.extend(counts);
            Line::from(spans)
        }
        Item::Failed(_) => {
            let mut spans = graph(&row.below, lanes, tone);
            let error = match log.expanded.get(&commit.hash) {
                Some(Err(error)) => error.clone(),
                _ => String::new(),
            };
            spans.push(Span::styled(
                format!("  Could not read its files: {error}"),
                Style::new().fg(tone.removed()),
            ));
            Line::from(spans)
        }
    }
}

/// The least of a subject worth keeping beside the author and hash.
const MIN_SUBJECT: usize = 6;

fn short(commit: &Commit) -> String {
    commit.hash.get(..7).unwrap_or(&commit.hash).to_owned()
}

/// Labels for the refs at a commit: local branches blue with a target, pushed ones and
/// remotes purple with a cloud, tags yellow, a detached HEAD orange.
fn labels(refs: &[GitRef], tone: Tone) -> Vec<Span<'static>> {
    let remotes: Vec<&str> = refs
        .iter()
        .filter_map(|git_ref| match git_ref {
            GitRef::Remote(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let pushed = |local: &str| {
        remotes.iter().any(|remote| {
            remote
                .split_once('/')
                .is_some_and(|(_, name)| name == local)
        })
    };
    let mut spans = Vec::new();
    let mut label = |text: String, style: Style| {
        spans.push(Span::styled(text, style));
        spans.push(Span::raw(" "));
    };
    for git_ref in refs {
        match git_ref {
            GitRef::Head => label("HEAD".into(), Style::new().fg(ORANGE).bold()),
            GitRef::Local { name, head } => {
                let style = if pushed(name) {
                    Style::new().fg(tone.pushed())
                } else {
                    Style::new().fg(tone.local())
                };
                let glyph = if pushed(name) { "☁" } else { "◎" };
                let style = if *head { style.bold() } else { style };
                label(format!("{glyph} {name}"), style);
            }
            GitRef::Remote(name) => {
                let local = name.split_once('/').map(|(_, branch)| branch);
                let shown_by_local = refs.iter().any(|other| {
                    matches!(other, GitRef::Local { name: mine, .. } if Some(mine.as_str()) == local)
                });
                if !shown_by_local {
                    label(format!("☁ {name}"), Style::new().fg(tone.pushed()));
                }
            }
            GitRef::Tag(name) => label(format!("◆ {name}"), Style::new().fg(tone.tag())),
        }
    }
    spans
}

fn draw_open(frame: &mut Frame, header: Rect, body: Rect, log: &mut Log, hits: &mut Hits) {
    let Some(open) = log.open.as_mut() else {
        return;
    };
    let commit = log.commits.get(open.commit);
    let path = log
        .commits
        .get(open.commit)
        .and_then(|commit| log.expanded.get(&commit.hash))
        .and_then(|files| files.as_ref().ok())
        .and_then(|files| files.get(open.file))
        .map(|file| strip(&file.path))
        .unwrap_or_default();
    let back = "‹ History ";
    hits.back = Some(Rect::new(header.x, header.y, back.width() as u16, 1));
    let about = commit.map_or_else(String::new, |commit| {
        format!(" {} {}", short(commit), commit.subject)
    });
    let hints = "↑↓ scroll · esc back ";
    let used = back.width() + path.width() + hints.width();
    let about = wrap_fit(
        &about,
        usize::from(header.width).saturating_sub(used).max(1),
        1,
    )
    .concat();
    let pad = usize::from(header.width).saturating_sub(used + about.width());
    frame.render_widget(
        Line::from(vec![
            Span::styled(back, Style::new().fg(ACCENT)),
            Span::raw(path).bold(),
            Span::raw(about).dim(),
            Span::raw(" ".repeat(pad)),
            Span::raw(hints).dim(),
        ]),
        header,
    );
    open.height = usize::from(body.height);
    open.total = super::diff::draw(frame, body, &open.sides, open.scroll);
    open.scroll_by(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_row_gives_up_the_author_before_the_time() {
        let repo = crate::log::fixtures::merged();
        let mut log = Log::new(super::super::git::Git::new(repo.path()), "repo".into());
        log.read_more().expect("history");
        let commit = &log.commits[0];
        let now = commit.time_unix + 120;
        let ago = perilune_client::ago(now, commit.time_unix);
        let row =
            |width: usize| item_line(&log, Item::Commit(0), 2, width, now, Tone { light: false });
        let wide = row(60).to_string();
        assert!(
            wide.contains(" Test · ") && wide.trim_end().ends_with(&ago),
            "{wide}"
        );
        let narrow = row(32);
        let text = narrow.to_string();
        assert!(narrow.width() <= 32, "{text:?}");
        assert!(
            !text.contains(" Test · ") && text.trim_end().ends_with(&ago),
            "{text}"
        );
    }

    fn shown(refs: &[GitRef]) -> Vec<(String, Option<Color>)> {
        labels(refs, Tone { light: false })
            .into_iter()
            .filter(|span| !span.content.trim().is_empty())
            .map(|span| (span.content.into_owned(), span.style.fg))
            .collect()
    }

    #[test]
    fn pushed_branches_are_purple_clouds_and_local_ones_blue_targets() {
        let refs = [
            GitRef::Local {
                name: "main".into(),
                head: true,
            },
            GitRef::Remote("origin/main".into()),
            GitRef::Local {
                name: "sketch".into(),
                head: false,
            },
            GitRef::Remote("origin/old".into()),
            GitRef::Tag("v1".into()),
        ];
        assert_eq!(
            shown(&refs),
            [
                ("☁ main".into(), Some(Color::Indexed(141))),
                ("◎ sketch".into(), Some(Color::Blue)),
                ("☁ origin/old".into(), Some(Color::Indexed(141))),
                ("◆ v1".into(), Some(Color::Yellow)),
            ]
        );
    }
}
