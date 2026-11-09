use perilune_config::{PromptConfig, Style};

use crate::toolchain::Toolchain;

/// A built-in segment a format string can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SegmentKind {
    Host,
    Directory,
    Git,
    Trust,
    Status,
    Duration,
    Time,
    Jobs,
    User,
    Hostname,
    /// The prompt character, placed by the format instead of on a line of its own.
    Character,
    /// The version of a toolchain the project uses.
    Toolchain(Toolchain),
}

const SEGMENTS: [(&str, SegmentKind); 21] = [
    ("host", SegmentKind::Host),
    ("directory", SegmentKind::Directory),
    ("git", SegmentKind::Git),
    ("trust", SegmentKind::Trust),
    ("status", SegmentKind::Status),
    ("duration", SegmentKind::Duration),
    ("time", SegmentKind::Time),
    ("jobs", SegmentKind::Jobs),
    ("user", SegmentKind::User),
    ("hostname", SegmentKind::Hostname),
    ("character", SegmentKind::Character),
    ("dotnet", SegmentKind::Toolchain(Toolchain::Dotnet)),
    ("node", SegmentKind::Toolchain(Toolchain::Node)),
    ("rust", SegmentKind::Toolchain(Toolchain::Rust)),
    ("python", SegmentKind::Toolchain(Toolchain::Python)),
    ("go", SegmentKind::Toolchain(Toolchain::Go)),
    ("java", SegmentKind::Toolchain(Toolchain::Java)),
    ("ruby", SegmentKind::Toolchain(Toolchain::Ruby)),
    ("php", SegmentKind::Toolchain(Toolchain::Php)),
    ("deno", SegmentKind::Toolchain(Toolchain::Deno)),
    ("bun", SegmentKind::Toolchain(Toolchain::Bun)),
];

impl SegmentKind {
    pub fn from_name(name: &str) -> Option<Self> {
        SEGMENTS
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .map(|(_, kind)| *kind)
    }

    pub fn name(self) -> &'static str {
        SEGMENTS
            .iter()
            .find(|(_, kind)| *kind == self)
            .map(|(name, _)| *name)
            .expect("every segment kind has a name")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatItem {
    Literal(String),
    /// Text written as `[text](style)`.
    Styled {
        text: String,
        style: Style,
    },
    Segment(SegmentKind),
    Plugin {
        plugin: String,
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatError {
    #[error(
        "unknown segment `${name}`; use user, hostname, host, directory, git, trust, status, duration, time, jobs, character, dotnet, node, rust, python, go, java, ruby, php, deno, bun or $plugin.name"
    )]
    UnknownSegment { name: String },
    #[error(
        "`[{text}]` holds a segment; only text can be styled in place, so color segments under [prompt.colors]"
    )]
    StyledSegment { text: String },
    #[error("`({style})` is not a style; combine one color with bold, dim, italic or underline")]
    InvalidStyle { style: String },
    #[error("`$` at byte {offset} is not followed by a segment name; write $$ for a dollar sign")]
    MissingName { offset: usize },
    #[error("unknown time directive `%{0}`; use %H, %M, %S, %I, %p or %%")]
    UnknownTimeDirective(char),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("prompt.{field}: {source}")]
pub struct PromptConfigError {
    pub field: &'static str,
    pub source: FormatError,
}

/// A parsed format string such as `"$directory on $git"`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Format {
    items: Vec<FormatItem>,
}

enum OnUnknown {
    Fail,
    KeepAsText,
}

impl Format {
    pub fn parse(text: &str) -> Result<Format, FormatError> {
        parse(text, OnUnknown::Fail)
    }

    /// Like [`Format::parse`], but mistakes stay visible as literal text instead of failing.
    pub fn parse_lenient(text: &str) -> Format {
        parse(text, OnUnknown::KeepAsText).expect("lenient parsing never fails")
    }

    pub fn items(&self) -> &[FormatItem] {
        &self.items
    }
}

pub fn validate_format(text: &str) -> Result<(), FormatError> {
    Format::parse(text).map(drop)
}

