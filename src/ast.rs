//! The abstract syntax tree produced by [`crate::parser`].
//!
//! Every node records the flags that were active when it was parsed, so an
//! inline flag toggle such as `(?i)abc(?-i)def` is baked into the tree and
//! later compilation is purely structural.

/// Matching flags. Toggled by CLI options or by inline `(?...)` groups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    /// Case-insensitive character and class comparison.
    pub ignore_case: bool,
    /// `^` and `$` also match at line boundaries.
    pub multi_line: bool,
    /// `.` also matches `\n`.
    pub dot_all: bool,
}

impl Flags {
    pub fn set(&mut self, letter: char, on: bool) -> bool {
        match letter {
            'i' => self.ignore_case = on,
            'm' => self.multi_line = on,
            's' => self.dot_all = on,
            _ => return false,
        }
        true
    }
}

/// One element of a bracket expression. Keeping shorthands as elements (rather
/// than expanding them eagerly) lets `[\D]`, `[^\w]` and similar combinations
/// work without any special cases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClassItem {
    /// An inclusive character range, e.g. `a-z`.
    Range(char, char),
    /// `\d` — an ASCII digit.
    Digit,
    /// `\D` — not an ASCII digit.
    NotDigit,
    /// `\w` — an ASCII word character (`[A-Za-z0-9_]`).
    Word,
    /// `\W` — not an ASCII word character.
    NotWord,
    /// `\s` — ASCII whitespace.
    Space,
    /// `\S` — not ASCII whitespace.
    NotSpace,
}

fn in_range(lo: char, hi: char, c: char, ignore_case: bool) -> bool {
    if lo <= c && c <= hi {
        return true;
    }
    if ignore_case {
        for f in c.to_lowercase() {
            if lo <= f && f <= hi {
                return true;
            }
        }
        for f in c.to_uppercase() {
            if lo <= f && f <= hi {
                return true;
            }
        }
    }
    false
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\u{000c}')
}

impl ClassItem {
    pub fn matches(&self, c: char, ignore_case: bool) -> bool {
        match self {
            ClassItem::Range(lo, hi) => in_range(*lo, *hi, c, ignore_case),
            ClassItem::Digit => in_range('0', '9', c, false),
            ClassItem::NotDigit => !in_range('0', '9', c, false),
            ClassItem::Word => is_word(c),
            ClassItem::NotWord => !is_word(c),
            ClassItem::Space => is_space(c),
            ClassItem::NotSpace => !is_space(c),
        }
    }
}

/// A bracket expression such as `[a-z0-9_]` or the standalone shorthand `\d`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharClass {
    pub negated: bool,
    pub items: Vec<ClassItem>,
    pub ignore_case: bool,
}

impl CharClass {
    pub fn new(items: Vec<ClassItem>, ignore_case: bool) -> Self {
        Self {
            negated: false,
            items,
            ignore_case,
        }
    }

    pub fn matches(&self, c: char) -> bool {
        let hit = self
            .items
            .iter()
            .any(|item| item.matches(c, self.ignore_case));
        hit != self.negated
    }
}

/// A parsed regular expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ast {
    /// Matches the empty string.
    Empty,
    Literal {
        ch: char,
        ignore_case: bool,
    },
    Dot {
        dot_all: bool,
    },
    Class(CharClass),
    Start {
        multi_line: bool,
    },
    End {
        multi_line: bool,
    },
    /// `\b` (`true`) or `\B` (`false`).
    WordBoundary(bool),
    Concat(Vec<Ast>),
    Alt(Vec<Ast>),
    Repeat {
        node: Box<Ast>,
        min: usize,
        /// `None` means unbounded.
        max: Option<usize>,
        greedy: bool,
    },
    /// `None` for a non-capturing `(?:...)` group.
    Group {
        index: Option<usize>,
        node: Box<Ast>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_ranges_and_case() {
        let class = CharClass::new(vec![ClassItem::Range('a', 'z')], true);
        assert!(class.matches('q'));
        assert!(class.matches('Q'));
        assert!(!class.matches('7'));
    }

    #[test]
    fn negated_shorthand_inside_class() {
        let class = CharClass {
            negated: false,
            items: vec![ClassItem::NotDigit],
            ignore_case: false,
        };
        assert!(class.matches('x'));
        assert!(!class.matches('4'));
    }
}
