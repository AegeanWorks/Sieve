//! Pike VM: a Thompson NFA simulator with capture slots.
//!
//! Threads are kept in priority order and de-duplicated by program counter,
//! which gives leftmost-first ("Perl") semantics while keeping work bounded by
//! `input length x program size`. There is no backtracking, so a pattern such
//! as `(a+)+$` cannot blow up on a long run of `a`s.

use crate::program::{Assert, Inst, Program};

/// Input stored as characters plus a char-to-byte offset table. The VM works
/// in character positions; the public API reports byte offsets into `&str`.
#[derive(Clone, Debug)]
pub struct Input {
    pub chars: Vec<char>,
    offsets: Vec<usize>,
}

impl Input {
    pub fn new(text: &str) -> Self {
        let mut chars = Vec::new();
        let mut offsets = Vec::new();
        let mut byte = 0;
        for ch in text.chars() {
            offsets.push(byte);
            byte += ch.len_utf8();
            chars.push(ch);
        }
        offsets.push(byte);
        Self { chars, offsets }
    }

    pub fn byte_offset(&self, char_pos: usize) -> usize {
        self.offsets[char_pos.min(self.offsets.len() - 1)]
    }

    /// Largest character index whose byte offset is `<= byte`.
    pub fn char_index(&self, byte: usize) -> usize {
        let target = byte.min(*self.offsets.last().unwrap());
        let mut lo = 0usize;
        let mut hi = self.offsets.len();
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.offsets[mid] <= target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo.saturating_sub(1)
    }
}

/// A successful match. All positions are byte offsets into the searched text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    /// Capture groups; index 0 is the whole match. Unmatched groups are `None`.
    pub groups: Vec<Option<(usize, usize)>>,
}

impl Match {
    pub fn group<'a>(&self, index: usize, text: &'a str) -> Option<&'a str> {
        let (a, b) = self.groups.get(index)?.as_ref()?;
        text.get(*a..*b)
    }

    pub fn as_str<'a>(&self, text: &'a str) -> &'a str {
        &text[self.start..self.end]
    }
}

#[derive(Clone)]
struct Thread {
    pc: usize,
    /// The sequence of Split branches taken to reach this thread: 0 for the
    /// preferred branch, 1 for the alternative. Lexicographic order of these
    /// paths is exactly leftmost-first preference, and unlike a per-position
    /// counter it stays meaningful across positions.
    path: Vec<u8>,
    /// Character positions, two per capturing group.
    slots: Vec<Option<usize>>,
}

/// Word characters are ASCII-only, matching the documented definition of
/// `\w` (`[A-Za-z0-9_]`). Using Unicode `is_alphanumeric` here would make
/// `\b` disagree with `\w` on non-ASCII input.
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn assertion_holds(assert: &Assert, input: &Input, pos: usize) -> bool {
    let chars = &input.chars;
    let len = chars.len();
    match assert {
        Assert::Start => pos == 0,
        Assert::End => pos == len,
        Assert::StartLine => pos == 0 || (pos > 0 && chars[pos - 1] == '\n'),
        Assert::EndLine => pos == len || chars[pos] == '\n',
        Assert::WordBoundary => {
            let before = pos > 0 && is_word(chars[pos - 1]);
            let after = pos < len && is_word(chars[pos]);
            before != after
        }
        Assert::NotWordBoundary => {
            let before = pos > 0 && is_word(chars[pos - 1]);
            let after = pos < len && is_word(chars[pos]);
            before == after
        }
    }
}

fn char_eq(a: char, b: char, ignore_case: bool) -> bool {
    if a == b {
        return true;
    }
    if !ignore_case {
        return false;
    }
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(&b);
    }
    a.to_lowercase().collect::<Vec<_>>() == b.to_lowercase().collect::<Vec<_>>()
}

/// Shared state for one position's epsilon-closure walk.
struct ClosureCtx<'a> {
    prog: &'a Program,
    input: &'a Input,
    pos: usize,
    seen: &'a mut [u32],
    generation: u32,
    matches: &'a mut Vec<(Vec<u8>, Vec<Option<usize>>)>,
}