/// Checks every format string in the prompt section, naming the field at fault.
pub fn validate_config(config: &PromptConfig) -> Result<(), PromptConfigError> {
    let formats = [
        ("format", &config.format),
        ("right_format", &config.right_format),
        ("transient_format", &config.transient_format),
    ];
    for (field, text) in formats {
        validate_format(text).map_err(|source| PromptConfigError { field, source })?;
    }
    validate_time_format(&config.time.format).map_err(|source| PromptConfigError {
        field: "time.format",
        source,
    })
}

pub fn validate_time_format(format: &str) -> Result<(), FormatError> {
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        match chars.next() {
            Some('H' | 'M' | 'S' | 'I' | 'p' | '%') | None => {}
            Some(other) => return Err(FormatError::UnknownTimeDirective(other)),
        }
    }
    Ok(())
}

enum Reference<'a> {
    Builtin(&'a str),
    Plugin(&'a str, &'a str),
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn name_len(text: &str, allowed: impl Fn(char) -> bool) -> usize {
    text.find(|c: char| !allowed(c)).unwrap_or(text.len())
}

/// Reads the name after a `$`, returning it and how many bytes it spans.
fn reference(text: &str) -> Option<(Reference<'_>, usize)> {
    let plugin_len = name_len(text, |c| is_name_char(c) || c == '-');
    if plugin_len > 0 && text[plugin_len..].starts_with('.') {
        let start = plugin_len + 1;
        let len = name_len(&text[start..], is_name_char);
        if len > 0 {
            let plugin = Reference::Plugin(&text[..plugin_len], &text[start..start + len]);
            return Some((plugin, start + len));
        }
    }
    let len = name_len(text, is_name_char);
    (len > 0).then(|| (Reference::Builtin(&text[..len]), len))
}

/// Splits `[text](style)` (the opening bracket already read) into its text, its style
/// and the bytes it spans. Text holding another `[`, or a style that runs into a `[`,
/// `$` or line break before closing, is not styled text.
fn bracketed(after: &str) -> Option<(&str, &str, usize)> {
    let close = after.find(']')?;
    let text = &after[..close];
    let styled = after[close + 1..].strip_prefix('(')?;
    let end = styled.find([')', '[', '$', '\n'])?;
    let style = &styled[..end];
    let well_formed = !text.contains('[') && styled[end..].starts_with(')');
    (well_formed && !style.trim().is_empty()).then_some((text, style, close + 2 + end + 1))
}

/// The styled text, or `None` when the brackets are just text, as when they hold a
/// segment and what follows is not a style. `offset` is where `text` starts.
fn styled_item(text: &str, style: &str, offset: usize) -> Result<Option<FormatItem>, FormatError> {
    let parsed = style.parse::<Style>();
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if c != '$' {
            continue;
        }
        match chars.peek() {
            Some((_, '$')) => {
                chars.next();
            }
            Some((_, next)) if is_name_char(*next) || *next == '-' => {
                return match parsed {
                    Ok(_) => Err(FormatError::StyledSegment {
                        text: text.to_owned(),
                    }),
                    Err(_) => Ok(None),
                };
            }
            _ => {
                return Err(FormatError::MissingName {
                    offset: offset + index,
                });
            }
        }
    }
    let style = parsed.map_err(|_| FormatError::InvalidStyle {
        style: style.to_owned(),
    })?;
    Ok(Some(FormatItem::Styled {
        text: text.replace("$$", "$"),
        style,
    }))
}

