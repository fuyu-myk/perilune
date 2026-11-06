use std::collections::BTreeSet;

use perilune_safety::text::strip;

use super::types::{HookKind, truncate};
use crate::bindings::perilune::plugin::types as wit;
use crate::error::LoadWarning;
use crate::manifest::is_valid_name;

/// What a plugin said it provides, keeping only well-formed names.
#[derive(Debug, Default)]
pub(crate) struct Provides {
    pub segments: BTreeSet<String>,
    pub commands: BTreeSet<String>,
    pub hooks: BTreeSet<HookKind>,
}

impl Provides {
    pub fn from_description(
        plugin: &str,
        description: wit::Description,
        warnings: &mut Vec<LoadWarning>,
    ) -> Self {
        let mut keep_valid = |kind: &str, names: Vec<String>| -> BTreeSet<String> {
            names
                .into_iter()
                .filter(|name| {
                    let valid = is_valid_name(name);
                    if !valid {
                        let shown = truncate(strip(name), 64);
                        warnings.push(LoadWarning::new(
                            plugin,
                            format!("ignored the {kind} {shown:?}: names use a-z, 0-9 and -"),
                        ));
                    }
                    valid
                })
                .collect()
        };
        Self {
            segments: keep_valid("segment", description.segments),
            commands: keep_valid("command", description.commands),
            hooks: description.hooks.into_iter().map(HookKind::from).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_names_are_dropped_with_a_warning() {
        let mut warnings = Vec::new();
        let description = wit::Description {
            segments: vec!["ok".into(), "Bad\x1b[2J".into()],
            commands: vec!["run-it".into(), String::new()],
            hooks: vec![wit::HookKind::Prompt],
        };
        let provides = Provides::from_description("p", description, &mut warnings);
        assert_eq!(provides.segments, BTreeSet::from(["ok".to_owned()]));
        assert_eq!(provides.commands, BTreeSet::from(["run-it".to_owned()]));
        assert_eq!(provides.hooks, BTreeSet::from([HookKind::Prompt]));
        assert_eq!(warnings.len(), 2);
        assert!(!warnings[0].message.contains('\x1b'));
    }
}
