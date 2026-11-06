use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nucleo::pattern::{CaseMatching, Normalization, Pattern};
use nucleo::{Config, Nucleo, Status, Utf32Str, Utf32String};
use perilune_safety::text::reveal_line;

use crate::item::Item;
use crate::source::{Sink, SourceKind};

const TEXT_COLUMN: usize = 0;
const HIDDEN_COLUMN: usize = 1;
const COLUMNS: u32 = 2;
const HIDDEN_MARK: &str = ".";
/// A negated substring atom: rejects every item whose hidden column holds the mark.
const EXCLUDE_HIDDEN: &str = "!.";
const TICK_TIMEOUT_MS: u64 = 10;

pub(crate) fn fill_columns(item: &Item, hidden: bool, columns: &mut [Utf32String]) {
    columns[TEXT_COLUMN] = reveal_line(&item.display).into();
    if hidden {
        columns[HIDDEN_COLUMN] = HIDDEN_MARK.into();
    }
}

/// A list row as shown: the revealed text and the char positions the query matched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Row {
    pub text: String,
    pub highlights: Vec<usize>,
}

struct Pinned {
    item: Item,
    text: String,
    matches: bool,
}

/// Background fuzzy matching over items that stream in through [`Sink`]s.
pub(crate) struct Matcher {
    nucleo: Nucleo<Item>,
    scorer: nucleo::Matcher,
    closed: Arc<AtomicBool>,
    query: String,
    filters_hidden: bool,
    excluding_hidden: bool,
    pinned: Option<Pinned>,
}

impl Matcher {
    pub fn new(kind: SourceKind, pinned: Option<Item>) -> Self {
        let config = match kind {
            SourceKind::Lines => Config::DEFAULT,
            SourceKind::Paths => Config::DEFAULT.match_paths(),
        };
        let nucleo = Nucleo::new(config.clone(), Arc::new(|| {}), None, COLUMNS);
        let mut matcher = Self {
            nucleo,
            scorer: nucleo::Matcher::new(config),
            closed: Arc::new(AtomicBool::new(false)),
            query: String::new(),
            filters_hidden: kind == SourceKind::Paths,
            excluding_hidden: false,
            pinned: pinned.map(|item| Pinned {
                text: reveal_line(&item.display),
                item,
                matches: true,
            }),
        };
        matcher.update_hidden_filter("");
        matcher
    }

    pub fn sink(&self) -> Sink {
        Sink::new(self.nucleo.injector(), Arc::clone(&self.closed))
    }

    pub fn set_query(&mut self, query: &str) {
        // Appending lets nucleo rescore only the previous matches; a trailing escape or
        // anchor changes how the old text parses, so those must rescore everything.
        let append = query.starts_with(&self.query) && !self.query.ends_with(['\\', '$']);
        self.nucleo.pattern.reparse(
            TEXT_COLUMN,
            query,
            CaseMatching::Smart,
            Normalization::Smart,
            append,
        );
        self.update_hidden_filter(query);
        self.query = query.to_owned();
        let pattern = self.nucleo.pattern.column_pattern(TEXT_COLUMN);
        if let Some(pinned) = &mut self.pinned {
            pinned.matches = highlights(pattern, &pinned.text, &mut self.scorer).is_some();
        }
    }

    fn update_hidden_filter(&mut self, query: &str) {
        let exclude = self.filters_hidden && !query.starts_with('.');
        if exclude == self.excluding_hidden {
            return;
        }
        self.excluding_hidden = exclude;
        let pattern = if exclude { EXCLUDE_HIDDEN } else { "" };
        self.nucleo.pattern.reparse(
            HIDDEN_COLUMN,
            pattern,
            CaseMatching::Respect,
            Normalization::Never,
            false,
        );
    }

    pub fn tick(&mut self) -> Status {
        self.nucleo.tick(TICK_TIMEOUT_MS)
    }

    fn shown_pinned(&self) -> Option<&Pinned> {
        self.pinned.as_ref().filter(|pinned| pinned.matches)
    }

    pub fn matched(&self) -> usize {
        self.nucleo.snapshot().matched_item_count() as usize
            + usize::from(self.shown_pinned().is_some())
    }

    pub fn total(&self) -> usize {
        self.nucleo.snapshot().item_count() as usize + usize::from(self.pinned.is_some())
    }

    pub fn get(&self, index: usize) -> Option<&Item> {
        let index = match (self.shown_pinned(), index) {
            (Some(pinned), 0) => return Some(&pinned.item),
            (Some(_), index) => index - 1,
            (None, index) => index,
        };
        let index = u32::try_from(index).ok()?;
        Some(self.nucleo.snapshot().get_matched_item(index)?.data)
    }