fn parse(text: &str, on_unknown: OnUnknown) -> Result<Format, FormatError> {
    let mut items = Vec::new();
    let mut literal = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['$', '[']) {
        literal.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if rest[at..].starts_with('[') {
            let offset = text.len() - after.len();
            let styled = bracketed(after)
                .map(|(inner, style, len)| (styled_item(inner, style, offset), len));
            match (styled, &on_unknown) {
                (Some((Ok(Some(item)), len)), _) => {
                    if !literal.is_empty() {
                        items.push(FormatItem::Literal(std::mem::take(&mut literal)));
                    }
                    items.push(item);
                    rest = &after[len..];
                }
                (Some((Err(err), _)), OnUnknown::Fail) => return Err(err),
                // Plain brackets, or mistakes shown as the text they are.
                _ => {
                    literal.push('[');
                    rest = after;
                }
            }
            continue;
        }
        if let Some(escaped) = after.strip_prefix('$') {
            literal.push('$');
            rest = escaped;
            continue;
        }
        let item = match reference(after) {
            Some((reference, len)) => {
                rest = &after[len..];
                match reference {
                    Reference::Plugin(plugin, name) => Ok(FormatItem::Plugin {
                        plugin: plugin.to_owned(),
                        name: name.to_owned(),
                    }),
                    Reference::Builtin(name) => SegmentKind::from_name(name)
                        .map(FormatItem::Segment)
                        .ok_or_else(|| FormatError::UnknownSegment {
                            name: name.to_owned(),
                        }),
                }
            }
            None => {
                rest = after;
                Err(FormatError::MissingName {
                    offset: text.len() - after.len() - 1,
                })
            }
        };
        match (item, &on_unknown) {
            (Ok(item), _) => {
                if !literal.is_empty() {
                    items.push(FormatItem::Literal(std::mem::take(&mut literal)));
                }
                items.push(item);
            }
            (Err(err), OnUnknown::Fail) => return Err(err),
            (Err(FormatError::UnknownSegment { name }), OnUnknown::KeepAsText) => {
                literal.push('$');
                literal.push_str(&name);
            }
            (Err(_), OnUnknown::KeepAsText) => literal.push('$'),
        }
    }
    literal.push_str(rest);
    if !literal.is_empty() {
        items.push(FormatItem::Literal(literal));
    }
    Ok(Format { items })
}

#[cfg(test)]
mod tests {
    use perilune_config::Style;

    use super::*;

    fn items(text: &str) -> Vec<FormatItem> {
        Format::parse(text).unwrap().items().to_vec()
    }

    #[test]
    fn default_format_is_five_segments() {
        use SegmentKind::*;
        let expected: Vec<FormatItem> = [Host, Directory, Git, Trust, Status]
            .into_iter()
            .map(FormatItem::Segment)
            .collect();
        assert_eq!(items("$host$directory$git$trust$status"), expected);
    }

    #[test]
    fn literals_plugins_and_escapes() {
        assert_eq!(
            items("in $directory$$ $my-plugin.version!"),
            vec![
                FormatItem::Literal("in ".into()),
                FormatItem::Segment(SegmentKind::Directory),
                FormatItem::Literal("$ ".into()),
                FormatItem::Plugin {
                    plugin: "my-plugin".into(),
                    name: "version".into()
                },
                FormatItem::Literal("!".into()),
            ]
        );
        assert_eq!(
            items("$directory-$git."),
            vec![
                FormatItem::Segment(SegmentKind::Directory),
                FormatItem::Literal("-".into()),
                FormatItem::Segment(SegmentKind::Git),
                FormatItem::Literal(".".into()),
            ]
        );
    }

    #[test]
    fn unknown_names_are_errors() {
        assert_eq!(
            validate_format("$directory$gti"),
            Err(FormatError::UnknownSegment { name: "gti".into() })
        );
        assert_eq!(
            validate_format("cost: $ 5"),
            Err(FormatError::MissingName { offset: 6 })
        );
        assert_eq!(validate_format("$time ❯"), Ok(()));
    }

    #[test]
    fn lenient_parsing_shows_mistakes_as_text() {
        assert_eq!(
            Format::parse_lenient("$gti $ $git").items(),
            &[
                FormatItem::Literal("$gti $ ".into()),
                FormatItem::Segment(SegmentKind::Git),
            ]
        );
    }

