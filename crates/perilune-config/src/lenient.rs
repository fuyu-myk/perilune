//! Reading a config file another version of Perilune wrote: what this version cannot read,
//! such as a setting a newer one added, is left out, and the rest kept.

use std::fmt::Write as _;
use std::ops::Range;
use std::path::Path;

use toml_edit::{Document, DocumentMut, Item, TableLike, Value};

use crate::{Config, ConfigError, line_and_column};

/// A config file as this version reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub config: Config,
    /// What was left out, in the order it was found.
    pub skipped: Vec<Skipped>,
}

/// A setting left out, as this version cannot read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// Where it is, such as `app.font_size` or `triggers[1]`.
    pub key: String,
    pub error: ConfigError,
}

impl Loaded {
    /// One line naming what was left out, or `None` when nothing was.
    pub fn notice(&self) -> Option<String> {
        let keys: Vec<&str> = self
            .skipped
            .iter()
            .map(|skipped| skipped.key.as_str())
            .collect();
        match keys.as_slice() {
            [] => None,
            [key] => Some(format!("Left out a setting this version can't read: {key}")),
            keys => Some(format!(
                "Left out {} settings this version can't read: {}",
                keys.len(),
                keys.join(", ")
            )),
        }
    }
}

/// One step on the way to a setting: a key into a table or an index into an array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    Key(String),
    Index(usize),
}

/// Why this version cannot use a config it parsed, and the setting to blame.
#[derive(Debug)]
pub(crate) struct Invalid {
    pub(crate) path: Vec<Step>,
    pub(crate) message: String,
}

impl Invalid {
    pub(crate) fn new(keys: &[&str], message: String) -> Self {
        Self {
            path: keys
                .iter()
                .map(|key| Step::Key((*key).to_owned()))
                .collect(),
            message,
        }
    }

    /// As an error pointing at the setting in `text`.
    pub(crate) fn error(&self, text: &str, origin: &Path) -> ConfigError {
        let line = Document::parse(text)
            .ok()
            .and_then(|document| locate(document.as_table(), &self.path))
            .map(|span| line_and_column(text, span.start));
        ConfigError {
            origin: Some(origin.to_path_buf()),
            line,
            message: self.message.clone(),
        }
    }
}

/// Parses `text`, leaving out each setting this version cannot read until the rest reads.
/// Text that is not TOML, or an error it cannot pin on a setting, is an error.
pub(crate) fn parse_reporting(text: &str, origin: &Path) -> Result<Loaded, ConfigError> {
    let written = Document::parse(text).ok();
    let mut current = text.to_owned();
    let mut removed: Vec<Vec<Step>> = Vec::new();
    let mut skipped = Vec::new();
    loop {
        let (path, message) = match read(&current, origin) {
            Read::Config(config) => {
                return Ok(Loaded {
                    config: *config,
                    skipped,
                });
            }
            Read::Blamed(path, message) => (path, message),
            Read::Error(err) => return Err(err),
        };
        let mut document: DocumentMut = current.parse().map_err(|_| ConfigError {
            origin: Some(origin.to_path_buf()),
            line: None,
            message: message.clone(),
        })?;
        if !remove(document.as_table_mut(), &path) {
            return Err(ConfigError {
                origin: Some(origin.to_path_buf()),
                line: None,
                message,
            });
        }
        let as_written = as_written(&path, &removed);
        let line = written
            .as_ref()
            .and_then(|document| locate(document.as_table(), &as_written))
            .map(|span| line_and_column(text, span.start));
        skipped.push(Skipped {
            key: display(&as_written),
            error: ConfigError {
                origin: Some(origin.to_path_buf()),
                line,
                message,
            },
        });
        removed.push(path);
        current = document.to_string();
    }
}

enum Read {
    Config(Box<Config>),
    Blamed(Vec<Step>, String),
    Error(ConfigError),
}

fn read(text: &str, origin: &Path) -> Read {
    let err = match toml::from_str::<Config>(text) {
        Ok(config) => {
            return match config.validate() {
                Ok(()) => Read::Config(Box::new(config)),
                Err(invalid) => Read::Blamed(invalid.path, invalid.message),
            };
        }
        Err(err) => err,
    };
    let message = err.message().trim().to_owned();
    let blamed = err.span().and_then(|span| {
        let document = Document::parse(text).ok()?;
        find(document.as_table(), &span)
    });
    match blamed {
        Some(path) => Read::Blamed(path, message),
        None => Read::Error(ConfigError {
            origin: Some(origin.to_path_buf()),
            line: err.span().map(|span| line_and_column(text, span.start)),
            message,
        }),
    }
}