    pub fn rows(&mut self, range: Range<usize>) -> Vec<Row> {
        let pinned = self.pinned.as_ref().filter(|pinned| pinned.matches);
        let current = self.nucleo.pattern.column_pattern(TEXT_COLUMN);
        let snapshot = self.nucleo.snapshot();
        let shown = snapshot.pattern().column_pattern(TEXT_COLUMN);
        let scorer = &mut self.scorer;
        range
            .map_while(|index| {
                let (text, pattern) = match (pinned, index) {
                    (Some(pinned), 0) => (pinned.text.clone(), current),
                    (pinned, index) => {
                        let index = u32::try_from(index - usize::from(pinned.is_some())).ok()?;
                        let item = snapshot.get_matched_item(index)?.data;
                        (reveal_line(&item.display), shown)
                    }
                };
                let highlights = highlights(pattern, &text, scorer).unwrap_or_default();
                Some(Row { text, highlights })
            })
            .collect()
    }
}

impl Drop for Matcher {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

/// Sorted char positions of `text` matched by `pattern`, or `None` when it does not match.
fn highlights(pattern: &Pattern, text: &str, scorer: &mut nucleo::Matcher) -> Option<Vec<usize>> {
    let chars: Vec<char>;
    let haystack = if text.is_ascii() {
        Utf32Str::Ascii(text.as_bytes())
    } else {
        chars = text.chars().collect();
        Utf32Str::Unicode(&chars)
    };
    let mut indices = Vec::new();
    pattern.indices(haystack, scorer, &mut indices)?;
    indices.sort_unstable();
    indices.dedup();
    Some(indices.into_iter().map(|index| index as usize).collect())
}

/// Ticks until the background matcher is idle.
#[cfg(test)]
pub(crate) fn settle(matcher: &mut Matcher) {
    while matcher.tick().running {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matcher_with(kind: SourceKind, pinned: Option<Item>, displays: &[&str]) -> Matcher {
        let mut matcher = Matcher::new(kind, pinned);
        let sink = matcher.sink();
        displays
            .iter()
            .for_each(|display| sink.push(Item::new(*display, *display)).unwrap());
        settle(&mut matcher);
        matcher
    }

    fn shown(matcher: &mut Matcher) -> Vec<String> {
        let count = matcher.matched();
        matcher
            .rows(0..count)
            .into_iter()
            .map(|row| row.text)
            .collect()
    }

    #[test]
    fn query_filters_and_ranks_matches() {
        let mut matcher = matcher_with(SourceKind::Lines, None, &["apple", "banana", "cherry"]);
        assert_eq!((matcher.matched(), matcher.total()), (3, 3));
        matcher.set_query("an");
        settle(&mut matcher);
        assert_eq!(shown(&mut matcher), ["banana"]);
        assert_eq!((matcher.matched(), matcher.total()), (1, 3));
    }

    #[test]
    fn rows_highlight_matched_characters() {
        let mut matcher = matcher_with(SourceKind::Lines, None, &["git commit", "gc"]);
        matcher.set_query("gcm");
        settle(&mut matcher);
        let rows = matcher.rows(0..5);
        assert_eq!(rows.len(), 1);
        let marked: String = rows[0]
            .highlights
            .iter()
            .map(|&index| rows[0].text.chars().nth(index).unwrap())
            .collect();
        assert_eq!(marked, "gcm");
    }

    #[test]
    fn items_streamed_after_a_query_are_matched_too() {
        let mut matcher = matcher_with(SourceKind::Lines, None, &["one"]);
        matcher.set_query("tw");
        settle(&mut matcher);
        assert_eq!(matcher.matched(), 0);
        matcher.sink().push(Item::new("two", "2")).unwrap();
        settle(&mut matcher);
        assert_eq!(matcher.get(0).unwrap().value, "2");
    }

    #[test]
    fn pinned_item_comes_first_until_the_query_excludes_it() {
        let pinned = Item::new("New session", "new");
        let mut matcher = matcher_with(SourceKind::Lines, Some(pinned), &["work", "notes"]);
        assert_eq!(shown(&mut matcher), ["New session", "work", "notes"]);
        assert_eq!(matcher.total(), 3);
        matcher.set_query("wor");
        settle(&mut matcher);
        assert_eq!(shown(&mut matcher), ["work"]);
        matcher.set_query("ses");
        settle(&mut matcher);
        assert_eq!(matcher.get(0).unwrap().value, "new");
        matcher.set_query("");
        settle(&mut matcher);
        assert_eq!(matcher.get(0).unwrap().value, "new");
    }

    #[test]
    fn hidden_items_need_a_leading_dot_in_path_sources() {
        let mut matcher = Matcher::new(SourceKind::Paths, None);
        let sink = matcher.sink();
        sink.push_marked(Item::new(".env", ".env"), true).unwrap();
        sink.push(Item::new("env.rs", "env.rs")).unwrap();
        settle(&mut matcher);
        assert_eq!(shown(&mut matcher), ["env.rs"]);
        matcher.set_query(".en");
        settle(&mut matcher);
        assert_eq!(shown(&mut matcher), [".env"]);
        matcher.set_query("en");
        settle(&mut matcher);
        assert_eq!(shown(&mut matcher), ["env.rs"]);
    }

    #[test]
    fn rows_reveal_control_characters() {
        let mut matcher = matcher_with(SourceKind::Lines, None, &["ls\x1b[2J\u{202e}x\n"]);
        assert_eq!(shown(&mut matcher), ["ls␛[2J⟨U+202E⟩x␤"]);
    }
}
