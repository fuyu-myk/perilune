//! Splits a fish command line into process segments, keeping the structure
//! (pipes, redirections) that fish drops when it expands each segment.

mod word;

#[cfg(test)]
mod tests;

use std::iter::Peekable;
use std::str::CharIndices;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Source text of the segment, without the operator that ends it or a trailing comment.
    pub raw: String,
    /// Words with quoting and escapes removed; command substitutions are kept verbatim.
    pub words: Vec<String>,
    pub redirects: Vec<Redirect>,
    pub pipes_to_next: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectKind {
    /// `<`
    Read,
    /// `>`
    Write,
    /// `>>`
    Append,
    /// `&>`: stdout and stderr together.
    WriteAll,
    /// `&>>`
    AppendAll,
    /// `2>&1`, `>&2`, `1>&-`: the target is a descriptor or `-`.
    Duplicate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirect {
    /// The descriptor written before the operator, as in `2>`.
    pub fd: Option<u32>,
    pub kind: RedirectKind,
    pub target: String,
    /// Written with `?`, as in `>?`: fish refuses to overwrite an existing file.
    pub noclobber: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LexError {
    #[error("unterminated single quote starting at byte {0}")]
    UnterminatedSingleQuote(usize),
    #[error("unterminated double quote starting at byte {0}")]
    UnterminatedDoubleQuote(usize),
    #[error("unterminated command substitution starting at byte {0}")]
    UnterminatedSubstitution(usize),
    #[error("command substitutions nested too deeply at byte {0}")]
    TooDeep(usize),
    #[error("redirection at byte {0} has no target")]
    MissingRedirectTarget(usize),
}

/// Words that fish reads as part of the statement rather than as the command.
const KEYWORDS: &[&str] = &["and", "or", "not", "!", "if", "while", "begin"];

pub fn split_line(line: &str) -> Result<Vec<Segment>, LexError> {
    Lexer::new(line).run()
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r')
}

fn ends_word(c: char) -> bool {
    is_blank(c) || matches!(c, '\n' | ';' | '|' | '<' | '>')
}

#[derive(Default)]
struct Draft {
    span: Option<(usize, usize)>,
    words: Vec<String>,
    redirects: Vec<Redirect>,
}

struct Lexer<'a> {
    src: &'a str,
    chars: Peekable<CharIndices<'a>>,
    segments: Vec<Segment>,
    draft: Draft,
    nesting: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            chars: src.char_indices().peekable(),
            segments: Vec::new(),
            draft: Draft::default(),
            nesting: 0,
        }
    }

    fn run(mut self) -> Result<Vec<Segment>, LexError> {
        loop {
            self.skip_blanks();
            let start = self.offset();
            let Some(c) = self.peek() else {
                self.finish(false);
                return Ok(self.segments);
            };
            match c {
                '\n' | ';' => {
                    self.bump();
                    self.finish(false);
                }
                '#' => self.skip_comment(),
                '|' => {
                    self.bump();
                    let pipes = !self.eat('|');
                    self.finish(pipes);
                }
                '&' => self.ampersand(start)?,
                '<' | '>' => self.redirect(None, start)?,
                c if c.is_ascii_digit() && self.fd_redirect_ahead() => {
                    let fd = self.read_fd();
                    self.redirect(fd, start)?;
                }
                _ => self.word(start)?,
            }
        }
    }

    fn offset(&mut self) -> usize {
        self.chars.peek().map_or(self.src.len(), |&(at, _)| at)
    }

    fn peek(&mut self) -> Option<char> {
        self.chars.peek().map(|&(_, c)| c)
    }

    fn peek_second(&self) -> Option<char> {
        self.chars.clone().nth(1).map(|(_, c)| c)
    }

    fn bump(&mut self) -> Option<char> {
        self.chars.next().map(|(_, c)| c)
    }

    fn eat(&mut self, c: char) -> bool {
        self.chars.next_if(|&(_, next)| next == c).is_some()
    }

    fn skip_blanks(&mut self) {
        loop {
            match self.peek() {
                Some(c) if is_blank(c) => {
                    self.bump();
                }
                Some('\\') if self.peek_second() == Some('\n') => {
                    self.bump();
                    self.bump();
                }
                _ => return,
            }
        }
    }

    fn skip_comment(&mut self) {
        while self.chars.next_if(|&(_, c)| c != '\n').is_some() {}
    }

    fn fd_redirect_ahead(&self) -> bool {
        let mut rest = self.chars.clone().map(|(_, c)| c);
        matches!(rest.find(|c| !c.is_ascii_digit()), Some('<' | '>'))
    }

    fn read_fd(&mut self) -> Option<u32> {
        let mut digits = String::new();
        while let Some((_, d)) = self.chars.next_if(|&(_, c)| c.is_ascii_digit()) {
            digits.push(d);
        }
        digits.parse().ok()
    }

    fn ampersand(&mut self, start: usize) -> Result<(), LexError> {
        self.bump();
        match self.peek() {
            Some('&') => {
                self.bump();
                self.finish(false);
            }
            Some('|') => {
                self.bump();
                self.finish(true);
            }
            Some('>') => {
                self.bump();
                let kind = if self.eat('>') {
                    RedirectKind::AppendAll
                } else {
                    RedirectKind::WriteAll
                };
                let noclobber = self.eat('?');
                self.redirect_target(None, kind, noclobber, start)?;
            }
            _ => self.finish(false),
        }
        Ok(())
    }

    fn redirect(&mut self, fd: Option<u32>, start: usize) -> Result<(), LexError> {
        if self.bump() == Some('<') {
            self.eat('?');
            return self.redirect_target(fd, RedirectKind::Read, false, start);
        }
        if self.eat('|') {
            self.finish(true);
            return Ok(());
        }
        if self.eat('&') {
            let target = self
                .read_word()?
                .ok_or(LexError::MissingRedirectTarget(start))?;
            return self.push_redirect(fd, RedirectKind::Duplicate, target, false, start);
        }
        let kind = if self.eat('>') {
            RedirectKind::Append
        } else {
            RedirectKind::Write
        };
        let noclobber = self.eat('?');
        self.redirect_target(fd, kind, noclobber, start)
    }

    fn redirect_target(
        &mut self,
        fd: Option<u32>,
        kind: RedirectKind,
        noclobber: bool,
        start: usize,
    ) -> Result<(), LexError> {
        self.skip_blanks();
        let target = self
            .read_word()?
            .ok_or(LexError::MissingRedirectTarget(start))?;
        self.push_redirect(fd, kind, target, noclobber, start)
    }

    fn push_redirect(
        &mut self,
        fd: Option<u32>,
        kind: RedirectKind,
        target: String,
        noclobber: bool,
        start: usize,
    ) -> Result<(), LexError> {
        let end = self.offset();
        self.draft.redirects.push(Redirect {
            fd,
            kind,
            target,
            noclobber,
        });
        self.touch(start, end);
        Ok(())
    }

    fn word(&mut self, start: usize) -> Result<(), LexError> {
        let text = self.read_word()?.unwrap_or_default();
        let end = self.offset();
        let is_keyword = self.draft.words.is_empty() && KEYWORDS.contains(&&self.src[start..end]);
        if !is_keyword {
            self.draft.words.push(text);
        }
        self.touch(start, end);
        Ok(())
    }

    fn touch(&mut self, start: usize, end: usize) {
        let first = self.draft.span.map_or(start, |(first, _)| first);
        self.draft.span = Some((first, end.max(first)));
    }

    fn finish(&mut self, pipes_to_next: bool) {
        let draft = std::mem::take(&mut self.draft);
        if let Some((first, end)) = draft.span {
            self.segments.push(Segment {
                raw: self.src[first..end].to_string(),
                words: draft.words,
                redirects: draft.redirects,
                pipes_to_next,
            });
        }
    }
}
