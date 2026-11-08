use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::color::ColorRef;

/// A row of the system summary that `peri fetch` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FetchField {
    /// user@host
    Title,
    /// Dashes as wide as the title.
    Separator,
    Os,
    Host,
    Kernel,
    Uptime,
    Packages,
    Terminal,
    Cpu,
    Gpu,
    Memory,
    Battery,
    /// An empty row.
    Blank,
    /// The theme's eight ANSI colors.
    Colors,
}

macro_rules! fetch_colors {
    ($($part:ident: $doc:literal),* $(,)?) => {
        /// Colors for the title and each label of `peri fetch`. Empty ones fall back to
        /// `key_color`, except the @ and the dashes, which stay plain.
        #[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields, default)]
        pub struct FetchColors {
            $(#[doc = $doc] pub $part: String,)*
        }

        impl FetchColors {
            /// Part names, as they appear in config.toml.
            pub const PARTS: &[&str] = &[$(stringify!($part)),*];

            /// The color set for `part`, if one is.
            pub fn get(&self, part: &str) -> Option<&str> {
                let color = match part {
                    $(stringify!($part) => &self.$part,)*
                    _ => return None,
                };
                (!color.is_empty()).then_some(color.as_str())
            }
        }
    };
}

fetch_colors!(
    user: "The user name in the title.",
    at: "The @ in the title.",
    hostname: "The machine's name in the title.",
    separator: "The dashes under the title.",
    os: "The OS label.",
    host: "The Host label, beside the machine's model.",
    kernel: "The Kernel label.",
    uptime: "The Uptime label.",
    packages: "The Packages label.",
    terminal: "The Terminal label.",
    cpu: "The CPU label.",
    gpu: "The GPU label.",
    memory: "The Memory label.",
    battery: "The Battery label.",
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct FetchConfig {
    /// Print the summary when the shell plugin loads in a session.
    pub on_new_session: bool,
    /// Art drawn left of the summary, at most 40 lines by 80 columns. Empty draws the
    /// built-in moon.
    pub art: String,
    /// One color per art row; rows past the end reuse the last. Empty uses the theme accent.
    pub art_colors: Vec<String>,
    /// Color of the title and the keys. Empty uses the theme accent.
    pub key_color: String,
    pub colors: FetchColors,
    pub fields: Vec<FetchField>,
    /// Spaces between the art and the summary, at most 40.
    pub gap: u16,
}

impl FetchConfig {
    pub const MAX_GAP: u16 = 40;

    /// The first color that does not parse or a gap that is too wide, as a message naming
    /// its key. The art is checked by perilune-fetch.
    pub fn check(&self) -> Result<(), String> {
        if self.gap > Self::MAX_GAP {
            return Err(format!(
                "fetch.gap must be at most {}, got {}",
                Self::MAX_GAP,
                self.gap
            ));
        }
        for (index, color) in self.art_colors.iter().enumerate() {
            if let Err(err) = color.parse::<ColorRef>() {
                return Err(format!("fetch.art_colors[{index}]: {err}"));
            }
        }
        if !self.key_color.is_empty()
            && let Err(err) = self.key_color.parse::<ColorRef>()
        {
            return Err(format!("fetch.key_color: {err}"));
        }
        for part in FetchColors::PARTS {
            if let Some(Err(err)) = self.colors.get(part).map(str::parse::<ColorRef>) {
                return Err(format!("fetch.colors.{part}: {err}"));
            }
        }
        Ok(())
    }
}

impl Default for FetchConfig {
    fn default() -> Self {
        use FetchField::*;
        Self {
            on_new_session: false,
            art: String::new(),
            art_colors: Vec::new(),
            key_color: String::new(),
            colors: FetchColors::default(),
            fields: vec![
                Title, Separator, Os, Host, Kernel, Uptime, Packages, Terminal, Cpu, Gpu, Memory,
                Battery, Blank, Colors,
            ],
            gap: 4,
        }
    }
}
