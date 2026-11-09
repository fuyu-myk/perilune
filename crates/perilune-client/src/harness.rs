//! The coding agents whose conversations are read: where each keeps them, how they read,
//! and how one is resumed.

use std::path::{Path, PathBuf};

use crate::chat::{Format, is_plain_id};
use crate::{claude, codex, gemini};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Harness {
    Claude,
    Codex,
    Gemini,
}

impl Harness {
    /// The harness a program name is, as agents are matched.
    pub fn of(program: &str) -> Option<Self> {
        match program {
            claude::PROGRAM => Some(Self::Claude),
            codex::PROGRAM => Some(Self::Codex),
            gemini::PROGRAM => Some(Self::Gemini),
            _ => None,
        }
    }

    /// Its name, to show.
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Gemini => "Gemini",
        }
    }

    /// How its main transcripts read.
    pub fn format(self) -> Format {
        match self {
            Self::Claude => Format::Claude { sidechain: false },
            Self::Codex => Format::Codex,
            Self::Gemini => Format::Gemini,
        }
    }

    /// The shell command that resumes conversation `id`, typed in the folder it was in.
    pub fn resume_command(self, id: &str) -> Option<ResumeCommand> {
        let command = match self {
            Self::Claude => is_plain_id(id).then(|| format!("{} --resume {id}", claude::PROGRAM)),
            Self::Codex => codex::resume_command(id),
            Self::Gemini => gemini::resume_command(id),
        }?;
        Some(ResumeCommand(command))
    }
}

/// A command that resumes a conversation: a harness's program and a plain id, so it can
/// be typed into a shell as it is. Only [`Harness::resume_command`] makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeCommand(String);

impl ResumeCommand {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where each harness keeps its state, read from the environment once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Homes {
    pub claude: Option<PathBuf>,
    pub codex: Option<PathBuf>,
    pub gemini: Option<PathBuf>,
}

impl Homes {
    pub fn from_env() -> Self {
        Self {
            claude: claude::home(),
            codex: codex::home(),
            gemini: gemini::home(),
        }
    }

    pub fn of(&self, harness: Harness) -> Option<&Path> {
        match harness {
            Harness::Claude => self.claude.as_deref(),
            Harness::Codex => self.codex.as_deref(),
            Harness::Gemini => self.gemini.as_deref(),
        }
        .filter(|home| home.is_dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_harness_resumes_with_its_own_command() {
        let id = "019a6b2e-4c1d";
        let commands: Vec<_> = [Harness::Claude, Harness::Codex, Harness::Gemini]
            .map(|harness| harness.resume_command(id))
            .into_iter()
            .flatten()
            .map(|command| command.as_str().to_owned())
            .collect();
        assert_eq!(
            commands,
            [
                "claude --resume 019a6b2e-4c1d",
                "codex resume 019a6b2e-4c1d",
                "gemini --resume 019a6b2e-4c1d"
            ]
        );
        assert_eq!(Harness::Claude.resume_command("a b"), None);
    }

    #[test]
    fn an_id_that_reads_as_an_option_never_resumes() {
        for harness in [Harness::Claude, Harness::Codex, Harness::Gemini] {
            for id in [
                "--yolo",
                "-x",
                "--dangerously-bypass-approvals-and-sandbox",
                "_x",
            ] {
                assert_eq!(harness.resume_command(id), None, "{harness:?} {id}");
            }
        }
    }

    #[test]
    fn programs_name_their_harness() {
        assert_eq!(Harness::of("codex"), Some(Harness::Codex));
        assert_eq!(Harness::of("gemini").map(Harness::name), Some("Gemini"));
        assert_eq!(Harness::of("aider"), None);
    }
}