    #[test]
    fn config_validation_names_the_field() {
        let mut config = PromptConfig::default();
        assert_eq!(validate_config(&config), Ok(()));
        config.right_format = "$clock".into();
        assert_eq!(validate_config(&config).unwrap_err().field, "right_format");
        config.right_format = "$time".into();
        config.time.format = "%H:%Q".into();
        let err = validate_config(&config).unwrap_err();
        assert_eq!(err.field, "time.format");
        assert_eq!(err.source, FormatError::UnknownTimeDirective('Q'));
    }

    #[test]
    fn user_hostname_and_character_are_segments() {
        use SegmentKind::*;
        assert_eq!(
            items("$user$hostname\n$character"),
            vec![
                FormatItem::Segment(User),
                FormatItem::Segment(Hostname),
                FormatItem::Literal("\n".into()),
                FormatItem::Segment(Character),
            ]
        );
    }

    #[test]
    fn bracketed_text_takes_the_style_after_it() {
        let style = |text: &str| text.parse::<Style>().unwrap();
        assert_eq!(
            items("[╭ ](bright-black)$user[ @ ](dim)[ᓚ₍⑅^•⩊•^₎](bold #f5c2e7)[$$5](red)"),
            vec![
                FormatItem::Styled {
                    text: "╭ ".into(),
                    style: style("bright-black")
                },
                FormatItem::Segment(SegmentKind::User),
                FormatItem::Styled {
                    text: " @ ".into(),
                    style: style("dim")
                },
                FormatItem::Styled {
                    text: "ᓚ₍⑅^•⩊•^₎".into(),
                    style: style("bold #f5c2e7")
                },
                FormatItem::Styled {
                    text: "$5".into(),
                    style: style("red")
                },
            ]
        );
    }

    #[test]
    fn brackets_without_a_style_stay_as_written() {
        assert_eq!(
            items("[$git] a [b] (c)"),
            vec![
                FormatItem::Literal("[".into()),
                FormatItem::Segment(SegmentKind::Git),
                FormatItem::Literal("] a [b] (c)".into()),
            ]
        );
    }

    #[test]
    fn styled_text_must_be_plain_text_with_a_real_style() {
        assert_eq!(
            validate_format("[$git](red)"),
            Err(FormatError::StyledSegment {
                text: "$git".into()
            })
        );
        assert_eq!(
            validate_format("[x](sparkly)"),
            Err(FormatError::InvalidStyle {
                style: "sparkly".into()
            })
        );
        assert_eq!(
            Format::parse_lenient("[x](sparkly)$git").items(),
            &[
                FormatItem::Literal("[x](sparkly)".into()),
                FormatItem::Segment(SegmentKind::Git),
            ]
        );
    }

    #[test]
    fn only_a_real_style_after_plain_text_makes_styled_text() {
        use SegmentKind::*;
        assert_eq!(
            items("[$git]($status)"),
            vec![
                FormatItem::Literal("[".into()),
                FormatItem::Segment(Git),
                FormatItem::Literal("](".into()),
                FormatItem::Segment(Status),
                FormatItem::Literal(")".into()),
            ]
        );
        assert_eq!(items("[x]()"), vec![FormatItem::Literal("[x]()".into())]);
        assert_eq!(
            items("[[x](red)"),
            vec![
                FormatItem::Literal("[".into()),
                FormatItem::Styled {
                    text: "x".into(),
                    style: "red".parse().unwrap()
                },
            ]
        );
        assert_eq!(
            items("[╭](bright-black $directory"),
            vec![
                FormatItem::Literal("[╭](bright-black ".into()),
                FormatItem::Segment(Directory),
            ]
        );
    }

    #[test]
    fn a_bare_dollar_in_styled_text_asks_for_two() {
        assert_eq!(
            validate_format("ab[a$](red)"),
            Err(FormatError::MissingName { offset: 4 })
        );
        assert_eq!(
            Format::parse_lenient("[$$5](sparkly)").items(),
            &[FormatItem::Literal("[$5](sparkly)".into())]
        );
    }

    #[test]
    fn segment_names_round_trip() {
        for (name, kind) in SEGMENTS {
            assert_eq!(SegmentKind::from_name(name), Some(kind));
            assert_eq!(kind.name(), name);
        }
    }
}
