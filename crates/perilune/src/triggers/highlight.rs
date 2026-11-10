//! The colours triggers give the text they match, worked out for the rows a pane draws,
//! so scrolling back through history colours what it reaches. They are kept until the
//! screen, the rows drawn or the triggers change, so an idle pane matches nothing.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use perilune_term::Screen;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::index::Line;
use perilune_term::alacritty_terminal::term::TermMode;

use super::line::{self, LineText};
use super::{Allowance, Paint, Rules};
use crate::blocks::Shown;
use crate::folds::Row;

/// Columns `start..=end` of one row, coloured by one trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub paint: Paint,
}

/// Each drawn row's spans, by line.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Highlights {
    lines: Vec<(Line, Vec<Span>)>,
}

impl Highlights {
    /// The spans on `line`, the first listed trigger's first.
    pub fn on(&self, line: Line) -> &[Span] {
        self.lines
            .binary_search_by_key(&line, |(at, _)| *at)
            .map_or(&[], |at| &self.lines[at].1)
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Each line with spans, top first.
    pub fn lines(&self) -> impl Iterator<Item = (Line, &[Span])> {
        self.lines
            .iter()
            .map(|(line, spans)| (*line, spans.as_slice()))
    }

    /// How the cell in `column` is coloured: by the first listed trigger that matched it.
    pub fn paint_at(spans: &[Span], column: usize) -> Option<Paint> {
        spans
            .iter()
            .find(|span| (span.start..=span.end).contains(&column))
            .map(|span| span.paint)
    }
}

/// The time finding may take for one frame, a quarter of a 60 Hz frame. What is found
/// by then is drawn, and kept until the screen changes.
const FIND_TIME: Duration = Duration::from_millis(4);
/// Matches one trigger colours in one piece of a line. Some regexes take longer for each
/// match the more there are, and past this many more colour adds little.
pub const MAX_MATCHES: usize = 256;

/// The spans on the rows `shown` draws.
pub fn find<T>(term: &Term<T>, shown: &Shown, rules: &Rules) -> Highlights {
    find_within(term, shown, rules, FIND_TIME)
}

/// The spans found on the rows `shown` draws within `limit`.
pub fn find_within<T>(term: &Term<T>, shown: &Shown, rules: &Rules, limit: Duration) -> Highlights {
    if !rules.paints() || term.mode().contains(TermMode::ALT_SCREEN) {
        return Highlights::default();
    }
    let mut allowance = Allowance::new(limit);
    let line_of = |row: i64| Line(i32::try_from(row - shown.history).unwrap_or(i32::MAX));
    let mut spans = BTreeMap::new();
    for (first, last) in runs(shown.view.rows()) {
        let last = line_of(last);
        // Back to where the top row's line starts, so a match begun above it still counts.
        let mut at = line::start_of(term, line_of(first));
        while at <= last && allowance.left() {
            let text = line::read(term, at);
            if is_output(shown, shown.history + i64::from(at.0)) {
                paint(&text, rules, &mut spans, &mut allowance);
            }
            at = text.last + 1;
        }
    }
    Highlights {
        lines: spans.into_iter().collect(),
    }
}

/// Each stretch of rows that shows consecutive lines, as its first and last line.
fn runs(rows: &[Row]) -> Vec<(i64, i64)> {
    let mut runs: Vec<(i64, i64)> = Vec::new();
    for row in rows {
        match (row, runs.last_mut()) {
            (Row::Line(line), Some((_, last))) if *line == *last + 1 => *last = *line,
            (Row::Line(line), _) => runs.push((*line, *line)),
            (Row::Fold(_) | Row::Blank, _) => {}
        }
    }
    runs
}

/// Whether the line starting on `row` is output: any line before the shell marks a
/// prompt, and after that only lines a command printed.
fn is_output(shown: &Shown, row: i64) -> bool {
    let blocks = &shown.blocks;
    if blocks.first().is_none_or(|first| row < first.prompt) {
        return true;
    }
    // Blocks follow one another, so the last to start at or above the row holds it.
    let holding = blocks.partition_point(|block| block.prompt <= row);
    blocks[..holding].last().is_some_and(|block| {
        block
            .output_lines()
            .is_some_and(|(start, end)| (start..=end).contains(&row))
    })
}

/// Adds the spans of each match in `text`, trigger by trigger in the order listed.
fn paint(
    text: &LineText,
    rules: &Rules,
    spans: &mut BTreeMap<Line, Vec<Span>>,
    allowance: &mut Allowance,
) {
    let matching = rules.painting(&text.text);
    allowance.spend(text.text.len(), rules.painting_rules() + matching.len());
    for rule in matching {
        let Some(paint) = rule.paint else {
            continue;
        };
        for found in rule.regex.find_iter(&text.text).take(MAX_MATCHES) {
            let first = text
                .cells
                .partition_point(|(byte, _)| *byte < found.start());
            let end = text.cells.partition_point(|(byte, _)| *byte < found.end());
            let mut current: Option<(Line, Span)> = None;
            for (_, point) in &text.cells[first..end] {
                match current.as_mut() {
                    Some((line, span)) if *line == point.line => span.end = point.column.0,
                    _ => {
                        if let Some((line, span)) = current.take() {
                            spans.entry(line).or_default().push(span);
                        }
                        let column = point.column.0;
                        let span = Span {
                            start: column,
                            end: column,
                            paint,
                        };
                        current = Some((point.line, span));
                    }
                }
            }
            if let Some((line, span)) = current {
                spans.entry(line).or_default().push(span);
            }
        }
    }
}

/// What a pane's highlights were worked out from.
#[derive(Debug, PartialEq, Eq)]
struct Key {
    generation: u64,
    rules: u64,
    rows: Vec<Row>,
}

/// A pane's highlights, kept while nothing they depend on changes.
#[derive(Debug, Default)]
pub struct HighlightCache {
    key: Option<Key>,
    highlights: Arc<Highlights>,
    empty: Arc<Highlights>,
}

impl HighlightCache {
    pub fn get<L: EventListener + Clone>(
        &mut self,
        screen: &Screen<L>,
        shown: &Shown,
        rules: &Rules,
    ) -> Arc<Highlights> {
        if !rules.paints() {
            return Arc::clone(&self.empty);
        }
        let (generation, version) = (screen.generation(), rules.version());
        let kept = self.key.as_ref().is_some_and(|key| {
            key.generation == generation && key.rules == version && key.rows == shown.view.rows()
        });
        if !kept {
            self.highlights = Arc::new(find(screen.term(), shown, rules));
            self.key = Some(Key {
                generation,
                rules: version,
                rows: shown.view.rows().to_vec(),
            });
        }
        Arc::clone(&self.highlights)
    }
}

#[cfg(test)]
mod tests {
    use perilune_term::Screen;
    use std::time::Duration;