/// Follow all zero-width instructions from `thread`, appending runnable
/// threads to `list` and recording every reached `Match` with its branch path.
fn epsilon_closure(ctx: &mut ClosureCtx<'_>, list: &mut Vec<Thread>, thread: Thread) {
    if thread.pc >= ctx.prog.insts.len() || ctx.seen[thread.pc] == ctx.generation {
        return;
    }
    ctx.seen[thread.pc] = ctx.generation;

    match &ctx.prog.insts[thread.pc] {
        Inst::Jmp(target) => {
            let mut next = thread;
            next.pc = *target;
            epsilon_closure(ctx, list, next);
        }
        Inst::Split(a, b) => {
            let mut left = thread.clone();
            left.pc = *a;
            left.path.push(0);
            epsilon_closure(ctx, list, left);
            let mut right = thread;
            right.pc = *b;
            right.path.push(1);
            epsilon_closure(ctx, list, right);
        }
        Inst::Save(slot) => {
            let mut next = thread;
            next.slots[*slot] = Some(ctx.pos);
            next.pc += 1;
            epsilon_closure(ctx, list, next);
        }
        Inst::Assert(assert) => {
            if assertion_holds(assert, ctx.input, ctx.pos) {
                let mut next = thread;
                next.pc += 1;
                epsilon_closure(ctx, list, next);
            }
        }
        Inst::Match => ctx.matches.push((thread.path, thread.slots)),
        _ => list.push(thread),
    }
}

fn push_next(list: &mut Vec<Thread>, seen: &mut [u32], generation: u32, thread: Thread) {
    if seen[thread.pc] == generation {
        return;
    }
    seen[thread.pc] = generation;
    list.push(thread);
}

/// Advance a generation counter, clearing the stamp array on wrap-around so
/// the buffers can be reused for the whole search instead of reallocated per
/// input position.
fn next_generation(counter: &mut u32, stamps: &mut [u32]) -> u32 {
    *counter = counter.wrapping_add(1);
    if *counter == 0 {
        stamps.fill(0);
        *counter = 1;
    }
    *counter
}

fn build_match(slots: &[Option<usize>], input: &Input) -> Match {
    let mut groups = Vec::with_capacity(slots.len() / 2);
    for pair in slots.as_chunks::<2>().0 {
        groups.push(match (pair[0], pair[1]) {
            (Some(a), Some(b)) => Some((input.byte_offset(a), input.byte_offset(b))),
            _ => None,
        });
    }
    Match {
        start: groups[0].map_or(0, |g| g.0),
        end: groups[0].map_or(0, |g| g.1),
        groups,
    }
}

/// The best match seen so far: its starting character, the Split branch path
/// that produced it, and the capture slots. Comparing `(start, path)`
/// lexicographically implements leftmost-first preference, including greedy
/// and lazy quantifiers, across positions.
type Best = (usize, Vec<u8>, Vec<Option<usize>>);

fn better(a_start: usize, a_path: &[u8], b: &Best) -> bool {
    a_start < b.0 || (a_start == b.0 && a_path < b.1.as_slice())
}

