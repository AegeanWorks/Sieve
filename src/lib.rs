//! # Sieve
//!
//! A small, dependency-free regular-expression engine. Patterns are parsed
//! into an AST, compiled to a Thompson NFA, and executed by a Pike VM with
//! capture slots. Matching is linear in the input size and never backtracks.
//!
//! ```
//! use sieve::Regex;
//!
//! let re = Regex::new(r"(\w+)@(\w+\.\w+)").unwrap();
//! let m = re.find("mail me at ada@example.com").unwrap();
//! assert_eq!(m.group(1, "mail me at ada@example.com"), Some("ada"));
//! ```
//!
//! Flags and iteration:
//!
//! ```
//! use sieve::{ast::Flags, Regex};
//!
//! let flags = Flags { multi_line: true, ..Flags::default() };
//! let re = Regex::with_flags(r"^tail$", flags).unwrap();
//! let text = "head\ntail";
//! let found: Vec<&str> = re.find_iter(text).map(|m| m.as_str(text)).collect();
//! assert_eq!(found, vec!["tail"]);
//! ```
//!
//! Supported: literals, `.`, bracket classes with ranges and shorthands,
//! anchors (`^`, `$`, `\A`, `\z`), word boundaries, groups (capturing and
//! non-capturing), alternation,
//! greedy and lazy quantifiers (including `{m,n}`), and inline flags
//! `(?i)`, `(?m)`, `(?s)` with scoped and negated forms.
//!
//! Deliberately not supported: backreferences and look-around (they cannot be
//! executed by a bounded-state VM without giving up the linear-time guarantee).

pub mod ast;
pub mod compile;
pub mod matcher;
pub mod parser;
pub mod program;

use ast::Flags;
use matcher::exec;
use program::Program;

pub use matcher::{Input, Match};

/// A pattern error, with a one-based column for diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub message: String,
    pub column: usize,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (column {})", self.message, self.column)
    }
}

impl std::error::Error for Error {}

/// A compiled, reusable regular expression.
#[derive(Clone, Debug)]
pub struct Regex {
    program: Program,
}

impl Regex {
    /// Compile with default flags.
    pub fn new(pattern: &str) -> Result<Self, Error> {
        Self::with_flags(pattern, Flags::default())
    }

    /// Compile with initial flags. Inline flags in the pattern still apply and
    /// are parsed after these.
    pub fn with_flags(pattern: &str, flags: Flags) -> Result<Self, Error> {
        let parsed = parser::parse(pattern, flags).map_err(|e| Error {
            message: e.message,
            column: e.pos + 1,
        })?;
        Ok(Self {
            program: compile::compile(&parsed.ast, parsed.groups, pattern),
        })
    }

    /// Number of capture-slot pairs, including the whole match at index 0.
    pub fn group_count(&self) -> usize {
        self.program.groups
    }

    /// The printable NFA listing used by `sieve --debug`.
    pub fn debug_program(&self) -> String {
        self.program.listing()
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.find(text).is_some()
    }

    /// Find the leftmost match in `text`.
    pub fn find(&self, text: &str) -> Option<Match> {
        self.find_from(text, 0)
    }

    /// Find the leftmost match starting at or after a byte offset.
    pub fn find_from(&self, text: &str, byte_offset: usize) -> Option<Match> {
        self.find_from_inner(text, byte_offset, false)
    }

    /// Find a non-empty match starting exactly at a byte offset.
    ///
    /// Iterators use this to retry a position after reporting an empty match,
    /// so a lower-priority non-empty match at that same position is not lost.
    pub fn find_nonempty_at(&self, text: &str, byte_offset: usize) -> Option<Match> {
        self.find_from_inner(text, byte_offset, true)
    }

    fn find_from_inner(
        &self,
        text: &str,
        byte_offset: usize,
        require_exact_nonempty: bool,
    ) -> Option<Match> {
        let input = Input::new(text);
        let start = input.char_index(byte_offset);
        exec(&self.program, &input, start, require_exact_nonempty)
    }

    /// Iterate over non-overlapping matches, advancing correctly past empty
    /// matches so the iterator always terminates.
    pub fn find_iter<'r, 't>(&'r self, text: &'t str) -> FindIter<'r, 't> {
        FindIter {
            regex: self,
            text,
            pos: 0,
            pending: None,
            done: false,
        }
    }

    /// Return every capture group of the first match, keyed by group number.
    pub fn captures(&self, text: &str) -> Option<Vec<Option<String>>> {
        let m = self.find(text)?;
        Some(
            m.groups
                .iter()
                .map(|pair| pair.map(|(a, b)| text[a..b].to_string()))
                .collect(),
        )
    }
}

/// Iterator returned by [`Regex::find_iter`].
pub struct FindIter<'r, 't> {
    regex: &'r Regex,
    text: &'t str,
    pos: usize,
    /// A non-empty match at the same position as a just-reported empty match.
    pending: Option<Match>,
    done: bool,
}

impl<'t> Iterator for FindIter<'_, 't> {
    type Item = Match;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(pending) = self.pending.take() {
            self.pos = pending.end;
            return Some(pending);
        }
        if self.done {
            return None;
        }
        let m = self.regex.find_from(self.text, self.pos)?;
        if m.end == m.start {
            // Retry the same position for a non-empty match, but report the
            // empty match first, as a backtracking iterator does.
            if let Some(longer) = self.regex.find_nonempty_at(self.text, m.start) {
                self.pending = Some(longer);
                self.pos = m.start;
                return Some(m);
            }
            let step = self
                .text
                .get(m.end..)
                .and_then(|rest| rest.chars().next())
                .map_or(1, |c| c.len_utf8());
            self.pos = m.end + step;
        } else {
            self.pos = m.end;
        }
        if self.pos > self.text.len() {
            self.done = true;
        }
        Some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iterator_handles_empty_matches() {
        let re = Regex::new("a*").unwrap();
        let all: Vec<String> = re
            .find_iter("ab")
            .map(|m| m.as_str("ab").to_string())
            .collect();
        assert_eq!(all, vec!["a", "", ""]);
    }

    #[test]
    fn counted_repeats_and_flags() {
        let re = Regex::new(r"(?i)^[a-z]{2,4}$").unwrap();
        assert!(re.is_match("AbCd"));
        assert!(!re.is_match("AbCdE"));
    }

    #[test]
    fn span_offsets_are_bytes() {
        let re = Regex::new("é+").unwrap();
        let m = re.find("aéé").unwrap();
        assert_eq!((m.start, m.end), (1, 5));
    }
}
