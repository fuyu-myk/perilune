use super::{LexError, Lexer, ends_word};

const MAX_NESTING: usize = 64;

impl Lexer<'_> {
    /// Reads one word, or `None` when the next character cannot start one.
    pub(super) fn read_word(&mut self) -> Result<Option<String>, LexError> {
        let mut out = String::new();
        let mut consumed = false;
        while let Some(c) = self.peek() {
            if ends_word(c) || (c == '&' && !self.ampersand_in_word()) {
                break;
            }
            consumed = true;
            let at = self.offset();
            self.bump();
            match c {
                '\'' => self.single_quoted(at, &mut out)?,
                '"' => self.double_quoted(at, &mut out)?,
                '\\' => self.escape(&mut out),
                '(' => {
                    out.push('(');
                    self.substitution(at, &mut out)?;
                }
                '$' if self.peek() == Some('(') => {
                    self.bump();
                    out.push_str("$(");
                    self.substitution(at, &mut out)?;
                }
                c => out.push(c),
            }
        }
        Ok(consumed.then_some(out))
    }

    /// Fish keeps `&` inside a word when a word character follows it, as in `a&b`.
    fn ampersand_in_word(&self) -> bool {
        self.peek_second()
            .is_some_and(|next| !ends_word(next) && next != '&')
    }

    fn single_quoted(&mut self, at: usize, out: &mut String) -> Result<(), LexError> {
        while let Some(c) = self.bump() {
            match c {
                '\'' => return Ok(()),
                '\\' if matches!(self.peek(), Some('\'' | '\\')) => {
                    out.extend(self.bump());
                }
                c => out.push(c),
            }
        }
        Err(LexError::UnterminatedSingleQuote(at))
    }

    fn double_quoted(&mut self, at: usize, out: &mut String) -> Result<(), LexError> {
        while let Some(c) = self.bump() {
            match c {
                '"' => return Ok(()),
                '\\' => match self.peek() {
                    Some('"' | '\\' | '$') => out.extend(self.bump()),
                    Some('\n') => {
                        self.bump();
                    }
                    _ => out.push('\\'),
                },
                '$' if self.peek() == Some('(') => {
                    self.bump();
                    out.push_str("$(");
                    self.substitution(at, out)?;
                }
                c => out.push(c),
            }
        }
        Err(LexError::UnterminatedDoubleQuote(at))
    }

    fn escape(&mut self, out: &mut String) {
        let Some(c) = self.bump() else { return };
        let decoded = match c {
            '\n' => return,
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'e' => '\u{1b}',
            'a' => '\u{7}',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'v' => '\u{b}',
            'x' | 'X' => self.hex_char(2).unwrap_or(c),
            'u' => self.hex_char(4).unwrap_or(c),
            'U' => self.hex_char(8).unwrap_or(c),
            other => other,
        };
        out.push(decoded);
    }

    fn hex_char(&mut self, max_digits: usize) -> Option<char> {
        let mut value = 0u32;
        let mut digits = 0;
        while digits < max_digits {
            let Some(digit) = self.peek().and_then(|c| c.to_digit(16)) else {
                break;
            };
            self.bump();
            value = value * 16 + digit;
            digits += 1;
        }
        (digits > 0).then(|| char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    /// Copies a command substitution verbatim, after its opening parenthesis.
    fn substitution(&mut self, at: usize, out: &mut String) -> Result<(), LexError> {
        self.nesting += 1;
        if self.nesting > MAX_NESTING {
            return Err(LexError::TooDeep(at));
        }
        let mut depth = 1usize;
        while let Some(c) = self.bump() {
            out.push(c);
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        self.nesting -= 1;
                        return Ok(());
                    }
                }
                '\\' => out.extend(self.bump()),
                '\'' | '"' => self.raw_quoted(c, at, out)?,
                _ => {}
            }
        }
        Err(LexError::UnterminatedSubstitution(at))
    }

    fn raw_quoted(&mut self, quote: char, at: usize, out: &mut String) -> Result<(), LexError> {
        while let Some(c) = self.bump() {
            out.push(c);
            match c {
                '\\' => out.extend(self.bump()),
                c if c == quote => return Ok(()),
                '$' if quote == '"' && self.peek() == Some('(') => {
                    out.extend(self.bump());
                    self.substitution(at, out)?;
                }
                _ => {}
            }
        }
        Err(if quote == '"' {
            LexError::UnterminatedDoubleQuote(at)
        } else {
            LexError::UnterminatedSingleQuote(at)
        })
    }
}