/// Find the leftmost-first match at or after `start` (a character index).
///
/// At every position we record the highest-priority match and only return it
/// once no still-runnable thread outranks it. A thread's priority is its
/// branch path, which is stable across positions, so a greedy loop can keep
/// extending a match before the exit path is accepted.
pub fn exec(
    prog: &Program,
    input: &Input,
    start: usize,
    require_exact_nonempty: bool,
) -> Option<Match> {
    let len = input.chars.len();
    let start = start.min(len);
    let mut current: Vec<Thread> = Vec::new();
    let mut best: Option<Best> = None;
    let size = prog.insts.len();
    let mut seen = vec![0u32; size];
    let mut step_seen = vec![0u32; size];
    let mut closure_gen = 0u32;
    let mut step_gen = 0u32;

    for pos in start..=len {
        let mut slots = vec![None; prog.groups * 2];
        slots[0] = Some(pos);
        current.push(Thread {
            pc: 0,
            path: Vec::new(),
            slots,
        });

        let generation = next_generation(&mut closure_gen, &mut seen);
        let mut closed: Vec<Thread> = Vec::new();
        let mut matches: Vec<(Vec<u8>, Vec<Option<usize>>)> = Vec::new();
        let mut ctx = ClosureCtx {
            prog,
            input,
            pos,
            seen: &mut seen,
            generation,
            matches: &mut matches,
        };
        for thread in current.drain(..) {
            epsilon_closure(&mut ctx, &mut closed, thread);
        }

        for (path, slots) in &matches {
            // A caller advancing past an empty match retries that exact
            // position for a non-empty match, as a backtracking engine does.
            if require_exact_nonempty && (slots[0] != Some(start) || slots[0] == slots[1]) {
                continue;
            }
            let thread_start = slots[0].unwrap_or(usize::MAX);
            if best
                .as_ref()
                .is_none_or(|old| better(thread_start, path, old))
            {
                best = Some((thread_start, path.clone(), slots.clone()));
            }
        }
        if let Some(chosen) = &best {
            let outranked = closed
                .iter()
                .any(|thread| better(thread.slots[0].unwrap_or(usize::MAX), &thread.path, chosen));
            if !outranked {
                return Some(build_match(&chosen.2, input));
            }
        }

        if pos == len {
            break;
        }

        let ch = input.chars[pos];
        let step = next_generation(&mut step_gen, &mut step_seen);
        let mut next: Vec<Thread> = Vec::new();
        for thread in closed {
            let pc = thread.pc;
            let advance = match &prog.insts[pc] {
                Inst::Char {
                    ch: expected,
                    ignore_case,
                } => char_eq(*expected, ch, *ignore_case),
                Inst::Any { dot_all } => *dot_all || ch != '\n',
                Inst::Class(class) => class.matches(ch),
                _ => false,
            };
            if advance {
                let mut advanced = thread;
                advanced.pc += 1;
                push_next(&mut next, &mut step_seen, step, advanced);
            }
        }
        current = next;
    }
    best.map(|chosen| build_match(&chosen.2, input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Flags;
    use crate::compile::compile;
    use crate::parser;

    fn re(pattern: &str) -> crate::program::Program {
        let parsed = parser::parse(pattern, Flags::default()).unwrap();
        compile(&parsed.ast, parsed.groups, pattern)
    }

    fn find(pattern: &str, text: &str) -> Option<String> {
        let prog = re(pattern);
        let input = Input::new(text);
        exec(&prog, &input, 0, false).map(|m| m.as_str(text).to_string())
    }

    #[test]
    fn greedy_and_lazy_quantifiers() {
        assert_eq!(find("a+", "xxaaay"), Some("aaa".into()));
        assert_eq!(find("a+?", "xxaaay"), Some("a".into()));
        assert_eq!(find("a.*b", "a1b2b"), Some("a1b2b".into()));
        assert_eq!(find("a.*?b", "a1b2b"), Some("a1b".into()));
    }

    #[test]
    fn alternation_is_leftmost_first() {
        assert_eq!(find("a|ab", "ab"), Some("a".into()));
        assert_eq!(find("ab|a", "ab"), Some("ab".into()));
    }

    #[test]
    fn captures() {
        let prog = re("(a+)(b+)");
        let text = "xxaaabb";
        let m = exec(&prog, &Input::new(text), 0, false).unwrap();
        assert_eq!(m.group(1, text), Some("aaa"));
        assert_eq!(m.group(2, text), Some("bb"));
    }

    #[test]
    fn empty_matches_and_utf8() {
        assert_eq!(find("", "abc"), Some("".into()));
        assert_eq!(find("é+", "xxééz"), Some("éé".into()));
        let prog = re("é");
        let input = Input::new("aé");
        let m = exec(&prog, &input, 0, false).unwrap();
        assert_eq!((m.start, m.end), (1, 3));
    }

    #[test]
    fn anchors_and_boundaries() {
        assert_eq!(find("^abc", "abcabc"), Some("abc".into()));
        assert_eq!(find("abc$", "abcabc"), Some("abc".into()));
        assert_eq!(find("\\bword\\b", "a word here"), Some("word".into()));
    }
}
