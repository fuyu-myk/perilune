//! A compact preview of what a flagged command line is about to do.
//! Every path and summary passes through [`reveal_line`], so nothing untrusted reaches the terminal raw.

use perilune_config::RuleLevel;

use crate::rules::{Analysis, Finding, Target, TargetKind};
use crate::text::reveal_line;

const MAX_TARGET_LINES: usize = 8;

struct Palette {
    warn: &'static str,
    danger: &'static str,
    muted: &'static str,
    reset: &'static str,
}

const COLOR: Palette = Palette {
    warn: "\u{1b}[33m",
    danger: "\u{1b}[1;31m",
    muted: "\u{1b}[2m",
    reset: "\u{1b}[0m",
};

const PLAIN: Palette = Palette {
    warn: "",
    danger: "",
    muted: "",
    reset: "",
};

impl Palette {
    fn paint(&self, code: &str, text: &str) -> String {
        if code.is_empty() {
            text.to_string()
        } else {
            format!("{code}{text}{}", self.reset)
        }
    }
}

pub fn render(analysis: &Analysis, color: bool) -> String {
    let palette = if color { &COLOR } else { &PLAIN };
    let mut lines: Vec<String> = analysis
        .findings
        .iter()
        .flat_map(|finding| render_finding(finding, palette))
        .collect();
    if let Some(text) = analysis.typed_confirmation() {
        let warning = format!(
            "{} is the root, your home or a whole volume: type it exactly to continue",
            reveal_line(&text)
        );
        lines.push(palette.paint(palette.danger, &warning));
    }
    lines.join("\n")
}

fn render_finding(finding: &Finding, palette: &Palette) -> Vec<String> {
    let header_color = match finding.level {
        RuleLevel::Confirm => palette.danger,
        RuleLevel::Warn | RuleLevel::Off => palette.warn,
    };
    let mut header = reveal_line(&finding.summary);
    if finding.sudo {
        header.push_str(" as root");
    }
    let mut lines = vec![palette.paint(header_color, &header)];
    lines.extend(target_lines(&finding.targets, palette));
    let flag_width = finding
        .flags
        .iter()
        .map(|note| reveal_line(&note.flag).chars().count())
        .max()
        .unwrap_or(0);
    lines.extend(finding.flags.iter().map(|note| {
        let flag = reveal_line(&note.flag);
        let meaning = palette.paint(palette.muted, &reveal_line(&note.meaning));
        format!("  {flag:<flag_width$}  {meaning}")
    }));
    let outside = finding.targets.iter().filter(|t| t.outside_project).count();
    if outside > 0 {
        let text = if outside == 1 {
            "1 target is outside this project".to_string()
        } else {
            format!("{outside} targets are outside this project")
        };
        lines.push(format!("  {}", palette.paint(palette.warn, &text)));
    }
    lines
}

fn target_lines(targets: &[Target], palette: &Palette) -> Vec<String> {
    let shown: Vec<String> = targets
        .iter()
        .take(MAX_TARGET_LINES)
        .map(|target| reveal_line(&target.shown))
        .collect();
    let width = shown.iter().map(|s| s.chars().count()).max().unwrap_or(0);
    let mut lines: Vec<String> = shown
        .iter()
        .zip(targets)
        .map(|(name, target)| {
            let details = palette.paint(palette.muted, &details(target));
            format!("  {name:<width$}  {details}")
        })
        .collect();
    if targets.len() > MAX_TARGET_LINES {
        let more = format!("and {} more", targets.len() - MAX_TARGET_LINES);
        lines.push(format!("  {}", palette.paint(palette.muted, &more)));
    }
    lines
}

fn details(target: &Target) -> String {
    let kind = match target.kind {
        TargetKind::File => "file",
        TargetKind::Directory => "directory",
        TargetKind::Symlink => "symlink",
        TargetKind::Missing => return "missing".to_string(),
        TargetKind::Device => "device",
    };
    let more = if target.truncated { "+" } else { "" };
    let unit = if target.files == 1 { "file" } else { "files" };
    let mut text = format!("{kind:<9}  {}{more} {unit}", grouped(target.files));
    if target.bytes > 0 || target.kind == TargetKind::File {
        text.push_str(&format!("  {}{more}", human_size(target.bytes)));
    }
    text
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    digits
        .chars()
        .enumerate()
        .fold(String::new(), |mut out, (at, digit)| {
            if at > 0 && (digits.len() - at).is_multiple_of(3) {
                out.push(',');
            }
            out.push(digit);
            out
        })
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use perilune_config::SafetyConfig;

    use super::*;
    use crate::lexer::split_line;
    use crate::rules::{CommandLine, Context, analyze};

    fn preview(dir: &Path, line: &str, color: bool) -> String {
        let ctx = Context {
            cwd: dir.to_path_buf(),
            home: dir.join("home"),
            project_root: Some(dir.join("project")),
        };
        let line = CommandLine::unexpanded(split_line(line).expect("valid line"));
        render(&analyze(&line, &ctx, &SafetyConfig::default()), color)
    }

    #[test]
    fn plain_preview_lists_targets_and_flags() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("build/deep")).expect("mkdir");
        fs::write(dir.path().join("build/a.o"), vec![0u8; 48_200]).expect("write");
        fs::write(dir.path().join("build/deep/b.o"), b"x").expect("write");
        fs::write(dir.path().join("notes.txt"), b"hello").expect("write");
        let text = preview(dir.path(), "rm -rf build notes.txt gone", false);
        let expected = [
            "rm -r removes 3 targets recursively",
            "  build      directory  2 files  48.2 KB",
            "  notes.txt  file       1 file  5 B",
            "  gone       missing",
            "  -r  recursive: removes directories and everything in them",
            "  -f  force: never prompts and ignores missing files",
            "  3 targets are outside this project",
        ];
        assert_eq!(text, expected.join("\n"));
        assert!(!text.contains('\u{1b}'));
    }

    #[test]
    fn color_marks_danger_and_critical_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let text = preview(dir.path(), "sudo rm /", true);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "\u{1b}[1;31mrm removes 1 target, 0 files as root\u{1b}[0m"
        );
        assert!(
            lines
                .last()
                .is_some_and(|line| line.starts_with("\u{1b}[1;31m/ is the root"))
        );
        let text = preview(dir.path(), "git push --force-with-lease", true);
        assert!(text.starts_with("\u{1b}[33mgit push"));
    }

    #[test]
    fn untrusted_names_are_revealed_not_echoed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let name = "evil\u{1b}]0;owned\u{7}\u{202e}txt";
        fs::create_dir(dir.path().join(name)).expect("mkdir");
        let text = preview(dir.path(), &format!("rm -r '{name}'"), true);
        assert!(text.contains("evil␛]0;owned␇⟨U+202E⟩txt"));
        assert!(!text.contains("\u{1b}]"));
        assert!(!text.contains('\u{202e}'));
    }

    #[test]
    fn long_target_lists_are_cut_short() {
        let dir = tempfile::tempdir().expect("tempdir");
        let names: Vec<String> = (0..12).map(|n| format!("t{n}")).collect();
        let text = preview(dir.path(), &format!("rm -r {}", names.join(" ")), false);
        assert!(text.contains("  and 4 more"));
        assert!(!text.contains("t8 "));
    }

    #[test]
    fn sizes_and_counts_read_naturally() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(48_200_000), "48.2 MB");
        assert_eq!(human_size(999_960), "1.0 MB");
        assert_eq!(human_size(3_000_000_000_000), "3.0 TB");
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1204), "1,204");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
