//! Recursive-descent parser: pattern text to [`Ast`].
//!
//! The grammar is the familiar Perl-compatible subset: alternation,
//! concatenation, quantified atoms, bracket expressions, groups and inline
//! flags. Backreferences and look-around are intentionally rejected with a
//! clear message rather than silently mis-compiled.

use crate::ast::{Ast, CharClass, ClassItem, Flags};

/// A syntax error with a zero-based character offset into the pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub pos: usize,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at column {}", self.message, self.pos + 1)
    }
}

impl std::error::Error for ParseError {}

/// The complete result of parsing, including the flags left in effect and the
/// number of capturing groups (used to size the VM's capture slots).
#[derive(Clone, Debug)]
pub struct Parsed {
    pub ast: Ast,
    pub flags: Flags,
    pub groups: usize,
}

/// What a backslash sequence produces.
enum Escape {
    Item(ClassItem),
    Char(char),
    Assert(Ast),
}

pub fn parse(pattern: &str, initial: Flags) -> Result<Parsed, ParseError> {
    let mut parser = Parser {
        chars: pattern.chars().collect(),
        pos: 0,
        flags: initial,
        groups: 0,
    };
    let ast = parser.alternation()?;
    if let Some(c) = parser.peek() {
        return Err(parser.error(format!("unexpected '{c}'")));
    }
    Ok(Parsed {
        ast,
        flags: parser.flags,
        groups: parser.groups + 1, // slot 0 is the whole match
    })
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    flags: Flags,
    groups: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn bump(&mut self) {
        self.pos += 1;
    }

    fn error(&self, message: String) -> ParseError {
        ParseError {
            message,
            pos: self.pos,
        }
    }

    fn expect(&mut self, want: char) -> Result<(), ParseError> {
        if self.next() == Some(want) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{want}'")))
        }
    }

    /// `alternation := concat ('|' concat)*`
    fn alternation(&mut self) -> Result<Ast, ParseError> {
        let mut branches = vec![self.concat()?];
        while self.peek() == Some('|') {
            self.bump();
            branches.push(self.concat()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(Ast::Alt(branches))
        }
    }

    /// `concat := repeat*`
    fn concat(&mut self) -> Result<Ast, ParseError> {
        let mut nodes = Vec::new();
        loop {
            match self.peek() {
                None | Some('|') | Some(')') => break,
                _ => {
                    let node = self.repeat()?;
                    // A global inline toggle such as `(?i)` contributes no
                    // matching node; its effect is already baked into the
                    // following atoms.
                    if node != Ast::Empty {
                        nodes.push(node);
                    }
                }
            }
        }
        match nodes.len() {
            0 => Ok(Ast::Empty),
            1 => Ok(nodes.pop().unwrap()),
            _ => Ok(Ast::Concat(nodes)),
        }
    }

    /// `repeat := atom quantifier?`
    fn repeat(&mut self) -> Result<Ast, ParseError> {
        let atom = self.atom()?;
        let (min, max) = match self.peek() {
            Some('*') => {
                self.bump();
                (0, None)
            }
            Some('+') => {
                self.bump();
                (1, None)
            }
            Some('?') => {
                self.bump();
                (0, Some(1))
            }
            Some('{') => self.counted()?,
            _ => return Ok(atom),
        };

        let greedy = if self.peek() == Some('?') {
            self.bump();
            false
        } else {
            true
        };

        if let Some(m) = max {
            if m > 4096 {
                return Err(self.error("repeat count exceeds the 4096 safety limit".into()));
            }
        }

        Ok(Ast::Repeat {
            node: Box::new(atom),
            min,
            max,
            greedy,
        })
    }

    /// Parse `{m}`, `{m,}`, `{m,n}` and the common `{,n}` form.
    fn counted(&mut self) -> Result<(usize, Option<usize>), ParseError> {
        self.expect('{')?;
        let lo_pos = self.pos;
        let lo = self.digits();
        let hi = if self.peek() == Some(',') {
            self.bump();
            if self.peek() == Some('}') {
                None
            } else {
                let hi_pos = self.pos;
                let value = self.digits();
                if value.is_empty() {
                    return Err(self.error("expected an upper bound after ','".into()));
                }
                let parsed: usize = value.parse().map_err(|_| ParseError {
                    message: "repeat count is too large".into(),
                    pos: hi_pos,
                })?;
                Some(parsed)
            }
        } else {
            if lo.is_empty() {
                return Err(self.error("expected a repeat count inside '{...}'".into()));
            }
            let parsed: usize = lo.parse().unwrap_or(0);
            Some(parsed)
        };

        self.expect('}')?;
        let min: usize = if lo.is_empty() {
            0
        } else {
            lo.parse().map_err(|_| ParseError {
                message: "repeat count is too large".into(),
                pos: lo_pos,
            })?
        };
        if let Some(m) = hi {
            if m < min {
                return Err(self.error("repeat upper bound is smaller than its lower bound".into()));
            }
        }
        Ok((min, hi))
    }

    fn digits(&mut self) -> String {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.bump();
        }
        self.chars[start..self.pos].iter().collect()
    }

    fn atom(&mut self) -> Result<Ast, ParseError> {
        let c = match self.peek() {
            Some(c) => c,
            None => return Err(self.error("unexpected end of pattern".into())),
        };
        match c {
            '(' => self.group(),
            '[' => self.class(),
            '.' => {
                self.bump();
                Ok(Ast::Dot {
                    dot_all: self.flags.dot_all,
                })
            }
            '^' => {
                self.bump();
                Ok(Ast::Start {
                    multi_line: self.flags.multi_line,
                })
            }
            '$' => {
                self.bump();
                Ok(Ast::End {
                    multi_line: self.flags.multi_line,
                })
            }
            '\\' => match self.escape(false)? {
                Escape::Item(item) => Ok(Ast::Class(CharClass::new(
                    vec![item],
                    self.flags.ignore_case,
                ))),
                Escape::Char(ch) => Ok(Ast::Literal {
                    ch,
                    ignore_case: self.flags.ignore_case,
                }),
                Escape::Assert(ast) => Ok(ast),
            },
            '*' | '+' | '?' | ')' | '}' => Err(self.error(format!(
                "nothing to repeat before '{c}' (escape it to match literally)"
            ))),
            '{' => Err(self.error(
                "'{' must begin a valid repeat like {2,4} (escape it to match literally)".into(),
            )),
            _ => {
                self.bump();
                Ok(Ast::Literal {
                    ch: c,
                    ignore_case: self.flags.ignore_case,
                })
            }
        }
    }

    fn group(&mut self) -> Result<Ast, ParseError> {
        self.expect('(')?;
        if self.peek() != Some('?') {
            self.groups += 1;
            let index = self.groups;
            let node = self.alternation()?;
            self.expect(')')?;
            return Ok(Ast::Group {
                index: Some(index),
                node: Box::new(node),
            });
        }

        self.bump(); // '?'
        if self.peek() == Some(':') {
            self.bump();
            let node = self.alternation()?;
            self.expect(')')?;
            return Ok(node);
        }

        // Inline flags: (?i), (?-i), (?im-s:...) and so on.
        let saved = self.flags;
        let mut on = true;
        let mut saw_flag = false;
        loop {
            match self.peek() {
                Some('-') => {
                    self.bump();
                    on = false;
                }
                Some(letter @ ('i' | 'm' | 's')) => {
                    self.bump();
                    self.flags.set(letter, on);
                    saw_flag = true;
                }
                Some(':') => {
                    self.bump();
                    if !saw_flag {
                        return Err(self.error("empty inline flag group".into()));
                    }
                    let node = self.alternation()?;
                    self.expect(')')?;
                    self.flags = saved; // scoped: restore for the following pattern
                    return Ok(node);
                }
                Some(')') => {
                    self.bump();
                    if !saw_flag {
                        return Err(self.error("empty inline flag group".into()));
                    }
                    return Ok(Ast::Empty); // global toggle stays in effect
                }
                _ => return Err(self.error("invalid inline flags (expected i, m or s)".into())),
            }
        }
    }

    fn class(&mut self) -> Result<Ast, ParseError> {
        self.expect('[')?;
        let mut negated = false;
        if self.peek() == Some('^') {
            self.bump();
            negated = true;
        }

        let mut items = Vec::new();
        let mut first = true;
        loop {
            let c = match self.peek() {
                Some(c) => c,
                None => return Err(self.error("unterminated character class".into())),
            };
            if c == ']' && !first {
                self.bump();
                break;
            }

            let (item, is_char, ch) = self.class_atom()?;
            if is_char && self.peek() == Some('-') && self.chars.get(self.pos + 1) != Some(&']') {
                self.bump(); // '-'
                let (end_item, end_is_char, end_ch) = self.class_atom()?;
                if !end_is_char {
                    let _ = end_item;
                    return Err(
                        self.error("a character range cannot end with a shorthand class".into())
                    );
                }
                if end_ch < ch {
                    return Err(self.error("character range is out of order".into()));
                }
                items.push(ClassItem::Range(ch, end_ch));
            } else {
                items.push(item);
            }
            first = false;
        }

        if items.is_empty() {
            return Err(self.error("empty character class".into()));
        }

        Ok(Ast::Class(CharClass {
            negated,
            items,
            ignore_case: self.flags.ignore_case,
        }))
    }

    /// Reads one element inside a bracket expression.
    /// Returns (item, is_literal_char, char_value).
    fn class_atom(&mut self) -> Result<(ClassItem, bool, char), ParseError> {
        let c = match self.peek() {
            Some(c) => c,
            None => return Err(self.error("unterminated character class".into())),
        };
        if c == '\\' {
            match self.escape(true)? {
                Escape::Item(item) => Ok((item, false, '\0')),
                Escape::Char(ch) => Ok((ClassItem::Range(ch, ch), true, ch)),
                Escape::Assert(_) => {
                    Err(self
                        .error("word boundaries are not allowed inside a character class".into()))
                }
            }
        } else {
            self.bump();
            Ok((ClassItem::Range(c, c), true, c))
        }
    }

    fn escape(&mut self, in_class: bool) -> Result<Escape, ParseError> {
        self.expect('\\')?;
        let c = match self.next() {
            Some(c) => c,
            None => {
                return Err(
                    self.error("trailing backslash (the pattern cannot end with '\\')".into())
                )
            }
        };
        let item = match c {
            'd' => ClassItem::Digit,
            'D' => ClassItem::NotDigit,
            'w' => ClassItem::Word,
            'W' => ClassItem::NotWord,
            's' => ClassItem::Space,
            'S' => ClassItem::NotSpace,
            _ => return match c {
                'b' if !in_class => Ok(Escape::Assert(Ast::WordBoundary(true))),
                'B' if !in_class => Ok(Escape::Assert(Ast::WordBoundary(false))),
                'A' | 'z' => {
                    if in_class {
                        Err(self.error(
                            "absolute anchors are not allowed inside a character class".into(),
                        ))
                    } else if c == 'A' {
                        // Absolute start: unlike `^`, never affected by (?m).
                        Ok(Escape::Assert(Ast::Start { multi_line: false }))
                    } else {
                        // Absolute end: unlike `$`, never affected by (?m).
                        Ok(Escape::Assert(Ast::End { multi_line: false }))
                    }
                }
                'n' => Ok(Escape::Char('\n')),
                'r' => Ok(Escape::Char('\r')),
                't' => Ok(Escape::Char('\t')),
                'f' => Ok(Escape::Char('\u{000c}')),
                'v' => Ok(Escape::Char('\u{000b}')),
                '0' => Ok(Escape::Char('\0')),
                c if c.is_ascii_digit() => Err(self.error(
                    "backreferences are not supported: Sieve uses a linear-time engine (RE2-style)"
                        .into(),
                )),
                c => Ok(Escape::Char(c)),
            },
        };
        Ok(Escape::Item(item))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags() -> Flags {
        Flags::default()
    }

    #[test]
    fn parses_alternation_and_groups() {
        let p = parse("^(cat|dog)+$", flags()).unwrap();
        assert_eq!(p.groups, 2);
        assert!(matches!(p.ast, Ast::Concat(_)));
    }

    #[test]
    fn inline_flags_are_scoped() {
        let p = parse("(?i)ab(?-i)cd", flags()).unwrap();
        assert!(!p.flags.ignore_case);
        match &p.ast {
            Ast::Concat(nodes) => {
                assert_eq!(nodes.len(), 4);
                for (node, expected) in nodes.iter().zip([true, true, false, false]) {
                    match node {
                        Ast::Literal { ignore_case, .. } => assert_eq!(*ignore_case, expected),
                        other => panic!("unexpected node: {other:?}"),
                    }
                }
            }
            other => panic!("unexpected tree: {other:?}"),
        }
    }

    #[test]
    fn rejects_backreferences_and_bad_classes() {
        assert!(parse("(a)\\1", flags()).is_err());
        assert!(parse("[z-a]", flags()).is_err());
        assert!(parse("[abc", flags()).is_err());
    }
}
