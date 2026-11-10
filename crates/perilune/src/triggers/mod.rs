//! Triggers: regexes from `[[triggers]]` matched against what programs print. Matches are
//! coloured as each frame is drawn (see `highlight`), and lines are reported as line feeds
//! finish them (see `watch`) for notifications and tab marks (see `alert`).
//!
//! Only output counts: nothing while a full-screen program has the alternate screen, and
//! once the shell marks its prompts, nothing on the prompt and command lines.

pub mod alert;
pub mod highlight;
pub mod line;
pub mod paint;
pub mod watch;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use perilune_config::{ColorRef, TriggerConfig};
use regex::{Regex, RegexSet, RegexSetBuilder};

/// How a trigger colours what it matches; either colour may be left as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paint {
    pub foreground: Option<ColorRef>,
    pub background: Option<ColorRef>,
}

/// One enabled trigger, compiled.
#[derive(Debug)]
pub struct Rule {
    /// Its place among `[[triggers]]`, which stays put while others are disabled.
    pub index: usize,
    pub regex: Regex,
    pub name: Option<Arc<str>>,
    pub paint: Option<Paint>,
    pub notify: bool,
    pub mark_tab: bool,
}

/// Some of the rules, with one set that tells in a single pass which of them match.
#[derive(Debug, Default)]
struct Selection {
    set: Option<RegexSet>,
    members: Vec<usize>,
}

impl Selection {
    fn new(rules: &[Rule], wanted: impl Fn(&Rule) -> bool) -> Self {
        let members: Vec<usize> = (0..rules.len()).filter(|at| wanted(&rules[*at])).collect();
        let patterns = members.iter().map(|at| rules[*at].regex.as_str());
        // Each regex fits its own limit, so together they fit as many; failing that, each
        // one is tried on its own.
        let set = RegexSetBuilder::new(patterns)
            .size_limit(members.len().max(1) * TriggerConfig::COMPILED_LIMIT)
            .build()
            .ok();
        Self { set, members }
    }

    /// The members matching `text`, in the order they are listed.
    fn matching<'a>(&'a self, rules: &'a [Rule], text: &str) -> Vec<&'a Rule> {
        match &self.set {
            Some(set) => set
                .matches(text)
                .iter()
                .map(|at| &rules[self.members[at]])
                .collect(),
            None => self
                .members
                .iter()
                .map(|at| &rules[*at])
                .filter(|rule| rule.regex.is_match(text))
                .collect(),
        }
    }
}

/// The enabled triggers, compiled.
#[derive(Debug, Default)]
pub struct Rules {
    source: Vec<TriggerConfig>,
    rules: Vec<Rule>,
    painting: Selection,
    reporting: Selection,
    version: u64,
}