    use perilune_term::alacritty_terminal::grid::Scroll;

    use super::*;
    use crate::marks::PromptMarks;
    use crate::pane::PaneListener;
    use crate::triggers::tests::trigger;

    fn red() -> Paint {
        Paint {
            foreground: Some("red".parse().unwrap()),
            background: None,
        }
    }

    fn span(start: usize, end: usize) -> Span {
        Span {
            start,
            end,
            paint: red(),
        }
    }

    fn screen(columns: usize, lines: usize, bytes: &[u8]) -> Screen<PaneListener> {
        crate::triggers::line::tests::screen(columns, lines, bytes)
    }

    fn found(screen: &Screen<PaneListener>, marks: &PromptMarks, regex: &str) -> Highlights {
        let shown = Shown::of(screen.term(), marks);
        find(screen.term(), &shown, &Rules::compile(&[trigger(regex)]))
    }

    #[test]
    fn matches_are_coloured_where_they_are_drawn() {
        let screen = screen(20, 3, b"an error here\r\nok");
        let highlights = found(&screen, &PromptMarks::default(), "error");
        assert_eq!(highlights.on(Line(0)), [span(3, 7)]);
        assert!(highlights.on(Line(1)).is_empty());
    }

    #[test]
    fn a_match_across_a_wrap_colours_both_rows() {
        let screen = screen(6, 3, b"xxxxerror");
        let highlights = found(&screen, &PromptMarks::default(), "error");
        assert_eq!(highlights.on(Line(0)), [span(4, 5)]);
        assert_eq!(highlights.on(Line(1)), [span(0, 2)]);
    }

