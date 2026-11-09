//! Budget checks for Perilune's speed benches.
//!
//! A bench measures, hands its samples to a [`Report`] and exits with what
//! [`Report::finish`] returns, which fails when a median is past its limit. Limits sit
//! beyond the design targets where shared CI runners are noisy, so a run fails only when
//! a measure is clearly broken; a median between target and limit is flagged, not failed.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::process::ExitCode;
use std::time::Duration;

/// Whether `cargo bench` started this bench. `cargo test --all-targets` runs benches too,
/// unoptimized, where the budgets mean nothing.
pub fn benching() -> bool {
    std::env::args().any(|arg| arg == "--bench")
}

/// The middle value, or the upper of the two middle ones.
pub fn median(values: &[f64]) -> f64 {
    assert!(!values.is_empty(), "the median of nothing");
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Millis,
    /// A share of a reference, where 1.0 is on par.
    Share,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Met,
    OverTarget,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    name: String,
    unit: Unit,
    median: f64,
    low: f64,
    high: f64,
    runs: usize,
    target: f64,
    limit: f64,
}

impl Row {
    fn new(name: &str, unit: Unit, samples: &[f64], target: f64, limit: f64) -> Self {
        Self {
            name: name.to_owned(),
            unit,
            median: median(samples),
            low: samples.iter().copied().fold(f64::INFINITY, f64::min),
            high: samples.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            runs: samples.len(),
            target,
            limit,
        }
    }

    fn outcome(&self) -> Outcome {
        // Times must stay low and shares high.
        let past = |bound: f64| match self.unit {
            Unit::Millis => self.median > bound,
            Unit::Share => self.median < bound,
        };
        if past(self.limit) {
            Outcome::Failed
        } else if past(self.target) {
            Outcome::OverTarget
        } else {
            Outcome::Met
        }
    }

    fn show(&self, value: f64) -> String {
        match self.unit {
            Unit::Millis if value >= 1.0 => format!("{value:.1} ms"),
            Unit::Millis => format!("{:.1} µs", value * 1000.0),
            Unit::Share => format!("{:.0}%", value * 100.0),
        }
    }

    fn markdown(&self) -> String {
        let outcome = match self.outcome() {
            Outcome::Met => "ok",
            Outcome::OverTarget => "over target",
            Outcome::Failed => "**failed**",
        };
        format!(
            "| {} | {} | {} to {} | {} | {} | {} | {outcome} |\n",
            self.name,
            self.show(self.median),
            self.show(self.low),
            self.show(self.high),
            self.runs,
            self.show(self.target),
            self.show(self.limit),
        )
    }
}

/// Medians checked against their budgets, printed and added to the GitHub job summary.
#[derive(Debug, Default)]
pub struct Report {
    title: String,
    rows: Vec<Row>,
    notes: Vec<String>,
}

impl Report {
    pub fn new(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            ..Self::default()
        }
    }

    /// Adds the median of `samples`, which fails past `limit`; `target` is the design goal.
    pub fn time(&mut self, name: &str, samples: &[Duration], target: Duration, limit: Duration) {
        let millis = |duration: Duration| duration.as_secs_f64() * 1000.0;
        let samples: Vec<f64> = samples.iter().copied().map(millis).collect();
        self.rows.push(Row::new(
            name,
            Unit::Millis,
            &samples,
            millis(target),
            millis(limit),
        ));
    }

    /// Adds the median of `shares` of a reference, where 1.0 is on par, which fails
    /// below `limit`.
    pub fn share(&mut self, name: &str, shares: &[f64], target: f64, limit: f64) {
        self.rows
            .push(Row::new(name, Unit::Share, shares, target, limit));
    }

    /// A line shown under the table.
    pub fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }

    fn failed(&self) -> bool {
        self.rows.iter().any(|row| row.outcome() == Outcome::Failed)
    }

    fn markdown(&self) -> String {
        let mut text = format!(
            "### {} ({} {})\n\n| Measure | Median | Range | Runs | Target | Fails past | Result |\n| --- | ---: | ---: | ---: | ---: | ---: | --- |\n",
            self.title,
            std::env::consts::OS,
            std::env::consts::ARCH,
        );
        self.rows
            .iter()
            .for_each(|row| text.push_str(&row.markdown()));
        self.notes
            .iter()
            .for_each(|note| text.push_str(&format!("\n{note}\n")));
        text.push('\n');
        text
    }

    /// Prints the table, appends it to `$GITHUB_STEP_SUMMARY` when that is set, and fails
    /// when a median broke its limit.
    pub fn finish(self) -> ExitCode {
        let markdown = self.markdown();
        print!("{markdown}");
        if let Err(err) = append_summary(&markdown) {
            eprintln!("could not write the job summary: {err}");
            return ExitCode::FAILURE;
        }
        if self.failed() {
            eprintln!("{}: a measure broke its budget", self.title);
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    }
}

fn append_summary(markdown: &str) -> io::Result<()> {
    let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") else {
        return Ok(());
    };
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(markdown.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn timed(samples: &[u64], target: u64, limit: u64) -> Report {
        let mut report = Report::new("speed");
        let samples: Vec<Duration> = samples.iter().copied().map(ms).collect();
        report.time("first prompt", &samples, ms(target), ms(limit));
        report
    }

    #[test]
    fn the_median_ignores_outliers_on_either_side() {
        let report = timed(&[90, 10, 12, 1, 11], 50, 100);
        let row = &report.rows[0];
        assert_eq!(
            (row.median, row.low, row.high, row.runs),
            (11.0, 1.0, 90.0, 5)
        );
    }

    #[test]
    fn times_pass_within_target_flag_past_it_and_fail_past_the_limit() {
        assert_eq!(timed(&[40], 50, 100).rows[0].outcome(), Outcome::Met);
        assert_eq!(timed(&[70], 50, 100).rows[0].outcome(), Outcome::OverTarget);
        assert_eq!(timed(&[101], 50, 100).rows[0].outcome(), Outcome::Failed);
        assert!(!timed(&[70], 50, 100).failed());
        assert!(timed(&[101], 50, 100).failed());
    }

    #[test]
    fn shares_must_stay_above_their_bounds() {
        let mut report = Report::new("throughput");
        report.share("plain", &[0.95], 1.0, 0.6);
        report.share("wide", &[0.5], 1.0, 0.6);
        let outcomes: Vec<Outcome> = report.rows.iter().map(Row::outcome).collect();
        assert_eq!(outcomes, [Outcome::OverTarget, Outcome::Failed]);
    }

    #[test]
    fn the_summary_is_a_markdown_table_with_notes_below() {
        let mut report = timed(&[2, 3, 40], 16, 32);
        report.share("plain lines", &[0.9], 1.0, 0.6);
        report.note("rates in MiB/s");
        let markdown = report.markdown();
        assert!(markdown.starts_with("### speed ("), "{markdown}");
        assert!(
            markdown.contains(
                "| first prompt | 3.0 ms | 2.0 ms to 40.0 ms | 3 | 16.0 ms | 32.0 ms | ok |"
            ),
            "{markdown}"
        );
        assert!(
            markdown.contains("| plain lines | 90% | 90% to 90% | 1 | 100% | 60% | over target |"),
            "{markdown}"
        );
        assert!(markdown.ends_with("\nrates in MiB/s\n\n"), "{markdown}");
    }

    #[test]
    fn sub_millisecond_times_read_in_microseconds() {
        let mut report = Report::new("prompt");
        report.time("directory", &[Duration::from_micros(42)], ms(5), ms(5));
        assert!(report.markdown().contains("| directory | 42.0 µs |"));
    }
}