impl Rules {
    pub fn compile(triggers: &[TriggerConfig]) -> Self {
        static VERSIONS: AtomicU64 = AtomicU64::new(1);
        let rules: Vec<Rule> = triggers
            .iter()
            .enumerate()
            .filter(|(_, trigger)| trigger.enabled)
            .filter_map(|(index, trigger)| match trigger.compile() {
                Ok(regex) => Some(Rule {
                    index,
                    regex,
                    name: trigger.name.as_deref().map(Arc::from),
                    paint: trigger.highlights().then_some(Paint {
                        foreground: trigger.foreground,
                        background: trigger.background,
                    }),
                    notify: trigger.notify,
                    mark_tab: trigger.mark_tab,
                }),
                // Config is checked as it loads, so this only guards against a config
                // built some other way.
                Err(err) => {
                    eprintln!("perilune: trigger {index} is skipped: {err}");
                    None
                }
            })
            .collect();
        Self {
            source: triggers.to_vec(),
            painting: Selection::new(&rules, |rule| rule.paint.is_some()),
            reporting: Selection::new(&rules, |rule| rule.notify || rule.mark_tab),
            rules,
            version: VERSIONS.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Changes with every compile, so a cache knows the rules it used.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn paints(&self) -> bool {
        !self.painting.members.is_empty()
    }

    pub fn reports(&self) -> bool {
        !self.reporting.members.is_empty()
    }

    /// How many rules colour text.
    pub fn painting_rules(&self) -> usize {
        self.painting.members.len()
    }

    /// How many rules notify or mark the tab.
    pub fn reporting_rules(&self) -> usize {
        self.reporting.members.len()
    }

    /// Rules that colour text and match `text`, in the order they are listed.
    pub fn painting(&self, text: &str) -> Vec<&Rule> {
        self.painting.matching(&self.rules, text)
    }

    /// Rules that notify or mark the tab and match `text`, in the order they are listed.
    pub fn reporting(&self, text: &str) -> Vec<&Rule> {
        self.reporting.matching(&self.rules, text)
    }
}

/// Work matched between looks at the clock: characters times the regexes run over them.
/// Reading the clock costs more than matching a short line.
const CLOCK_WORK: usize = 1 << 14;

/// The time matching may take, so a trigger slow on some text is cut short rather than
/// slowing the terminal. A regex runs whole once begun, so the last may run over.
#[derive(Debug, Clone, Copy)]
pub struct Allowance {
    started: Instant,
    limit: Duration,
    work: usize,
    spent: bool,
}

impl Allowance {
    pub fn new(limit: Duration) -> Self {
        Self {
            started: Instant::now(),
            limit,
            work: 0,
            spent: false,
        }
    }

    pub fn left(&self) -> bool {
        !self.spent
    }

    /// Counts `chars` characters matched against `regexes` regexes.
    pub fn spend(&mut self, chars: usize, regexes: usize) {
        self.work = self
            .work
            .saturating_add(chars.saturating_mul(regexes.max(1)));
        if self.work >= CLOCK_WORK || self.limit.is_zero() {
            self.work = 0;
            self.spent = self.limit.is_zero() || self.started.elapsed() > self.limit;
        }
    }
}

/// The rules every pane reads, swapped whole when the config changes.
#[derive(Debug, Clone, Default)]
pub struct SharedRules(Arc<RwLock<Arc<Rules>>>);

impl SharedRules {
    pub fn new(triggers: &[TriggerConfig]) -> Self {
        Self(Arc::new(RwLock::new(Arc::new(Rules::compile(triggers)))))
    }

    pub fn current(&self) -> Arc<Rules> {
        let rules = self
            .0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(&rules)
    }

    /// Compiles `triggers` unless they are what the rules came from, so caches outlive
    /// config changes elsewhere.
    pub fn set(&self, triggers: &[TriggerConfig]) {
        if self.current().source == triggers {
            return;
        }
        let rules = Arc::new(Rules::compile(triggers));
        *self
            .0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = rules;
    }
}

/// The most of a matched line a hit carries to the app, for a notification's body.
const MAX_HIT_CHARS: usize = 512;

/// A line that matched a trigger which notifies or marks the tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The trigger's place among `[[triggers]]`.
    pub trigger: usize,
    pub name: Option<Arc<str>>,
    pub notify: bool,
    pub mark_tab: bool,
    /// The line as the grid holds it, cut short.
    pub line: String,
}

impl Hit {
    pub fn of(rule: &Rule, line: &str) -> Self {
        Self {
            trigger: rule.index,
            name: rule.name.clone(),
            notify: rule.notify,
            mark_tab: rule.mark_tab,
            line: line.chars().take(MAX_HIT_CHARS).collect(),
        }
    }
}

/// Adds `hits` to those waiting for the app, keeping the first line for each trigger, and
/// whether none were waiting, so the app is told once however much output matches.
pub fn add_hits(waiting: &mut Vec<Hit>, hits: Vec<Hit>) -> bool {
    let first = waiting.is_empty();
    for hit in hits {
        if !waiting.iter().any(|kept| kept.trigger == hit.trigger) {
            waiting.push(hit);
        }
    }
    first && !waiting.is_empty()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn trigger(regex: &str) -> TriggerConfig {
        TriggerConfig {
            foreground: Some("red".parse().unwrap()),
            ..TriggerConfig::new(regex)
        }
    }

    pub fn reporting(regex: &str) -> TriggerConfig {
        TriggerConfig {
            notify: true,
            mark_tab: true,
            ..TriggerConfig::new(regex)
        }
    }

    #[test]
    fn rules_keep_their_order_and_their_place_in_the_config() {
        let off = TriggerConfig {
            enabled: false,
            ..trigger("never")
        };
        let rules = Rules::compile(&[off, trigger("err"), reporting("(?i)ERROR"), trigger("or")]);
        let painting: Vec<usize> = rules
            .painting("error")
            .iter()
            .map(|rule| rule.index)
            .collect();
        assert_eq!(painting, [1, 3]);
        let reporting: Vec<usize> = rules
            .reporting("error")
            .iter()
            .map(|rule| rule.index)
            .collect();
        assert_eq!(reporting, [2]);
        assert!(rules.painting("never").is_empty(), "disabled");
        assert!(rules.paints() && rules.reports());
        assert!(!Rules::compile(&[trigger("x")]).reports());
    }

    #[test]
    fn a_hit_carries_only_the_start_of_a_long_line() {
        let rules = Rules::compile(&[reporting("x")]);
        let long = "x".repeat(10 * MAX_HIT_CHARS);
        let hit = Hit::of(rules.reporting(&long)[0], &long);
        assert_eq!(hit.line.chars().count(), MAX_HIT_CHARS);
    }

    #[test]
    fn hits_waiting_for_the_app_keep_the_first_line_for_each_trigger() {
        let rules = Rules::compile(&[reporting("a"), reporting("b")]);
        let hit = |line: &str| Hit::of(rules.reporting(line)[0], line);
        let mut waiting = Vec::new();
        assert!(add_hits(&mut waiting, vec![hit("a1")]), "the first to wait");
        assert!(!add_hits(&mut waiting, vec![hit("a2"), hit("b1")]));
        let lines: Vec<&str> = waiting.iter().map(|hit| hit.line.as_str()).collect();
        assert_eq!(lines, ["a1", "b1"]);
    }

    #[test]
    fn an_allowance_looks_at_the_clock_only_after_enough_work() {
        let mut none = Allowance::new(Duration::ZERO);
        assert!(none.left());
        none.spend(10, 1);
        assert!(!none.left(), "nothing more once a zero allowance is spent");
        let mut plenty = Allowance::new(Duration::from_secs(3600));
        plenty.spend(4 * CLOCK_WORK, 64);
        assert!(plenty.left());
    }

    #[test]
    fn rules_are_compiled_again_only_when_the_triggers_change() {
        let shared = SharedRules::new(&[trigger("a")]);
        let first = shared.current().version();
        shared.set(&[trigger("a")]);
        assert_eq!(shared.current().version(), first);
        shared.set(&[trigger("b")]);
        assert_ne!(shared.current().version(), first);
        assert_eq!(shared.current().painting("b").len(), 1);
    }
}