/// The innermost setting whose key or value holds `at`.
fn find(table: &dyn TableLike, at: &Range<usize>) -> Option<Vec<Step>> {
    table.iter().find_map(|(name, item)| {
        let here = vec![Step::Key(name.to_owned())];
        if let Some(deeper) = find_in_item(item, at) {
            return Some([here, deeper].concat());
        }
        let key = table.key(name).and_then(|key| key.span());
        let holds = |span: Option<Range<usize>>| span.is_some_and(|span| covers(&span, at));
        (holds(key) || holds(item.span())).then_some(here)
    })
}

fn find_in_item(item: &Item, at: &Range<usize>) -> Option<Vec<Step>> {
    match item {
        Item::Table(table) => find(table, at),
        Item::ArrayOfTables(array) => array
            .iter()
            .enumerate()
            .find_map(|(index, table)| element(index, find(table, at), table.span(), at)),
        Item::Value(value) => find_in_value(value, at),
        Item::None => None,
    }
}

fn find_in_value(value: &Value, at: &Range<usize>) -> Option<Vec<Step>> {
    match value {
        Value::Array(array) => array
            .iter()
            .enumerate()
            .find_map(|(index, value)| element(index, find_in_value(value, at), value.span(), at)),
        Value::InlineTable(table) => find(table, at),
        _ => None,
    }
}

/// An array's element as what holds `at`, or the setting inside it that does.
fn element(
    index: usize,
    deeper: Option<Vec<Step>>,
    span: Option<Range<usize>>,
    at: &Range<usize>,
) -> Option<Vec<Step>> {
    let here = vec![Step::Index(index)];
    match deeper {
        Some(deeper) => Some([here, deeper].concat()),
        None => span.filter(|span| covers(span, at)).map(|_| here),
    }
}

fn covers(span: &Range<usize>, at: &Range<usize>) -> bool {
    span.start <= at.start && at.end <= span.end
}

fn remove(table: &mut dyn TableLike, path: &[Step]) -> bool {
    let [Step::Key(name), rest @ ..] = path else {
        return false;
    };
    if rest.is_empty() {
        return table.remove(name).is_some();
    }
    let Some(item) = table.get_mut(name) else {
        return false;
    };
    match (item, rest) {
        (Item::ArrayOfTables(array), [Step::Index(index), rest @ ..]) => {
            if rest.is_empty() && *index < array.len() {
                array.remove(*index);
                return true;
            }
            array
                .get_mut(*index)
                .is_some_and(|table| remove(table, rest))
        }
        (Item::Value(value), rest) => remove_in_value(value, rest),
        (item, rest) => item
            .as_table_like_mut()
            .is_some_and(|table| remove(table, rest)),
    }
}

fn remove_in_value(value: &mut Value, path: &[Step]) -> bool {
    match (value, path) {
        (Value::Array(array), [Step::Index(index), rest @ ..]) => {
            if rest.is_empty() && *index < array.len() {
                array.remove(*index);
                return true;
            }
            array
                .get_mut(*index)
                .is_some_and(|value| remove_in_value(value, rest))
        }
        (Value::InlineTable(table), path) => remove(table, path),
        _ => false,
    }
}

/// Where the setting at `path` is in the file.
fn locate(table: &dyn TableLike, path: &[Step]) -> Option<Range<usize>> {
    let [Step::Key(name), rest @ ..] = path else {
        return None;
    };
    let (key, item) = table.get_key_value(name)?;
    if rest.is_empty() {
        return key.span().or_else(|| item.span());
    }
    match (item, rest) {
        (Item::ArrayOfTables(array), [Step::Index(index), rest @ ..]) => {
            let table = array.get(*index)?;
            if rest.is_empty() {
                table.span()
            } else {
                locate(table, rest)
            }
        }
        (Item::Value(value), rest) => locate_in_value(value, rest),
        (item, rest) => locate(item.as_table_like()?, rest),
    }
}

fn locate_in_value(value: &Value, path: &[Step]) -> Option<Range<usize>> {
    match (value, path) {
        (Value::Array(array), [Step::Index(index), rest @ ..]) => {
            let value = array.get(*index)?;
            if rest.is_empty() {
                value.span()
            } else {
                locate_in_value(value, rest)
            }
        }
        (Value::InlineTable(table), path) => locate(table, path),
        _ => None,
    }
}

/// `path` as the file had it, before the array elements `removed` took out, oldest first,
/// moved those after them up.
fn as_written(path: &[Step], removed: &[Vec<Step>]) -> Vec<Step> {
    let mut path = path.to_vec();
    for gone in removed.iter().rev() {
        let Some((Step::Index(gone_index), parent)) = gone.split_last() else {
            continue;
        };
        if path.len() > parent.len()
            && path.starts_with(parent)
            && let Step::Index(index) = &mut path[parent.len()]
            && *index >= *gone_index
        {
            *index += 1;
        }
    }
    path
}

