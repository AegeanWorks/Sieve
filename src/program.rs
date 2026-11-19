//! The compiled NFA program. Instructions are deliberately tiny so the VM can
//! be audited by printing them with `sieve --debug`.

use crate::ast::CharClass;

/// A zero-width check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assert {
    /// Absolute start of input.
    Start,
    /// Absolute end of input.
    End,
    /// Start of input or just after `\n`.
    StartLine,
    /// End of input or just before `\n`.
    EndLine,
    /// `\b` — a transition between word and non-word characters.
    WordBoundary,
    /// `\B` — no such transition.
    NotWordBoundary,
}

/// One NFA instruction. `Split` tries its first operand before its second;
/// that priority is what gives Sieve Perl-style leftmost-first semantics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inst {
    Char {
        ch: char,
        ignore_case: bool,
    },
    Any {
        dot_all: bool,
    },
    Class(CharClass),
    Split(usize, usize),
    Jmp(usize),
    /// Store the current character position in a capture slot.
    Save(usize),
    Assert(Assert),
    Match,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub insts: Vec<Inst>,
    /// Number of capture-slot pairs (group 0 is the whole match).
    pub groups: usize,
    pub source: String,
}

impl Program {
    /// A stable, human-readable listing used by `--debug` and by tests.
    pub fn listing(&self) -> String {
        let mut out = String::new();
        for (pc, inst) in self.insts.iter().enumerate() {
            let line = match inst {
                Inst::Char { ch, ignore_case } => {
                    format!("char {:?}{}", ch, if *ignore_case { " (i)" } else { "" })
                }
                Inst::Any { dot_all } => {
                    format!("any{}", if *dot_all { " (dotall)" } else { "" })
                }
                Inst::Class(class) => format!("class {:?}", class),
                Inst::Split(a, b) => format!("split {a}, {b}"),
                Inst::Jmp(t) => format!("jmp {t}"),
                Inst::Save(slot) => format!("save {slot}"),
                Inst::Assert(a) => format!("assert {a:?}"),
                Inst::Match => "match".to_string(),
            };
            out.push_str(&format!("{pc:>4}: {line}\n"));
        }
        out
    }
}