    #[test]
    fn a_line_that_starts_above_the_view_is_matched_whole() {
        // Rows: "abcdef" "xxxxxe" "rror" "end"; the view shows the middle two.
        let mut screen = screen(6, 2, b"abcdefxxxxxerror\r\nend");
        screen.term_mut().scroll_display(Scroll::Delta(1));
        let highlights = found(&screen, &PromptMarks::default(), r"^abc\w+");
        assert_eq!(highlights.on(Line(-1)), [span(0, 5)], "{highlights:?}");
        assert_eq!(highlights.on(Line(0)), [span(0, 3)]);
    }

    #[test]
    fn only_output_is_coloured_once_the_shell_marks_its_prompts() {
        let mut screen = screen(30, 5, b"");
        let mut marks = PromptMarks::default();
        let session = concat!(
            "error before\r\n",
            "\x1b]133;A\x07$ \x1b]133;B\x07echo error\r\n",
            "\x1b]133;C\x07error out\r\n",
            "\x1b]133;D;0\x07\x1b]133;A\x07$ error",
        );
        screen.feed(session.as_bytes(), |term, segment, marker| {
            marks.observe(term, segment.len(), marker)
        });
        let highlights = found(&screen, &marks, "error");
        assert_eq!(highlights.on(Line(0)), [span(0, 4)], "before any prompt");
        assert!(highlights.on(Line(1)).is_empty(), "the command line");
        assert_eq!(highlights.on(Line(2)), [span(0, 4)]);
        assert!(highlights.on(Line(3)).is_empty(), "the prompt");
    }

    #[test]
    fn nothing_is_coloured_under_a_full_screen_program() {
        let screen = screen(20, 3, b"error\r\n\x1b[?1049herror");
        assert_eq!(
            found(&screen, &PromptMarks::default(), "error"),
            Highlights::default()
        );
    }

    #[test]
    fn the_first_listed_trigger_colours_where_two_overlap() {
        let screen = screen(20, 2, b"warning");
        let blue = trigger("warn");
        let green = perilune_config::TriggerConfig {
            foreground: Some("green".parse().unwrap()),
            ..trigger("warning")
        };
        let shown = Shown::of(screen.term(), &PromptMarks::default());
        let highlights = find(screen.term(), &shown, &Rules::compile(&[blue, green]));
        let spans = highlights.on(Line(0));
        assert_eq!(Highlights::paint_at(spans, 2), Some(red()));
        let green = Highlights::paint_at(spans, 5).and_then(|paint| paint.foreground);
        assert_eq!(green, Some("green".parse().unwrap()));
        assert_eq!(Highlights::paint_at(spans, 9), None);
    }

    #[test]
    fn a_frame_stops_finding_once_its_time_is_spent() {
        let screen = screen(20, 3, b"error one\r\nerror two");
        let shown = Shown::of(screen.term(), &PromptMarks::default());
        let rules = Rules::compile(&[trigger("error")]);
        let found = find_within(screen.term(), &shown, &rules, Duration::ZERO);
        assert_eq!(found.on(Line(0)), [span(0, 4)]);
        assert!(found.on(Line(1)).is_empty(), "{found:?}");
    }

    #[test]
    fn each_trigger_colours_only_so_many_matches_in_a_line() {
        let screen = screen(400, 2, "x".repeat(300).as_bytes());
        let highlights = found(&screen, &PromptMarks::default(), "x");
        assert_eq!(highlights.on(Line(0)).len(), MAX_MATCHES);
    }

    #[test]
    fn an_unchanged_screen_is_not_matched_again() {
        let mut screen = screen(20, 3, b"error");
        let marks = PromptMarks::default();
        let rules = Rules::compile(&[trigger("error")]);
        let mut cache = HighlightCache::default();
        let mut get = |screen: &Screen<PaneListener>, rules: &Rules| {
            cache.get(screen, &Shown::of(screen.term(), &marks), rules)
        };
        let first = get(&screen, &rules);
        assert!(Arc::ptr_eq(&first, &get(&screen, &rules)));
        screen.feed(b" again", |_, _, _| {});
        let fed = get(&screen, &rules);
        assert!(!Arc::ptr_eq(&first, &fed), "new output");
        let other = Rules::compile(&[trigger("again")]);
        assert!(!Arc::ptr_eq(&fed, &get(&screen, &other)), "new triggers");
    }
}