fn display(path: &[Step]) -> String {
    let mut out = String::new();
    for step in path {
        match step {
            Step::Key(name) if out.is_empty() => out.push_str(name),
            Step::Key(name) => {
                out.push('.');
                out.push_str(name);
            }
            Step::Index(index) => {
                if write!(out, "[{index}]").is_err() {
                    break;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(text: &str) -> Loaded {
        parse_reporting(text, Path::new("config.toml")).unwrap()
    }

    fn skipped(loaded: &Loaded) -> Vec<(&str, Option<(usize, usize)>)> {
        loaded
            .skipped
            .iter()
            .map(|skipped| (skipped.key.as_str(), skipped.error.line))
            .collect()
    }

    #[test]
    fn a_setting_this_version_cannot_read_is_left_out_and_the_rest_kept() {
        let loaded = loaded(
            "[app]\nfont_size = 15\nchecks_later = true\n\n[keys]\ntab_accepts_suggestion = false\n",
        );
        assert_eq!(skipped(&loaded), [("app.checks_later", Some((3, 1)))]);
        assert!(
            loaded.skipped[0]
                .error
                .message
                .contains("unknown field `checks_later`"),
            "{:?}",
            loaded.skipped[0].error
        );
        assert_eq!(loaded.config.app.font_size, 15.0);
        assert!(!loaded.config.keys.tab_accepts_suggestion);
    }

    #[test]
    fn tables_values_and_elements_it_cannot_read_are_left_out_whole() {
        let loaded = loaded(concat!(
            "[later]\nx = 1\n",
            "[app.later]\ny = 2\n",
            "[theme]\nmode = \"sepia\"\ndark = \"mine\"\n",
            "[keys]\ntab_accepts_suggestion = false\n",
            "[[triggers]]\nregex = \"ok\"\nforeground = \"red\"\n",
            "[[triggers]]\nregex = \"(\"\nforeground = \"red\"\n",
            "[[triggers]]\nregex = \"fine\"\nforeground = \"red\"\nlater = 1\n",
            "[prompt]\ndirectory = { truncate = 2, later = 1 }\n",
        ));
        let mut found = skipped(&loaded);
        found.sort();
        assert_eq!(
            found,
            [
                ("app.later", Some((3, 6))),
                ("later", Some((1, 2))),
                ("prompt.directory.later", Some((21, 29))),
                ("theme.mode", Some((6, 1))),
                ("triggers[1]", Some((13, 1))),
                ("triggers[2].later", Some((19, 1))),
            ]
        );
        assert_eq!(loaded.config.theme.mode, Config::default().theme.mode);
        assert_eq!(loaded.config.prompt.directory.truncate, 2);
        assert_eq!(loaded.config.theme.dark, "mine");
        assert!(!loaded.config.keys.tab_accepts_suggestion);
        let regexes: Vec<&str> = loaded
            .config
            .triggers
            .iter()
            .map(|t| t.regex.as_str())
            .collect();
        assert_eq!(regexes, ["ok", "fine"]);
    }

    #[test]
    fn an_element_missing_what_it_needs_is_left_out_alone() {
        let loaded = loaded(concat!(
            "[[triggers]]\nregex = \"ok\"\nforeground = \"red\"\n",
            "[[triggers]]\nforeground = \"red\"\n",
        ));
        assert_eq!(skipped(&loaded), [("triggers[1]", Some((4, 1)))]);
        assert_eq!(loaded.config.triggers.len(), 1);
    }

    #[test]
    fn a_value_out_of_range_is_left_out_with_where_it_is() {
        let loaded = loaded("[app]\nopacity = 0.5\nfont_size = 200\n");
        assert_eq!(skipped(&loaded), [("app.font_size", Some((3, 1)))]);
        assert_eq!(loaded.config.app.opacity, 0.5);
        assert_eq!(loaded.config.app.font_size, Config::default().app.font_size);
    }

    #[test]
    fn a_file_that_is_not_toml_is_an_error() {
        let err = parse_reporting("[app\nfont_size = 15\n", Path::new("config.toml")).unwrap_err();
        assert_eq!(err.line, Some((1, 5)));
    }

    #[test]
    fn the_notice_names_what_was_left_out() {
        assert_eq!(loaded("").notice(), None);
        assert_eq!(
            loaded("[app]\nlater = 1\n").notice().as_deref(),
            Some("Left out a setting this version can't read: app.later")
        );
        assert_eq!(
            loaded("[app]\nlater = 1\n[keys]\nlater = 2\n")
                .notice()
                .as_deref(),
            Some("Left out 2 settings this version can't read: app.later, keys.later")
        );
    }

    #[test]
    fn parsing_strictly_still_rejects_what_it_cannot_read() {
        let err = Config::parse("[app]\nlater = 1\n", Path::new("config.toml")).unwrap_err();
        assert_eq!(err.line, Some((2, 1)));
    }
}
